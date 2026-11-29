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
