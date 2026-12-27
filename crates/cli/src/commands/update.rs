//! `gld update`：换二进制并按需重启守护进程。下载、校验和原子替换都交给对应版本的安装脚本。

use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::process::Command;

use gld_daemon::lifecycle::{self, DaemonPaths, DaemonProbe};
use serde_json::Value;

use super::daemon::{refuse_while_commands_run, Pending};
use crate::cli::UpdateArgs;
use crate::error::{CliError, CliResult};
use crate::output::Output;

const LATEST_RELEASE: &str = "https://github.com/xwfe/gld/releases/latest";
const RELEASE_DOWNLOAD: &str = "https://github.com/xwfe/gld/releases/download";
const REFRESH_ENV: [&str; 10] = [
    "PATH",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "HTTPS_PROXY",
    "https_proxy",
    "ALL_PROXY",
    "all_proxy",
    "NO_PROXY",
    "no_proxy",
];

struct Target {
    version: String,
    base: String,
    script: String,
}

#[allow(dead_code)] // launchd 分支只在 macOS 构造。
enum DaemonManager {
    Launchd(String),
    Systemd,
    Direct,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NodeAutostartAction {
    NotInstalled,
    Refreshed,
    SkippedRunning,
}

impl NodeAutostartAction {
    fn as_str(self) -> &'static str {
        match self {
            Self::NotInstalled => "not_installed",
            Self::Refreshed => "refreshed",
            Self::SkippedRunning => "skipped_running",
        }
    }
}

fn node_autostart_action(installed: bool, running: bool) -> NodeAutostartAction {
    match (installed, running) {
        (false, _) => NodeAutostartAction::NotInstalled,
        (true, true) => NodeAutostartAction::SkippedRunning,
        (true, false) => NodeAutostartAction::Refreshed,
    }
}

pub async fn run(args: &UpdateArgs, out: Output) -> CliResult {
    let target = resolve_target(args)?;
    let current = format!("v{}", bare_version(gld_core::VERSION));
    if args.check {
        if out.json {
            out.line(
                serde_json::json!({
                    "current": current,
                    "latest": target.version,
                    "changed": compare_versions(&current, &target.version) != Ordering::Equal,
                })
                .to_string(),
            );
        } else {
            out.line(format!("当前 {current}，最新 {}", target.version));
        }
        return Ok(());
    }
    if compare_versions(&current, &target.version) == Ordering::Equal && !args.force {
        out.line(format!("已是最新 {}", target.version));
        return Ok(());
    }
    if let Some(message) = downgrade_refusal(&current, &target.version, args.force) {
        return Err(CliError::new(message));
    }

    let exe = crate::backend::current_executable()?;
    let exe = exe.canonicalize().unwrap_or(exe);
    let (install_dir, new_exe) = install_paths(&exe)?;
    let paths = DaemonPaths::resolve()?;
    let probe = lifecycle::probe(&paths).await;
    let daemon_pid = match &probe {
        DaemonProbe::Running(info) => Some(info.pid),
        _ => None,
    };
    let before = daemon_pid.and_then(|_| fingerprint_with_binary(&exe));
    warn_if_cargo_bin(&install_dir, out);

    run_install_script(&target, &install_dir, out)?;
    if args.no_restart {
        out.line(format!(
            "已把 gld 从 {current} 换成 {}；这次没重启守护进程。",
            target.version
        ));
        if out.json {
            out.json_or(&serde_json::json!({
                "current": current.as_str(),
                "target": target.version.as_str(),
                "restarted": false,
            }));
        }
        print_release_notes(&target.version, out);
        return Ok(());
    }

    let node_autostart = refresh_node_autostart(&new_exe, out)?;
    if let Some(pid) = daemon_pid {
        refuse_while_commands_run(&paths, out, Pending::Update).await?;
        restart_daemon(&new_exe, pid, out)?;
        let after = fingerprint_with_binary(&new_exe);
        report_fingerprint(before.as_deref(), after.as_deref(), out);
    }
    out.line(format!("已把 gld 从 {current} 更新到 {}。", target.version));
    if out.json {
        out.json_or(&serde_json::json!({
            "current": current.as_str(),
            "target": target.version.as_str(),
            "restarted": daemon_pid.is_some(),
            "node_autostart": node_autostart.as_str(),
        }));
    }
    print_release_notes(&target.version, out);
    Ok(())
}

