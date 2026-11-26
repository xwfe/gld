use std::path::{Path, PathBuf};

use base64::Engine;
use gld_core::bridge::member::{CcnmMember, Mode};
use serde_json::json;

/// 哪来的 ccnm。没有就整组跳过。
pub fn ccnm_binary() -> Option<PathBuf> {
    if let Some(from_env) = std::env::var_os("CCNM_BIN") {
        let path = PathBuf::from(from_env)
            .canonicalize()
            .expect("CCNM_BIN 应指向已构建的 ccnm");
        assert!(path.is_file(), "CCNM_BIN 不是文件");
        return Some(path);
    }
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../ccnm");
    ["debug", "release"]
        .iter()
        .map(|profile| repo.join("target").join(profile).join("ccnm"))
        .find(|candidate| candidate.is_file())
}

/// 一台"远端"：ccnm 的配置、一棵项目树，和那个替代 SSH 的包装脚本。
pub struct Remote {
    _dir: tempfile::TempDir,
    pub root: PathBuf,
    pub member: CcnmMember,
}

pub fn remote(ccnm: &Path) -> Remote {
    let dir = tempfile::tempdir().expect("临时目录");
    // 解析成真实路径：macOS 的 /var 是指向 /private/var 的符号链接，而 ccnm 的
    // 凭据检查对"路径可达性未知"是 fail-closed 的。
    let base = dir.path().canonicalize().expect("真实路径");
    let root = base.join("project");
    for sub in ["project", "home", "state"] {
        std::fs::create_dir_all(base.join(sub)).expect("建目录");
    }
    std::fs::write(root.join("hello.txt"), "one\n").expect("写文件");

    let config = base.join("config.toml");
    std::fs::write(
        &config,
        format!(
            r#"
this = "runtime"

[nodes.runtime]

[workspaces.demo]
root = "{root}"
agent_node = "runtime"
external_mcp = "coding"
allow_unconfined_exec = true
"#,
            root = root.display()
        ),
    )
    .expect("写配置");

    let script = base.join("fake-bridge.sh");
    std::fs::write(
        &script,
        format!(
            r#"#!/bin/sh
# gld 发过来的是 `mcp bridge demo --node runtime --mode <read|coding>`。
# 真 bridge 会 exec 成一条 ssh；本机没有那一跳，所以直接起 SSH 那头的东西。
set -e
case "$*" in
  *coding*) payload="{coding}" ;;
  *)        payload="{read}" ;;
esac
# env -i 把环境清干净：ccnm 的凭据边界检查看的是"执行身份能碰到什么"，
# 从开发机继承一整份环境过去，它会（正确地）拒绝开会话。真部署里 SSH
# 那头本来就是干净环境，这里只是把同一件事补上。
exec env -i PATH="$PATH" HOME="{home}" XDG_STATE_HOME="{state}" \
     CCNM_CONFIG="{config}" "{ccnm}" internal mcp-serve --payload "$payload"
"#,
            config = config.display(),
            home = base.join("home").display(),
            state = base.join("state").display(),
            coding = payload("coding"),
            read = payload("read"),
            ccnm = ccnm.display(),
        ),
    )
    .expect("写脚本");
    std::fs::set_permissions(
        &script,
        <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o755),
    )
    .expect("给脚本执行位");

    Remote {
        _dir: dir,
        root,
        member: CcnmMember {
            id: "remote".into(),
            name: "remote".into(),
            ccnm_bin: script.display().to_string(),
            node: "runtime".into(),
            workspace: "demo".into(),
            max_mode: Mode::Coding,
        },
    }
}

/// ccnm internal 协议 5 的 payload，和它自己的中立客户端测试拼法一样。
fn payload(mode: &str) -> String {
    let body = json!({
        "protocol": 5, "workspace": "demo",
        "session": format!("gld-x04-{mode}"), "mode": mode,
    });
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(body.to_string())
}
