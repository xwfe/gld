//! 真实 daemon / HTTP / 执行代；只有远端文件落盘那项需要另一个仓库的 ccnm。
#[cfg(unix)]
#[path = "../../../tests/support/ccnm.rs"]
mod ccnm;
mod common;

use common::env::{free_port, Env};
use common::http::post_json;
use gld_core::auth::{AccessStore, CredentialKind, GrantCreation, GrantPermissions, ProjectScope};
use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};

struct Fixture {
    env: Env,
    port: u16,
    selected_confirmation: String,
    all: String,
    reader: String,
}

impl Fixture {
    fn new(bridge: &str) -> Self {
        let env = Env::new();
        env.ok(&["remote", "add", "chosen", "--ccnm", bridge]);
        let state = env.json(&["--json", "ls"]);
        let members = state["service"]["members"].as_array().unwrap();
        let id = members.iter().find(|m| m["name"] == "chosen").unwrap()["id"]
            .as_str()
            .unwrap();
        let store = AccessStore::open_in(env.home.path()).unwrap();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let issue = |name: &str, scope, write, kind| {
            store
                .create_grant(
                    GrantCreation {
                        name: name.into(),
                        scope,
                        permissions: GrantPermissions {
                            write,
                            ..Default::default()
                        },
                        kind,
                        ttl: None,
                        allowed_origins: vec![],
                    },
                    now,
                )
                .unwrap()
                .secret
                .into_string()
        };
        let selected_confirmation = issue(
            "chosen-writer",
            ProjectScope::Selected(vec![id.into()]),
            true,
            CredentialKind::OAuth,
        );
        let all = issue(
            "all-writer",
            ProjectScope::AllProjects,
            true,
            CredentialKind::Token,
        );
        let reader = issue(
            "reader",
            ProjectScope::AllProjects,
            false,
            CredentialKind::Token,
        );
        drop(store);
        let port = free_port();
        env.ok(&["upgrade", "--port", &port.to_string(), "--auth", "oauth"]);
        env.ok(&["start"]);
        Self {
            env,
            port,
            selected_confirmation,
            all,
            reader,
        }
    }

    fn selected_client(&self) -> String {
        common::oauth::connect_a_connector(self.port, &self.selected_confirmation).1
    }

    fn rpc(&self, token: &str, method: &str, params: Value) -> common::http::Reply {
        post_json(
            self.port,
            "/mcp",
            &json!({"jsonrpc":"2.0", "id":1, "method":method, "params":params}).to_string(),
            Some(token),
        )
    }

    fn call(&self, token: &str, tool: &str, args: Value) -> Value {
        let reply = self.rpc(token, "tools/call", json!({"name":tool, "arguments":args}));
        assert_eq!(reply.status, 200, "{}", reply.body);
        let body = reply.json();
        assert!(body["result"].is_object(), "{body}");
        body["result"].clone()
    }

    fn begin(&self, token: &str, member: &str) -> Value {
        self.call(token, "remote_coding_begin", json!({"workspace":member}))["structuredContent"]
            .clone()
    }

    fn advertises_coding(&self, token: &str) -> bool {
        let reply = self.rpc(token, "tools/list", json!({}));
        assert_eq!(reply.status, 200);
        reply.json()["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "remote_coding_begin")
    }

    fn catalog(&self, token: &str) -> Vec<Value> {
        self.call(token, "list_workspaces", json!({}))["structuredContent"]["workspaces"]
            .as_array()
            .unwrap()
            .clone()
    }
}

#[test]
fn http_ccnm_discovery_and_hard_calls_follow_current_members_and_write_limits() {
    // 故意指定不存在的程序：只有实际通过授权并尝试握手才会报 REMOTE_BRIDGE_NOT_STARTED。
    let bin_dir = tempfile::tempdir().unwrap();
    let path = bin_dir.path().join("absent-ccnm");
    let bridge = path.to_str().unwrap();
    let f = Fixture::new(bridge);
    let selected_token = f.selected_client();
    f.env.ok(&["remote", "add", "later", "--ccnm", bridge]);
    f.env.ok(&[
        "remote", "add", "readonly", "--mode", "read", "--ccnm", bridge,
    ]);
    assert!(f.advertises_coding(&selected_token));
    assert!(f.advertises_coding(&f.all));
    assert!(!f.advertises_coding(&f.reader));
    let selected = f.catalog(&selected_token);
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0]["name"], "chosen");
    let all: Vec<_> = f
        .catalog(&f.all)
        .into_iter()
        .filter(|m| m["kind"] == "remote")
        .collect();
    assert_eq!(all.len(), 3);
    for row in &all {
        let writable = row["name"] != "readonly";
        assert_eq!(row["mode"], if writable { "coding" } else { "read" });
        assert_eq!(
            row["tools"]
                .as_array()
                .unwrap()
                .contains(&json!("remote_apply_patch")),
            writable
        );
    }
    for row in f
        .catalog(&f.reader)
        .into_iter()
        .filter(|m| m["kind"] == "remote")
    {
        assert_eq!(row["mode"], "read");
        assert!(!row["tools"]
            .as_array()
            .unwrap()
            .contains(&json!("remote_coding_begin")));
    }
    for (token, member, code) in [
        (&selected_token, "chosen", "REMOTE_BRIDGE_NOT_STARTED"),
        (&selected_token, "later", "WORKSPACE_NOT_IN_HUB"),
        (&f.all, "later", "REMOTE_BRIDGE_NOT_STARTED"),
        (&f.all, "readonly", "REMOTE_IS_READ_ONLY"),
        (&f.reader, "chosen", "GRANT_CANNOT_WRITE_REMOTE"),
    ] {
        assert_eq!(f.begin(token, member)["error"]["code"], code);
    }
    f.env.ok(&["remote", "rm", "chosen"]);
    f.env.ok(&["remote", "add", "chosen", "--ccnm", bridge]);
    assert!(f.catalog(&selected_token).is_empty());
    assert!(!f.advertises_coding(&selected_token));
    assert_eq!(
        f.begin(&selected_token, "chosen")["error"]["code"],
        "WORKSPACE_NOT_IN_HUB"
    );
    assert_eq!(
        f.begin(&f.all, "chosen")["error"]["code"],
        "REMOTE_BRIDGE_NOT_STARTED"
    );
}