fn resolve_target(args: &UpdateArgs) -> CliResult<Target> {
    let mirrored = std::env::var("GLD_BASE_URL")
        .ok()
        .filter(|value| !value.is_empty());
    let version = match (&args.version, mirrored.is_some()) {
        (Some(version), _) => normalize_version(version)?,
        (None, true) => {
            return Err(CliError::new(
                "GLD_BASE_URL 指向镜像时没有 latest 跳转可查；用 --version 指定要装的版本。",
            ));
        }
        (None, false) => resolve_latest()?,
    };
    let base = mirrored.unwrap_or_else(|| format!("{RELEASE_DOWNLOAD}/{version}"));
    let base = base.trim_end_matches('/').to_string();
    let script = if cfg!(windows) {
        format!("{base}/install.ps1")
    } else {
        format!("{base}/install.sh")
    };
    Ok(Target {
        version,
        base,
        script,
    })
}

fn normalize_version(raw: &str) -> CliResult<String> {
    let raw = raw.trim();
    let bare = raw.strip_prefix('v').unwrap_or(raw);
    let mut parts = bare.split('.');
    let valid = (0..3).all(|_| {
        parts
            .next()
            .is_some_and(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
    }) && parts.next().is_none();
    if !valid {
        return Err(CliError::new(format!("版本号要像 v0.11.0：{raw}")));
    }
    Ok(format!("v{bare}"))
}

fn bare_version(version: &str) -> &str {
    version.strip_prefix('v').unwrap_or(version)
}

fn compare_versions(a: &str, b: &str) -> Ordering {
    let key = |version: &str| -> [u64; 3] {
        let mut parts = bare_version(version).split('.');
        std::array::from_fn(|_| parts.next().and_then(|part| part.parse().ok()).unwrap_or(0))
    };
    key(a).cmp(&key(b))
}

fn downgrade_refusal(current: &str, target: &str, force: bool) -> Option<String> {
    if force || compare_versions(current, target) != Ordering::Greater {
        return None;
    }
    Some(format!(
        "{target} 比当前 {current} 低，这是降级；跨数据格式或协议的回退要连数据目录一起回退，见 docs/install.md 的「回滚」一节；确定要降就加 --force"
    ))
}

fn tag_from_latest_url(url: &str) -> CliResult<String> {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let tag = path.rsplit('/').next().unwrap_or("");
    if tag.is_empty() {
        return Err(CliError::new(format!(
            "最新版本跳转不像 Release 地址：{url}"
        )));
    }
    normalize_version(tag)
}

fn resolve_latest() -> CliResult<String> {
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let output = Command::new("curl")
        .args([
            "-fsSLI",
            "-o",
            null,
            "-w",
            "%{url_effective}",
            LATEST_RELEASE,
        ])
        .output()
        .map_err(|error| CliError::new(format!("运行 curl 查最新版本失败：{error}")))?;
    if !output.status.success() {
        return Err(CliError::new(
            "查不到最新版本，网络能访问 GitHub 吗？也可以用 --version 指定版本。",
        ));
    }
    tag_from_latest_url(&String::from_utf8_lossy(&output.stdout))
}

fn install_paths(exe: &Path) -> CliResult<(PathBuf, PathBuf)> {
    let dir = exe
        .parent()
        .ok_or_else(|| CliError::new("当前 gld 路径没有父目录"))?
        .to_path_buf();
    let name = if cfg!(windows) { "gld.exe" } else { "gld" };
    Ok((dir.clone(), dir.join(name)))
}

fn warn_if_cargo_bin(install_dir: &Path, out: Output) {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    let Some(home) = home else { return };
    let cargo = home.join(".cargo").join("bin");
    let cargo = cargo.canonicalize().unwrap_or(cargo);
    let dir = install_dir
        .canonicalize()
        .unwrap_or_else(|_| install_dir.to_path_buf());
    if dir == cargo {
        out.note("当前 gld 在 ~/.cargo/bin；发布版会直接覆盖它，cargo install 的开发版会被换掉。");
    }
}

fn run_install_script(target: &Target, install_dir: &Path, out: Output) -> CliResult {
    let output = if cfg!(windows) {
        run_windows_install(target, install_dir)?
    } else {
        run_unix_install(target, install_dir)?
    };
    if !output.status.success() {
        return Err(CliError::new(format!(
            "安装脚本失败，没换，原来的 gld 还在。\n{}",
            command_error_details(&output)
        )));
    }
    relay_child_output(&output, out);
    Ok(())
}

fn windows_install_command(url: &str) -> String {
    let url = url.replace('\'', "''");
    format!("$ErrorActionPreference='Stop'; irm '{url}' | iex")
}

fn run_windows_install(target: &Target, install_dir: &Path) -> CliResult<std::process::Output> {
    let command = windows_install_command(&target.script);
    Command::new("powershell")
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            command.as_str(),
        ])
        .env("GLD_VERSION", &target.version)
        .env("GLD_INSTALL_DIR", install_dir)
        .env("GLD_BASE_URL", &target.base)
        .output()
        .map_err(|error| {
            CliError::new(format!(
                "运行安装脚本失败：{error}；没换，原来的 gld 还在。"
            ))
        })
}

