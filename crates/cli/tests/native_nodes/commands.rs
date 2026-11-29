//! 项目测试需要真实的调用方授权；只验证文件和临时进程，不使用外部执行器。

use super::*;

pub(super) fn prepare_cargo_project(machine: &Env, lib: &str) {
    machine.write(
        "api/Cargo.toml",
        "[package]\nname='node-test-fixture'\nversion='0.1.0'\nedition='2021'\n[workspace]\n",
    );
    machine.write(
        "api/Cargo.lock",
        "version = 3\n[[package]]\nname='node-test-fixture'\nversion='0.1.0'\n",
    );
    machine.write("api/src/lib.rs", lib);
}

/// 标记来自实际运行的测试子进程，而不是 Hub 的停止计数。
pub(super) fn prepare_cargo_test(machine: &Env) {
    prepare_cargo_project(
        machine,
        r#"#[test] fn waits_for_stop() {
        std::fs::write("test-process", std::process::id().to_string()).unwrap();
        std::thread::sleep(std::time::Duration::from_secs(90));
    }"#,
    );
}

pub(super) fn exercise_test_sessions(
    hub: &Env,
    machine: &Env,
    project: &str,
    to_revoke: &str,
    survivor: &str,
    call: impl Fn(&str, &str, Value) -> Value + Sync,
) {
    let marker = machine.project.path().join("api/test-process");
    let start = |token: &str, yield_ms: u64| {
        let result = call(
            token,
            "exec_command",
            json!({"workspace":project,
            "argv":["cargo","test","--locked","--offline"],"yield_time_ms":yield_ms,"timeout_ms":90000}),
        );
        assert_eq!(result["structuredContent"]["ok"], true, "{result}");
        let session = result["structuredContent"]["session_id"]
            .as_str()
            .unwrap()
            .to_owned();
        session
    };
    let process_id = || {
        wait_until("fixture did not enter its test", || {
            std::fs::read_to_string(&marker)
                .ok()
                .is_some_and(|s| s.parse::<u32>().is_ok())
        });
        let pid: u32 = std::fs::read_to_string(&marker).unwrap().parse().unwrap();
        std::fs::remove_file(&marker).unwrap();
        pid
    };
    let a = start(to_revoke, 0);
    let pid_a = process_id();
    for tool in ["read_output", "kill_session"] {
        let stolen = call(survivor, tool, json!({"workspace":project,"session_id":a}));
        assert_eq!(
            stolen["structuredContent"]["error"]["code"], "SESSION_NOT_FOUND",
            "{stolen}"
        );
    }
    let (b, pid_b) = std::thread::scope(|scope| {
        // B 真正占着同一个 socket，且等待超过普通 RPC 的 5 秒限额。
        let in_flight = scope.spawn(|| start(survivor, 7500));
        let pid = process_id();
        assert!(!in_flight.is_finished());
        let removed = hub.json(&["--json", "grant", "rm", "selected-writer"]);
        assert_eq!(removed["stoppedCommands"], 1, "{removed}");
        (in_flight.join().unwrap(), pid)
    });
    let alive = |pid| gld_core::platform::platform().is_process_alive(pid);
    wait_until("revoked test still alive", || !alive(pid_a));
    assert!(alive(pid_b));
    let output = call(
        survivor,
        "read_output",
        json!({"workspace":project,"session_id":b}),
    );
    assert_eq!(output["structuredContent"]["running"], true, "{output}");
    assert!(
        output["structuredContent"]["content"]
            .as_str()
            .unwrap()
            .contains("running 1 test"),
        "{output}"
    );
    let stopped = call(
        survivor,
        "kill_session",
        json!({"workspace":project,"session_id":b}),
    );
    assert_eq!(stopped["structuredContent"]["ok"], true, "{stopped}");
    wait_until("explicitly stopped test still alive", || !alive(pid_b));
}

fn json_records(path: &Path) -> usize {
    if !path.exists() {
        return 0;
    }
    std::fs::read_dir(path)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                json_records(&entry.path())
            } else {
                usize::from(
                    entry
                        .path()
                        .extension()
                        .is_some_and(|extension| extension == "json"),
                )
            }
        })
        .sum()
}

#[test]
fn legacy_forwarded_authority_cannot_start_commands_or_create_agent_tasks() {
    let hub = Env::new();
    let service = hub.serve("local", "bearer");
    let relay = TlsRelay::new(service.port);
    let machine = Env::new();
    let ids = projects(&machine, "target");
    machine.ok(&["set", "api", "command-policy=all"]);
    let registration = register(&hub, "target", TOKEN_A);
    let mut value = config(&machine, &relay, &registration, TOKEN_A, &ids);
    value["hub_url"] = json!(format!("https://localhost:{}", relay.port));
    value["writable_workspaces"] = json!([ids[0]]);
    value["runnable_workspaces"] = json!([ids[0]]);
    let path = write_config(&machine, "commands.json", &value);
    let before = [
        json_records(&hub.home.path().join("runs")),
        json_records(&hub.home.path().join("agents")),
        json_records(&machine.home.path().join("runs")),
        json_records(&machine.home.path().join("agents")),
    ];
    wait_catalog(&hub, &path, &mut NodeProcess::start(&machine, &path));

    for (name, arguments) in [
        (
            "exec_command",
            json!({"workspace":ids[0],"argv":["sh","-c","echo unauthorized > ran.txt"]}),
        ),
        (
            "agent_manage",
            json!({"workspace":ids[0],"action":"start","title":"unauthorized","objective":"must not create a task"}),
        ),
        (
            "write_stdin",
            json!({"workspace":ids[0],"session_id":"forged-session","text":"echo unauthorized > ran.txt\n"}),
        ),
    ] {
        let reply = service.rpc(
            "tools/call",
            json!({
                "name":name,
                "arguments":arguments,
                "_meta":{
                    "gld.node":{
                        "hub_id":registration["hub_id"],
                        "subject":"local",
                        "read_only":false,
                        "workspace_ids":ids,
                    },
                    "gld/caller":{"kind":"local","key":"local"},
                },
            }),
        );
        assert_auth_not_ready(&reply);
        assert!(!reply.body.contains(TOKEN_A));
    }
    assert!(!machine.project.path().join("api/ran.txt").exists());
    assert!(!machine.project.path().join("web/ran.txt").exists());
    assert!(!hub.project.path().join("ran.txt").exists());
    assert_eq!(
        before,
        [
            json_records(&hub.home.path().join("runs")),
            json_records(&hub.home.path().join("agents")),
            json_records(&machine.home.path().join("runs")),
            json_records(&machine.home.path().join("agents")),
        ],
        "refused network calls must create neither run records nor delegated tasks"
    );
    assert_no_daemon(&machine);
}
