//! 当前平台直接启动命令与脚本的既有规则。

#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::Path;

use tokio::process::Command;

#[cfg(windows)]
fn windows_hidden_creation_flags() -> u32 {
    // Match frpc/cloudflared: hide console-subsystem children (python/cmd/powershell)
    // so remote exec_command does not flash a console or steal focus.
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x00000200;
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW
}

pub(super) fn command_for_program(program: &str, args: &[String]) -> Command {
    #[cfg(windows)]
    {
        let extension = Path::new(program)
            .extension()
            .and_then(|value| value.to_str())
            .map(str::to_ascii_lowercase);
        match extension.as_deref() {
            Some("bat") | Some("cmd") => {
                let mut command = Command::new("cmd.exe");
                command.args(["/d", "/s", "/c"]);
                command
                    .as_std_mut()
                    .raw_arg(windows_batch_command_line(program, args));
                command.creation_flags(windows_hidden_creation_flags());
                return command;
            }
            Some("ps1") => {
                let shell = which::which("pwsh")
                    .or_else(|_| which::which("powershell"))
                    .unwrap_or_else(|_| std::path::PathBuf::from("powershell.exe"));
                let mut command = Command::new(shell);
                command
                    .args([
                        "-NoLogo",
                        "-NoProfile",
                        "-NonInteractive",
                        "-ExecutionPolicy",
                        "Bypass",
                        "-File",
                        windows_command_path(program).as_str(),
                    ])
                    .args(args);
                command.creation_flags(windows_hidden_creation_flags());
                return command;
            }
            _ => {}
        }
    }

    let mut command = Command::new(platform_program_arg(program));
    command.args(args);
    #[cfg(windows)]
    command.creation_flags(windows_hidden_creation_flags());
    command
}

#[cfg(windows)]
fn platform_program_arg(program: &str) -> String {
    windows_command_path(program)
}

#[cfg(not(windows))]
fn platform_program_arg(program: &str) -> &str {
    program
}

#[cfg_attr(not(windows), allow(dead_code))]
fn windows_batch_command_line(program: &str, args: &[String]) -> String {
    let mut command_line = String::from("call ");
    command_line.push_str(&windows_batch_token(&windows_command_path(program)));
    for arg in args {
        command_line.push(' ');
        command_line.push_str(&windows_batch_token(arg));
    }
    command_line
}

#[cfg_attr(not(windows), allow(dead_code))]
fn windows_batch_token(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}

/// 构造同步 `std::process::Command`，统一处理 Windows `.cmd`/`.bat`/`.ps1` 包装、无窗标记、
/// Unix 独立进程组以及合成 `PATH` 注入（供编码 Agent 委派与 git 快照子进程复用）。
pub fn std_command_for_program(
    program: &Path,
    args: &[String],
    search_path: Option<&std::ffi::OsStr>,
    new_process_group: bool,
) -> std::process::Command {
    #[cfg(windows)]
    let mut command = {
        let raw = program.to_string_lossy();
        let extension = program
            .extension()
            .and_then(|value| value.to_str())
            .map(str::to_ascii_lowercase);
        let flags = if new_process_group {
            windows_hidden_creation_flags()
        } else {
            0x0800_0000
        };
        match extension.as_deref() {
            Some("bat") | Some("cmd") => {
                let mut cmd = std::process::Command::new("cmd.exe");
                cmd.args(["/d", "/s", "/c"]);
                cmd.raw_arg(windows_batch_command_line(&raw, args));
                cmd.creation_flags(flags);
                cmd
            }
            Some("ps1") => {
                let cwd = Path::new(".");
                let shell = super::resolve::resolve_system_program("pwsh", cwd, search_path)
                    .or_else(|| {
                        super::resolve::resolve_system_program("powershell", cwd, search_path)
                    })
                    .unwrap_or_else(|| std::path::PathBuf::from("powershell.exe"));
                let mut cmd = std::process::Command::new(shell);
                cmd.args([
                    "-NoLogo",
                    "-NoProfile",
                    "-NonInteractive",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-File",
                    windows_command_path(&raw).as_str(),
                ])
                .args(args);
                cmd.creation_flags(flags);
                cmd
            }
            _ => {
                let mut cmd = std::process::Command::new(windows_command_path(&raw));
                cmd.args(args);
                cmd.creation_flags(flags);
                cmd
            }
        }
    };

    #[cfg(not(windows))]
    let mut command = {
        let mut cmd = std::process::Command::new(program);
        cmd.args(args);
        #[cfg(unix)]
        if new_process_group {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        #[cfg(not(unix))]
        let _ = new_process_group;
        cmd
    };

    if let Some(path) = search_path {
        command.env("PATH", path);
    }
    command
}

pub(super) fn platform_command_path(path: &Path) -> std::path::PathBuf {
    #[cfg(windows)]
    {
        std::path::PathBuf::from(windows_command_path(&path.to_string_lossy()))
    }
    #[cfg(not(windows))]
    path.to_path_buf()
}

#[cfg_attr(not(windows), allow(dead_code))]
fn windows_command_path(path: &str) -> String {
    crate::path_clean::strip_windows_verbatim(path).into_owned()
}

#[cfg(test)]
mod cross_platform_tests {
    use super::*;

    #[test]
    fn windows_batch_command_line_cleans_drive_and_unc_verbatim_paths() {
        assert_eq!(
            windows_batch_command_line(
                r"\\?\C:\workspace\Life Brain\run & tooling.cmd",
                &["argument & value".to_string()]
            ),
            r#"call "C:\workspace\Life Brain\run & tooling.cmd" "argument & value""#
        );
        assert_eq!(
            windows_batch_command_line(
                r"\\?\UNC\buildsrv\ci\bootstrap.bat",
                &[r#"quote"arg"#.to_string()]
            ),
            r#"call "\\buildsrv\ci\bootstrap.bat" "quote""arg""#
        );
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn windows_hidden_creation_flags_match_frpc_no_window_pattern() {
        assert_eq!(
            windows_hidden_creation_flags(),
            0x0000_0200 | 0x0800_0000,
            "must keep CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW"
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_scripts_use_their_platform_runners() {
        let batch = command_for_program("C:/workspace/run-anything.cmd", &[]);
        assert_eq!(batch.as_std().get_program().to_string_lossy(), "cmd.exe");
        assert!(batch.as_std().get_args().any(|arg| arg == "/c"));
        assert_eq!(
            windows_batch_command_line(
                r"\\?\C:\workspace\Life Brain\run & tooling.cmd",
                &["argument & value".to_string()]
            ),
            r#"call "C:\workspace\Life Brain\run & tooling.cmd" "argument & value""#
        );

        let script = command_for_program("C:/workspace/run-anything.ps1", &[]);
        let runner = script
            .as_std()
            .get_program()
            .to_string_lossy()
            .to_ascii_lowercase();
        assert!(runner.contains("powershell") || runner.contains("pwsh"));
        assert!(script.as_std().get_args().any(|arg| arg == "-File"));

        // Ensure console-subsystem programs (python.exe) also go through the
        // hidden-window flag path; Command does not expose creation_flags for
        // direct assertion, so this only verifies construction still succeeds.
        let python =
            command_for_program("C:/Python312/python.exe", &["-c".into(), "print(1)".into()]);
        assert_eq!(
            python.as_std().get_program().to_string_lossy(),
            "C:/Python312/python.exe"
        );
    }
}