fn run_unix_install(target: &Target, install_dir: &Path) -> CliResult<std::process::Output> {
    let temp = install_script_temp_dir()?;
    let script = temp.path().join("install.sh");
    let result = match download_install_script(target, &script) {
        Ok(()) => Command::new("sh")
            .arg(&script)
            .env("GLD_VERSION", &target.version)
            .env("GLD_INSTALL_DIR", install_dir)
            .env("GLD_BASE_URL", &target.base)
            .output(),
        Err(error) => return Err(error),
    };
    result.map_err(|error| {
        CliError::new(format!(
            "运行安装脚本失败：{error}；没换，原来的 gld 还在。"
        ))
    })
}

fn install_script_temp_dir() -> CliResult<tempfile::TempDir> {
    let temp = tempfile::tempdir().map_err(|error| {
        CliError::new(format!(
            "创建临时目录失败：{error}；没换，原来的 gld 还在。"
        ))
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700));
    }
    Ok(temp)
}

fn download_install_script(target: &Target, script: &Path) -> CliResult<()> {
    let output = Command::new("curl")
        .args(["-fsSL", &target.script, "-o"])
        .arg(script)
        .output()
        .map_err(|error| {
            CliError::new(format!(
                "下载安装脚本失败：{error}；没换，原来的 gld 还在。"
            ))
        })?;
    let empty = std::fs::metadata(script)
        .map(|metadata| metadata.len() == 0)
        .unwrap_or(true);
    if !output.status.success() || empty {
        let _ = std::fs::remove_file(script);
        let detail = command_error_details(&output);
        return Err(CliError::new(format!(
            "下载安装脚本失败，没换，原来的 gld 还在。{detail}"
        )));
    }
    Ok(())
}

fn command_error_details(output: &std::process::Output) -> String {
    let details = if output.stderr.is_empty() {
        &output.stdout
    } else {
        &output.stderr
    };
    String::from_utf8_lossy(details).trim().to_string()
}

fn relay_child_output(child: &std::process::Output, out: Output) {
    if out.json {
        return;
    }
    use std::io::Write;
    let _ = std::io::stdout().write_all(&child.stdout);
    let _ = std::io::stderr().write_all(&child.stderr);
}

fn restart_daemon(new_exe: &Path, daemon_pid: u32, out: Output) -> CliResult {
    let manager = daemon_manager(daemon_pid);
    for argv in restart_plan(&manager, new_exe) {
        let mut parts = argv.iter();
        let program = parts.next().expect("restart argv");
        let output = Command::new(program)
            .args(parts)
            .output()
            .map_err(|error| CliError::new(format!("运行 {program} 失败：{error}")))?;
        relay_child_output(&output, out);
        if !output.status.success() {
            let detail = command_error_details(&output);
            return Err(CliError::new(format!(
                "{program} 没能把守护进程切到新版本；新二进制已装好，稍后跑 gld daemon restart。{detail}"
            )));
        }
    }
    Ok(())
}

