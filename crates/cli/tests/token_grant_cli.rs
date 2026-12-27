//! 专用 API token 通过正常 CLI 签发、轮换和撤销，再经真实 HTTP 验证权限与会话归属。

mod common;

use common::env::{free_port, Env};
use common::http::{post_json, Reply};
use gld_core::app::GrantDto;
use gld_core::auth::{parse_credential, CredentialKind, ProjectScope};
use serde_json::{json, Value};

fn rpc(port: u16, token: &str, method: &str, params: Value) -> Reply {
    post_json(
        port,
        "/mcp",
        &json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).to_string(),
        Some(token),
    )
}

fn tool_reply(port: u16, token: &str, name: &str, arguments: Value) -> Reply {
    rpc(
        port,
        token,
        "tools/call",
        json!({"name": name, "arguments": arguments}),
    )
}

fn tool(port: u16, token: &str, name: &str, arguments: Value) -> Value {
    let reply = tool_reply(port, token, name, arguments);
    assert_eq!(reply.status, 200, "{}", reply.body);
    let body = reply.json();
    assert!(body.get("error").is_none(), "{}", reply.body);
    assert_ne!(body["result"]["isError"], true, "{}", reply.body);
    let result = body["result"]["structuredContent"].clone();
    assert_eq!(result["ok"], true, "{}", reply.body);
    result
}

fn issue(env: &Env, args: &[&str]) -> (GrantDto, String) {
    let text = env.ok(args);
    let value: Value = serde_json::from_str(&text).expect("issued credential JSON");
    let secret = value["secret"]
        .as_str()
        .expect("one-time secret")
        .to_string();
    assert!(parse_credential(&secret, CredentialKind::Token).is_ok());
    assert_eq!(
        text.matches(&secret).count(),
        1,
        "secret must be delivered only once"
    );
    let grant = serde_json::from_value(value["grant"].clone()).expect("grant metadata");
    (grant, secret)
}

fn start(env: &Env) -> u16 {
    let port = free_port();
    env.ok(&["upgrade", "--port", &port.to_string(), "--auth", "oauth"]);
    env.ok(&["start"]);
    port
}

fn assert_secrets_absent_from_listing(env: &Env, secrets: &[&str]) {
    for text in [env.ok(&["--json", "grant", "ls"]), env.ok(&["grant", "ls"])] {
        for secret in secrets {
            assert!(!text.contains(secret), "grant listing disclosed a secret");
        }
        assert!(!text.contains("secretDigest"));
    }
}

#[test]
fn default_token_is_issued_offline_and_reads_future_projects_without_write_authority() {
    let env = Env::new();
    // 首份授权不依赖既有项目或运行中的 Hub。
    let (grant, token) = issue(&env, &["--json", "grant", "add", "reader"]);
    assert_eq!(grant.scope, ProjectScope::AllProjects);
    assert!(!grant.permissions.write);
    assert!(grant.permissions.service.is_empty());
    assert_eq!(
        grant.credential.expires_at_unix_secs.unwrap() - grant.credential.issued_at_unix_secs,
        30 * 24 * 3600
    );
    assert_secrets_absent_from_listing(&env, &[&token]);

    env.write("visible.txt", "cli-token-visible-marker\n");
    env.ok(&["add", ".", "--name", "api"]);
    let port = start(&env);
    let initialized = rpc(
        port,
        &token,
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "token-cli-test", "version": "1"}
        }),
    );
    assert_eq!(initialized.status, 200, "{}", initialized.body);
    let read = tool(
        port,
        &token,
        "read_file",
        json!({"workspace": "api", "path": "visible.txt"}),
    );
    assert!(read.to_string().contains("cli-token-visible-marker"));

    let later = tempfile::tempdir().unwrap();
    std::fs::write(later.path().join("future.txt"), "dynamic-token-project\n").unwrap();
    env.ok(&["add", later.path().to_str().unwrap(), "--name", "later"]);
    let future = tool(
        port,
        &token,
        "read_file",
        json!({"workspace": "later", "path": "future.txt"}),
    );
    assert!(future.to_string().contains("dynamic-token-project"));

    let denied = tool_reply(
        port,
        &token,
        "apply_patch",
        json!({
            "workspace": "api",
            "patch": "*** Begin Patch\n*** Add File: forbidden.txt\n+denied\n*** End Patch\n"
        }),
    );
    let body = denied.json();
    assert!(body["result"]["isError"] == true || body["error"].is_object());
    assert!(!env.project.path().join("forbidden.txt").exists());
}