#[cfg(unix)]
#[test]
fn two_http_grants_write_real_ccnm_files_without_sharing_a_lease() {
    let Some(bin) = ccnm::ccnm_binary() else {
        eprintln!("跳过真实远端管道：未找到 ccnm，可设置 CCNM_BIN");
        return;
    };
    let remote = ccnm::remote(&bin);
    let later = ccnm::remote(&bin);
    let f = Fixture::new(&remote.member.ccnm_bin);
    let selected_token = f.selected_client();
    let second_client = f.selected_client();
    f.env
        .ok(&["remote", "add", "later", "--ccnm", &later.member.ccnm_bin]);
    let held = f.begin(&f.all, "later")["coding_handle"]
        .as_str()
        .unwrap()
        .to_owned();
    let first = f.begin(&selected_token, "chosen")["coding_handle"]
        .as_str()
        .unwrap()
        .to_owned();
    let patch = |token: &str, workspace: &str, handle: &str, file: &str| {
        f.call(token, "remote_apply_patch",
        json!({"workspace":workspace, "coding_handle":handle, "files":[{"op":"add","path":file,"content":"scoped write\n"}]}))
    };
    assert_eq!(
        f.begin(&f.all, "chosen")["error"]["code"],
        "REMOTE_WRITE_LOCK_BUSY"
    );
    assert_eq!(
        patch(&f.all, "chosen", &first, "foreign.txt")["structuredContent"]["error"]["code"],
        "REMOTE_CODING_HANDLE_UNKNOWN"
    );
    assert_eq!(
        patch(&f.reader, "chosen", &first, "reader.txt")["structuredContent"]["error"]["code"],
        "GRANT_CANNOT_WRITE_REMOTE"
    );
    assert!(!remote.root.join("foreign.txt").exists() && !remote.root.join("reader.txt").exists());
    assert_eq!(
        patch(&second_client, "chosen", &first, "other-client.txt")["structuredContent"]["error"]
            ["code"],
        "REMOTE_CODING_HANDLE_UNKNOWN"
    );
    assert!(!remote.root.join("other-client.txt").exists());
    let written = patch(&selected_token, "chosen", &first, "selected.txt");
    assert_ne!(written["isError"], true, "{written}");
    assert_eq!(
        std::fs::read_to_string(remote.root.join("selected.txt")).unwrap(),
        "scoped write\n"
    );
    // 走真正的撤销广播，不先 end，也不重启 daemon。
    f.env.ok(&["grant", "rm", "chosen-writer"]);
    assert_eq!(f.rpc(&selected_token, "tools/list", json!({})).status, 401);
    assert_eq!(f.rpc(&second_client, "tools/list", json!({})).status, 401);
    let written = patch(&f.all, "later", &held, "future.txt");
    assert_ne!(written["isError"], true, "{written}");
    assert_eq!(
        std::fs::read_to_string(later.root.join("future.txt")).unwrap(),
        "scoped write\n"
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(25);
    let next = loop {
        let result = f.begin(&f.all, "chosen");
        if let Some(handle) = result["coding_handle"].as_str() {
            break handle.to_owned();
        }
        assert_eq!(
            result["error"]["code"], "REMOTE_WRITE_LOCK_BUSY",
            "{result}"
        );
        assert!(std::time::Instant::now() < deadline, "被撤销的写槽未释放");
        std::thread::sleep(std::time::Duration::from_millis(30));
    };
    assert_ne!(first, next);
    let written = patch(&f.all, "chosen", &next, "all.txt");
    assert_ne!(written["isError"], true, "{written}");
    assert_eq!(
        std::fs::read_to_string(remote.root.join("all.txt")).unwrap(),
        "scoped write\n"
    );
    assert_eq!(
        f.call(
            &f.all,
            "remote_coding_end",
            json!({"workspace":"chosen","coding_handle":next})
        )["structuredContent"]["closed"],
        true
    );
}