fn daemon_manager(daemon_pid: u32) -> DaemonManager {
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let _ = daemon_pid;
    #[cfg(target_os = "macos")]
    {
        let uid = unsafe { libc::getuid() };
        let target = format!("gui/{uid}/dev.gld.daemon");
        if Command::new("launchctl")
            .args(["print", &target])
            .output()
            .is_ok_and(|output| {
                output.status.success() && launchd_output_names_pid(&output.stdout, daemon_pid)
            })
        {
            return DaemonManager::Launchd(target);
        }
    }
    #[cfg(target_os = "linux")]
    {
        if Command::new("systemctl")
            .args([
                "--user",
                "show",
                "gld.service",
                "--property=MainPID",
                "--value",
            ])
            .output()
            .is_ok_and(|output| {
                output.status.success() && systemd_main_pid(&output.stdout) == Some(daemon_pid)
            })
        {
            return DaemonManager::Systemd;
        }
    }
    DaemonManager::Direct
}

#[cfg(target_os = "macos")]
fn launchd_output_names_pid(output: &[u8], pid: u32) -> bool {
    String::from_utf8_lossy(output)
        .lines()
        .any(|line| line.trim() == format!("pid = {pid}"))
}

#[cfg(target_os = "linux")]
fn systemd_main_pid(output: &[u8]) -> Option<u32> {
    String::from_utf8_lossy(output).trim().parse().ok()
}

fn restart_plan(manager: &DaemonManager, new_exe: &Path) -> Vec<Vec<String>> {
    let exe = new_exe.display().to_string();
    match manager {
        DaemonManager::Launchd(target) => vec![
            vec![exe.clone(), "daemon".into(), "stop".into()],
            vec!["launchctl".into(), "kickstart".into(), target.clone()],
        ],
        DaemonManager::Systemd => vec![vec![
            "systemctl".into(),
            "--user".into(),
            "restart".into(),
            "gld.service".into(),
        ]],
        DaemonManager::Direct => vec![vec![exe, "daemon".into(), "restart".into()]],
    }
}

fn refresh_node_autostart(new_exe: &Path, out: Output) -> CliResult<NodeAutostartAction> {
    let Ok(config) = gld_core::nodes::local_config::find(None) else {
        return Ok(NodeAutostartAction::NotInstalled);
    };
    let Ok(autostart) = gld_core::nodes::autostart::status(&config) else {
        return Ok(NodeAutostartAction::NotInstalled);
    };
    match node_autostart_action(autostart.installed, autostart.running) {
        NodeAutostartAction::NotInstalled => Ok(NodeAutostartAction::NotInstalled),
        NodeAutostartAction::SkippedRunning => {
            out.note("节点还在用旧版运行；它正在执行 Hub 发来的命令时重启会打断这些命令，确认空闲后运行 `gld node autostart enable` 换成新版");
            Ok(NodeAutostartAction::SkippedRunning)
        }
        NodeAutostartAction::Refreshed => {
            let preserved = preserved_env(autostart.definition.as_deref(), autostart.manager);
            let mut command = Command::new(new_exe);
            command
                .args(["node", "autostart", "enable", "--config"])
                .arg(&config);
            if cfg!(unix) {
                for name in REFRESH_ENV {
                    if let Some(value) = preserved
                        .iter()
                        .find(|(key, _)| key.as_str() == name)
                        .map(|(_, value)| value.clone())
                    {
                        command.env(name, value);
                    } else if name.to_ascii_uppercase().contains("PROXY") {
                        command.env_remove(name);
                    }
                }
            }
            let output = command
                .output()
                .map_err(|error| CliError::new(format!("运行节点自启动刷新失败：{error}")))?;
            relay_child_output(&output, out);
            if !output.status.success() {
                let detail = command_error_details(&output);
                return Err(CliError::new(format!(
                    "节点自启动没换上新版；新二进制已装好，可稍后跑 gld node autostart enable。{detail}"
                )));
            }
            if !out.json {
                out.note("节点自启动已改用新二进制。");
            }
            Ok(NodeAutostartAction::Refreshed)
        }
    }
}