#[test]
fn selected_token_uses_live_hub_scope_and_explicit_write_and_ttl() {
    let env = Env::new();
    env.write("visible.txt", "selected-project-marker\n");
    env.ok(&["add", ".", "--name", "api"]);
    let other = tempfile::tempdir().unwrap();
    std::fs::write(other.path().join("private.txt"), "other-project-marker\n").unwrap();
    env.ok(&["add", other.path().to_str().unwrap(), "--name", "other"]);
    let port = start(&env);
    let daemon_pid = env.json(&["--json", "daemon", "status"])["info"]["pid"]
        .as_u64()
        .expect("running daemon pid");
    for method in ["initialize", "tools/list"] {
        let pending = post_json(
            port,
            "/mcp",
            &json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": {}}).to_string(),
            None,
        );
        assert_eq!(pending.status, 503, "{}", pending.body);
        assert_eq!(pending.json()["error"], "AUTH_NOT_READY");
    }

    let (selected, reader) = issue(
        &env,
        &["--json", "grant", "add", "selected", "api", "--ttl", "1h"],
    );
    for method in ["initialize", "tools/list"] {
        let ready = rpc(port, &reader, method, json!({}));
        assert_eq!(ready.status, 200, "{}", ready.body);
    }
    assert_eq!(
        env.json(&["--json", "daemon", "status"])["info"]["pid"].as_u64(),
        Some(daemon_pid),
        "first grant issuance must publish to the running daemon without restart"
    );
    let listed = tool(port, &reader, "list_workspaces", json!({}));
    let projects = listed["workspaces"].as_array().unwrap();
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0]["name"], "api");
    assert_eq!(
        selected.scope,
        ProjectScope::Selected(vec![projects[0]["id"].as_str().unwrap().to_string()])
    );
    assert!(!selected.permissions.write);
    assert!(selected.permissions.service.is_empty());
    assert_eq!(
        selected.credential.expires_at_unix_secs.unwrap() - selected.credential.issued_at_unix_secs,
        3600
    );
    let denied_read = tool_reply(
        port,
        &reader,
        "read_file",
        json!({"workspace": "other", "path": "private.txt"}),
    );
    assert_eq!(denied_read.json()["result"]["isError"], true);
    assert!(!denied_read.body.contains("other-project-marker"));

    let (writer, token) = issue(
        &env,
        &[
            "--json", "grant", "add", "writer", "api", "--write", "--ttl", "none",
        ],
    );
    assert!(writer.permissions.write);
    assert!(writer.permissions.service.is_empty());
    assert_eq!(writer.credential.expires_at_unix_secs, None);
    tool(
        port,
        &token,
        "apply_patch",
        json!({
            "workspace": "api",
            "patch": "*** Begin Patch\n*** Add File: allowed.txt\n+explicit-write\n*** End Patch\n"
        }),
    );
    assert_eq!(
        std::fs::read_to_string(env.project.path().join("allowed.txt")).unwrap(),
        "explicit-write\n"
    );
    let outside = tool_reply(
        port,
        &token,
        "apply_patch",
        json!({
            "workspace": "other",
            "patch": "*** Begin Patch\n*** Add File: forbidden.txt\n+denied\n*** End Patch\n"
        }),
    );
    assert_eq!(outside.json()["result"]["isError"], true);
    assert!(!other.path().join("forbidden.txt").exists());

    let before = env.json(&["--json", "grant", "ls"]);
    for ttl in ["0s", "1w", " 1h", "18446744073709551615d"] {
        let rejected = env.gld(&["grant", "add", "invalid", "--ttl", ttl]);
        assert!(!rejected.status.success(), "invalid TTL accepted");
    }
    let conflict = env.gld(&["grant", "add", "invalid", "api", "--all"]);
    assert!(
        !conflict.status.success(),
        "Selected and All accepted together"
    );
    assert_eq!(env.json(&["--json", "grant", "ls"]), before);
    assert_secrets_absent_from_listing(&env, &[&reader, &token]);
}

