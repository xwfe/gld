//! 同一份授权走完本机 HTTP → 配对节点 WSS；主机侧只负责断网、放行测试和核对独立证据。
use super::*;

#[path = "lost_start_reply.rs"]
mod lost_start_reply;

const BEFORE: &str = "pub const VALUE: u8 = 1;";
const AFTER: &str = "pub const VALUE: u8 = 2;";
const TEST: &str = r#"#[cfg(test)] mod value;
#[test]
fn patched_value_survives_disconnect() {
    use std::io::Write;
    std::fs::OpenOptions::new().create(true).append(true).open("starts").unwrap()
        .write_all(b"start\n").unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(45);
    while !std::path::Path::new("finish-test").exists() {
        assert!(std::time::Instant::now() < deadline, "test release timed out");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(value::VALUE, 2);
}
"#;

fn start_workflow(
    hub: &Env,
    machine: &Env,
    source: &str,
    relay_for: impl FnOnce(u16) -> TlsRelay,
) -> (Service, TlsRelay, NodeProcess) {
    let ids = projects(machine, "workflow");
    command_tests::prepare_cargo_project(machine, TEST);
    machine.write("api/src/value.rs", &format!("{source}\n"));

    let registered = register(hub, "workflow", TOKEN_A);
    let handle =
        gld_core::nodes::workspace_handle(registered["machine_id"].as_str().unwrap(), &ids[0]);
    let token = issue_node_token(
        &AccessStore::open_in(hub.home.path()).unwrap(),
        "workflow",
        ProjectScope::Selected(vec![handle.clone()]),
        true,
    );
    let mut service = hub.serve("local", "oauth");
    service.token = token;
    service.workspace = handle;
    let relay = relay_for(service.port);
    let mut cfg = config(machine, &relay, &registered, TOKEN_A, &ids[..1]);
    cfg["hub_url"] = json!(format!("https://localhost:{}", relay.port));
    cfg["writable_workspaces"] = json!([ids[0]]);
    cfg["runnable_workspaces"] = json!([ids[0]]);
    let node = NodeProcess::start(machine, &write_config(machine, "workflow.json", &cfg));
    wait_until("native project not online", || {
        project_online(&service, true)
    });
    (service, relay, node)
}

fn project_online(service: &Service, expected: bool) -> bool {
    let catalog = service.call_raw("list_workspaces", json!({}));
    catalog["workspaces"].as_array().is_some_and(|rows| {
        rows.iter()
            .any(|row| row["id"] == service.workspace && row["online"].as_bool() == Some(expected))
    })
}

fn runs_for(machine: &Env, project: &Path) -> PathBuf {
    machine
        .home
        .path()
        .join("runs")
        .join(gld_core::tools::runs::project_id(project))
}

fn wait_for_successful_record(runs: &Path, session: &str) {
    let record = runs.join(session).join("run.json");
    wait_until("original command did not exit successfully", || {
        std::fs::read(&record)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .is_some_and(|r| {
                if r["status"] == "running" {
                    return false;
                }
                assert_eq!(r["session_id"], session, "{r}");
                assert_eq!(r["status"], "exited", "{r}");
                assert_eq!(r["exit_code"], 0, "{r}");
                true
            })
    });
}

#[test]
fn native_project_recovers_offline_test_result_without_replay() {
    let hub = Env::new();
    let machine = Env::new();
    let (service, relay, mut node) = start_workflow(&hub, &machine, BEFORE, TlsRelay::new);
    let project = machine.project.path().join("api").canonicalize().unwrap();
    let source = service.call_tool("read_file", json!({"path":"src/value.rs"}));
    let original = source["content"].as_str().expect("read source").trim_end();
    assert_eq!(original, BEFORE);
    let version = source["version"].as_str().expect("file version");
    let patch = format!(
        "*** Begin Patch\n*** Update File: src/value.rs\n@@\n-{original}\n+{AFTER}\n*** End Patch"
    );
    let applied = service.call_tool(
        "apply_patch",
        json!({"patch":patch,"expected_versions":{"src/value.rs":version}}),
    );
    assert_eq!(applied["ok"], true, "{applied}");
    assert_eq!(
        std::fs::read_to_string(project.join("src/value.rs")).unwrap(),
        format!("{AFTER}\n")
    );

    // 只发送一次启动；所有轮询都是观察，不在重连后补发命令。
    let started = service.call_tool("exec_command", json!({"argv":["cargo","test","--locked","--offline"],"yield_time_ms":0,"timeout_ms":90000}));
    assert_eq!(started["ok"], true, "{started}");
    let session = started["session_id"].as_str().unwrap();
    let starts = project.join("starts");
    wait_until("Cargo test did not start", || {
        std::fs::read(&starts).ok().as_deref() == Some(b"start\n")
    });
    let output = || service.call_tool("read_output", json!({"session_id":session}));
    let running = output();
    assert_eq!(running["running"], true, "{running}");
    let connections = relay.connections();
    relay.set_available(false);
    wait_until("old WSS connection did not go offline", || {
        relay.active.load(Ordering::SeqCst) == 0 && project_online(&service, false)
    });

    // 保持断网，直接看节点落盘的终态，排除“重连后才又跑了一遍”的假阳性。
    machine.write("api/finish-test", "");
    let runs = runs_for(&machine, &project);
    wait_for_successful_record(&runs, session);

    relay.set_available(true);
    wait_until("same node did not republish its project", || {
        project_online(&service, true)
    });
    assert!(relay.connections() > connections);
    assert_eq!(relay.peak.load(Ordering::SeqCst), 1);
    assert!(node.0.as_mut().unwrap().try_wait().unwrap().is_none());
    let result = output();
    assert_eq!(result["session_id"], session, "{result}");
    assert_eq!(result["command_ok"], true, "{result}");
    assert_eq!(result["exit_code"], 0, "{result}");
    assert_eq!(result["complete"], true, "{result}");
    let stdout = result["content"].as_str().unwrap();
    assert!(
        stdout.contains("test patched_value_survives_disconnect ... ok")
            && stdout.contains("1 passed; 0 failed"),
        "{stdout}"
    );
    assert_eq!(std::fs::read(starts).unwrap(), b"start\n");
    assert_eq!(
        std::fs::read_dir(runs).unwrap().count(),
        1,
        "duplicate command session"
    );
    assert_no_daemon(&machine);
}

#[test]
fn offline_revocation_reclaims_running_test_on_reconnect_without_disturbing_other_grant() {
    const RECLAIM_FIXTURE: &str = r#"
#[test]
fn waits_for_release_or_revocation() {
    std::fs::write("test-process", std::process::id().to_string()).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !std::path::Path::new("finish-test").exists() {
        assert!(std::time::Instant::now() < deadline, "test release timed out");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}
"#;

    let hub = Env::new();
    let machine = Env::new();
    let ids = projects(&machine, "offline-revoke");
    command_tests::prepare_cargo_project(&machine, RECLAIM_FIXTURE);

    let registered = register(&hub, "offline-revoke", TOKEN_A);
    let handle =
        gld_core::nodes::workspace_handle(registered["machine_id"].as_str().unwrap(), &ids[0]);
    let (revoked_token, survivor_token) = {
        let store = AccessStore::open_in(hub.home.path()).unwrap();
        (
            issue_node_token(
                &store,
                "offline-revoked",
                ProjectScope::Selected(vec![handle.clone()]),
                true,
            ),
            issue_node_token(
                &store,
                "offline-survivor",
                ProjectScope::Selected(vec![handle.clone()]),
                true,
            ),
        )
    };

    let mut service = hub.serve("local", "oauth");
    service.token = survivor_token.clone();
    service.workspace = handle.clone();
    let relay = TlsRelay::new(service.port);
    let mut cfg = config(&machine, &relay, &registered, TOKEN_A, &ids[..1]);
    cfg["hub_url"] = json!(format!("https://localhost:{}", relay.port));
    cfg["writable_workspaces"] = json!([ids[0]]);
    cfg["runnable_workspaces"] = json!([ids[0]]);
    let mut node = NodeProcess::start(
        &machine,
        &write_config(&machine, "offline-revoke.json", &cfg),
    );
    wait_until("native project not online", || {
        project_online(&service, true)
    });

    let project = machine.project.path().join("api").canonicalize().unwrap();
    let marker = project.join("test-process");
    let call = |token: &str, name: &str, arguments: Value| {
        let reply = post_json(
            service.port,
            "/mcp",
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": name, "arguments": arguments }
            })
            .to_string(),
            Some(token),
        );
        assert_eq!(reply.status, 200, "{}", reply.body);
        reply.json()["result"].clone()
    };
    let start_test = |token: &str| {
        let result = call(
            token,
            "exec_command",
            json!({
                "workspace": handle,
                "argv": ["cargo", "test", "--locked", "--offline"],
                "yield_time_ms": 0,
                "timeout_ms": 90000
            }),
        );
        assert_eq!(result["structuredContent"]["ok"], true, "{result}");
        let session = result["structuredContent"]["session_id"]
            .as_str()
            .unwrap()
            .to_owned();
        wait_until("fixture did not enter its test", || {
            std::fs::read_to_string(&marker)
                .ok()
                .is_some_and(|s| s.parse::<u32>().is_ok())
        });
        let pid: u32 = std::fs::read_to_string(&marker).unwrap().parse().unwrap();
        std::fs::remove_file(&marker).unwrap();
        (session, pid)
    };

    let (session_a, pid_a) = start_test(&revoked_token);
    let (session_b, pid_b) = start_test(&survivor_token);
    let alive = |pid| gld_core::platform::platform().is_process_alive(pid);
    assert!(alive(pid_a));
    assert!(alive(pid_b));

    // 断开 WSS 连接，使节点处于离线且两个测试仍在运行的状态。
    let connections = relay.connections();
    relay.set_available(false);
    wait_until("WSS connection did not go offline", || {
        relay.active.load(Ordering::SeqCst) == 0 && project_online(&service, false)
    });

    // 断网期间在 Hub 撤销第一个 grant：Hub 立即拒绝其 HTTP 请求，但离线节点上的进程此刻仍在跑。
    let removed = hub.json(&["--json", "grant", "rm", "offline-revoked"]);
    assert_eq!(removed["grant"]["status"], "revoked", "{removed}");
    let refused = post_json(
        service.port,
        "/mcp",
        &json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}).to_string(),
        Some(&revoked_token),
    );
    assert_eq!(refused.status, 401, "{}", refused.body);
    assert!(
        alive(pid_a),
        "node is still offline before reconnect reconciliation"
    );
    assert!(alive(pid_b));

    // 恢复网络：节点重连上线前会先核对离线期间的撤销，只停掉被撤 grant 的运行中测试。
    relay.set_available(true);
    wait_until("same node did not republish its project", || {
        project_online(&service, true)
    });
    assert!(relay.connections() > connections);
    assert!(node.0.as_mut().unwrap().try_wait().unwrap().is_none());
    wait_until("offline-revoked test still alive after reconnect", || {
        !alive(pid_a)
    });
    let runs = runs_for(&machine, &project);
    let revoked_record = runs.join(&session_a).join("run.json");
    wait_until("revoked run record was not finalized as killed", || {
        std::fs::read(&revoked_record)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .is_some_and(|r| r["status"] == "killed")
    });

    // 另一主体既读不到已撤会话，自己的运行中测试也毫发无损，放行后正常取回通过结果。
    assert!(alive(pid_b), "surviving grant test must not be disturbed");
    for tool in ["read_output", "kill_session"] {
        let stolen = call(
            &survivor_token,
            tool,
            json!({"workspace": handle, "session_id": session_a}),
        );
        assert_eq!(
            stolen["structuredContent"]["error"]["code"], "SESSION_NOT_FOUND",
            "{stolen}"
        );
    }
    machine.write("api/finish-test", "");
    wait_for_successful_record(&runs, &session_b);
    let result = call(
        &survivor_token,
        "read_output",
        json!({"workspace": handle, "session_id": session_b}),
    );
    assert_eq!(result["structuredContent"]["command_ok"], true, "{result}");
    assert_eq!(result["structuredContent"]["exit_code"], 0, "{result}");
    assert_eq!(result["structuredContent"]["complete"], true, "{result}");
    assert!(
        result["structuredContent"]["content"]
            .as_str()
            .unwrap()
            .contains("1 passed; 0 failed"),
        "{result}"
    );
    assert_no_daemon(&machine);
}