fn preserved_env(definition: Option<&Path>, manager: &str) -> Vec<(String, String)> {
    let Some(path) = definition else {
        return Vec::new();
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    REFRESH_ENV
        .iter()
        .filter_map(|name| {
            let value = match manager {
                "systemd" => systemd_env_value(&text, name),
                "launchd" => launchd_env_value(&text, name),
                _ => None,
            }?;
            Some((name.to_string(), value))
        })
        .collect()
}

fn systemd_env_value(text: &str, name: &str) -> Option<String> {
    for line in text.lines() {
        let Some(rest) = line.strip_prefix("Environment=") else {
            continue;
        };
        let rest = rest.trim();
        let rest = rest
            .strip_prefix('"')
            .and_then(|value| value.strip_suffix('"'))
            .unwrap_or(rest);
        if let Some((key, value)) = rest.split_once('=') {
            if key == name {
                return Some(
                    value
                        .replace("$$", "$")
                        .replace("%%", "%")
                        .replace("\\\"", "\"")
                        .replace("\\\\", "\\"),
                );
            }
        }
    }
    None
}

fn launchd_env_value(text: &str, name: &str) -> Option<String> {
    let needle = format!("<key>{name}</key><string>");
    for line in text.lines() {
        let Some(rest) = line.split(&needle).nth(1) else {
            continue;
        };
        if let Some(value) = rest.split("</string>").next() {
            return Some(
                value
                    .replace("&lt;", "<")
                    .replace("&gt;", ">")
                    .replace("&quot;", "\"")
                    .replace("&apos;", "'")
                    .replace("&amp;", "&"),
            );
        }
    }
    None
}

fn fingerprint_with_binary(exe: &Path) -> Option<String> {
    let output = Command::new(exe)
        .args(["--no-autostart", "--json", "tool", "list", "--served"])
        .env_remove("GLD_WORKSPACE")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let value: Value = serde_json::from_slice(&output.stdout).ok()?;
    let surface = &value["surface"];
    let count = surface["tool_count"].as_u64()?;
    let fingerprint = surface["tools_fingerprint"].as_str()?;
    Some(format!("{count} {fingerprint}"))
}

fn report_fingerprint(before: Option<&str>, after: Option<&str>, out: Output) {
    if out.json {
        return;
    }
    match (before, after) {
        (Some(before), Some(after)) if before == after => {
            out.line("工具表指纹一致：ChatGPT 什么都不用做。");
        }
        (Some(_), Some(_)) => {
            out.line("工具表指纹变了：到 ChatGPT 连接器设置里点一次 Refresh。");
        }
        _ => {
            out.line("工具表指纹拿不到，不能判断 ChatGPT 要不要 Refresh；不确定就点一次 Refresh。");
        }
    }
    #[cfg(target_os = "macos")]
    out.note("macOS 上如果用截图功能，重启后跑一次 gld desktop authorize。");
}

fn print_release_notes(version: &str, out: Output) {
    if !out.json {
        out.line(format!(
            "更新说明：https://github.com/xwfe/gld/releases/tag/{version}"
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latest_redirect_yields_a_tag_with_v() {
        assert_eq!(
            tag_from_latest_url("https://github.com/xwfe/gld/releases/tag/v0.11.0")
                .unwrap()
                .as_str(),
            "v0.11.0"
        );
        assert_eq!(
            tag_from_latest_url("https://github.com/xwfe/gld/releases/tag/0.11.0?x=1")
                .unwrap()
                .as_str(),
            "v0.11.0"
        );
    }

    #[test]
    fn versions_compare_by_number() {
        assert_eq!(compare_versions("v0.10.1", "0.10.1"), Ordering::Equal);
        assert_eq!(compare_versions("v0.10.1", "v0.10.2"), Ordering::Less);
        assert_eq!(compare_versions("v0.10.10", "v0.10.9"), Ordering::Greater);
        assert!(normalize_version("0.11.0").unwrap().starts_with('v'));
        assert!(normalize_version("v0.11").is_err());
    }

    #[test]
    fn downgrade_needs_force() {
        assert!(downgrade_refusal("v0.10.1", "v0.0.1", false).is_some());
        assert!(downgrade_refusal("v0.10.1", "v0.0.1", true).is_none());
        assert!(downgrade_refusal("v0.10.1", "v0.10.2", false).is_none());
        assert!(downgrade_refusal("v0.10.1", "v0.10.1", false).is_none());
    }

    #[test]
    fn install_dir_is_the_canonical_exe_parent() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("gld");
        std::fs::write(&exe, "").unwrap();
        let (install, new_exe) = install_paths(&exe.canonicalize().unwrap()).unwrap();
        assert_eq!(install, exe.canonicalize().unwrap().parent().unwrap());
        let expected = if cfg!(windows) { "gld.exe" } else { "gld" };
        assert_eq!(new_exe.file_name().unwrap(), expected);
    }

    #[test]
    fn restart_commands_match_the_documented_managers() {
        let exe = Path::new("/tmp/gld");
        assert_eq!(
            restart_plan(
                &DaemonManager::Launchd("gui/501/dev.gld.daemon".into()),
                exe
            ),
            vec![
                vec!["/tmp/gld".to_string(), "daemon".into(), "stop".into()],
                vec![
                    "launchctl".into(),
                    "kickstart".into(),
                    "gui/501/dev.gld.daemon".into()
                ],
            ]
        );
        assert_eq!(
            restart_plan(&DaemonManager::Systemd, exe),
            vec![vec![
                String::from("systemctl"),
                String::from("--user"),
                String::from("restart"),
                String::from("gld.service"),
            ]]
        );
        assert_eq!(
            restart_plan(&DaemonManager::Direct, exe),
            vec![vec![
                "/tmp/gld".to_string(),
                "daemon".into(),
                "restart".into()
            ]]
        );
    }

    #[test]
    fn node_autostart_action_skips_only_a_running_node() {
        assert_eq!(
            node_autostart_action(false, false),
            NodeAutostartAction::NotInstalled
        );
        assert_eq!(
            node_autostart_action(false, true),
            NodeAutostartAction::NotInstalled
        );
        assert_eq!(
            node_autostart_action(true, false),
            NodeAutostartAction::Refreshed
        );
        assert_eq!(
            node_autostart_action(true, true),
            NodeAutostartAction::SkippedRunning
        );
        assert_eq!(
            NodeAutostartAction::SkippedRunning.as_str(),
            "skipped_running"
        );
    }

    #[test]
    fn preserved_env_reads_generated_service_definitions() {
        let dir = tempfile::tempdir().unwrap();
        let unit = dir.path().join("gld-node.service");
        std::fs::write(
            &unit,
            "[Service]\nExecStart=\"/opt/gld\" \"node\" \"run\"\nEnvironment=\"PATH=/usr/bin:/bin\"\nEnvironment=\"HTTPS_PROXY=http://user:fake@proxy:8080\"\n",
        )
        .unwrap();
        let plist = dir.path().join("gld-node.plist");
        std::fs::write(
            &plist,
            "<plist><dict><key>EnvironmentVariables</key><dict>\n<key>ALL_PROXY</key><string>http://fake:1</string>\n</dict></dict></plist>\n",
        )
        .unwrap();
        let systemd = preserved_env(Some(&unit), "systemd");
        assert!(systemd
            .iter()
            .any(|(key, value)| key.as_str() == "HTTPS_PROXY"
                && value.as_str() == "http://user:fake@proxy:8080"));
        assert!(systemd
            .iter()
            .any(|(key, value)| key.as_str() == "PATH" && value.as_str() == "/usr/bin:/bin"));
        let launchd = preserved_env(Some(&plist), "launchd");
        assert!(launchd
            .iter()
            .any(|(key, value)| key.as_str() == "ALL_PROXY" && value.as_str() == "http://fake:1"));
    }

    #[test]
    fn windows_install_command_stops_on_download_errors() {
        let command = windows_install_command("https://example.test/it's/install.ps1");
        assert!(command.starts_with("$ErrorActionPreference='Stop'; irm '"));
        assert_eq!(
            command,
            "$ErrorActionPreference='Stop'; irm 'https://example.test/it''s/install.ps1' | iex"
        );
    }

    #[test]
    fn install_script_temp_dir_is_unique_and_private() {
        let first = install_script_temp_dir().unwrap();
        let second = install_script_temp_dir().unwrap();
        assert_ne!(first.path(), second.path());
        assert!(first.path().is_dir());
        assert!(second.path().is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(first.path())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o700);
        }
    }
}