#[test]
fn online_token_rotation_preserves_the_original_command_owner_and_revocation_takes_effect() {
    let env = Env::new();
    env.ok(&["add", ".", "--name", "api"]);
    let port = start(&env);
    let (original, old_token) = issue(
        &env,
        &[
            "--json", "grant", "add", "writer", "api", "--write", "--ttl", "1h",
        ],
    );

    // rustc 是执行本套测试已有的工具，三平台都无需额外安装命令或 shell。
    let command = tool(
        port,
        &old_token,
        "exec_command",
        json!({
            "workspace": "api",
            "argv": ["rustc", "--version"],
            "yield_time_ms": 30000
        }),
    );
    assert_eq!(command["exit_code"], 0, "{command}");
    let session_id = command["session_id"].as_str().unwrap();
    let (_, other_token) = issue(
        &env,
        &["--json", "grant", "add", "another", "api", "--write"],
    );
    let foreign = tool_reply(
        port,
        &other_token,
        "read_output",
        json!({"workspace": "api", "session_id": session_id}),
    );
    assert_eq!(foreign.json()["result"]["isError"], true);

    let (rotated, new_token) = issue(
        &env,
        &["--json", "grant", "rotate", "writer", "--ttl", "2h"],
    );
    assert_eq!(rotated.id, original.id);
    assert_eq!(
        rotated.credential.revision,
        original.credential.revision + 1
    );
    assert_ne!(new_token, old_token);
    assert_eq!(
        rotated.credential.expires_at_unix_secs.unwrap() - rotated.credential.issued_at_unix_secs,
        7200
    );
    let stale = rpc(port, &old_token, "tools/list", json!({}));
    assert_eq!(stale.status, 401);
    let output = tool(
        port,
        &new_token,
        "read_output",
        json!({"workspace": "api", "session_id": session_id}),
    );
    assert!(output.to_string().contains("rustc "), "{output}");

    let (renewed, final_token) = issue(&env, &["--json", "grant", "rotate", "writer"]);
    assert_eq!(renewed.id, original.id);
    assert_eq!(renewed.credential.revision, rotated.credential.revision + 1);
    assert_eq!(
        renewed.credential.expires_at_unix_secs.unwrap() - renewed.credential.issued_at_unix_secs,
        rotated.credential.expires_at_unix_secs.unwrap() - rotated.credential.issued_at_unix_secs,
        "omitted TTL must preserve the previous valid lifetime"
    );
    assert_ne!(final_token, new_token);
    assert_eq!(rpc(port, &new_token, "tools/list", json!({})).status, 401);
    let renewed_access = rpc(port, &final_token, "tools/list", json!({}));
    assert_eq!(renewed_access.status, 200, "{}", renewed_access.body);
    assert_secrets_absent_from_listing(&env, &[&old_token, &new_token, &final_token, &other_token]);

    env.ok(&["grant", "rm", "writer"]);
    let revoked = rpc(port, &final_token, "tools/list", json!({}));
    assert_eq!(revoked.status, 401);
    let unaffected = rpc(port, &other_token, "tools/list", json!({}));
    assert_eq!(unaffected.status, 200, "{}", unaffected.body);
}

#[test]
fn explicit_service_access_requires_all_projects_and_unlocks_global_prompts() {
    let env = Env::new();
    env.ok(&["add", ".", "--name", "api"]);
    let port = start(&env);

    // 限定范围项目拒绝 --service-access；非 URL 方式拒绝 --origin。
    assert!(!env
        .gld(&["grant", "add", "bad-scoped", "api", "--service-access"])
        .status
        .success());
    assert!(!env
        .gld(&[
            "grant",
            "add",
            "bad-origin",
            "--origin",
            "chrome-extension://kngiafgkdnlkgmefdafaibkibegkcaef",
        ])
        .status
        .success());

    let (plain_grant, plain_token) = issue(&env, &["--json", "grant", "add", "plain"]);
    assert!(plain_grant.permissions.service.is_empty());
    let denied_global = tool_reply(
        port,
        &plain_token,
        "prompt_manage",
        json!({"workspace": "api", "action": "list", "scope": "global"}),
    );
    assert_eq!(denied_global.json()["result"]["isError"], true);

    let (svc_grant, svc_token) = issue(
        &env,
        &[
            "--json",
            "grant",
            "add",
            "operator-like",
            "--service-access",
        ],
    );
    assert!(svc_grant.permissions.service.user_prompts);
    assert!(svc_grant.permissions.service.machine_mcp);
    assert!(svc_grant.permissions.service.managed_workspaces);
    let allowed_global = tool(
        port,
        &svc_token,
        "prompt_manage",
        json!({"workspace": "api", "action": "list", "scope": "global"}),
    );
    assert_eq!(allowed_global["ok"], true);
    assert_secrets_absent_from_listing(&env, &[&plain_token, &svc_token]);
}
