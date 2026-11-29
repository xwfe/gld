//! 同一台原生节点用标准 read_file；不借 CCNM、SSH 或本机执行兜底。
use super::*;
use gld_core::auth::{AccessStore, CredentialKind, GrantCreation, GrantPermissions, ProjectScope};
use gld_core::nodes::workspace_handle;

#[test]
fn scoped_native_files_survive_generation_switch_and_hub_restart() {
    let hub = Env::new();
    hub.write("README.md", "hub-only\n");
    let machine = Env::new();
    let ids = projects(&machine, "staying");
    #[cfg(unix)]
    command_tests::prepare_cargo_test(&machine);
    machine.ok(&["set", "web", &format!("name={}", "长".repeat(90))]);
    let registered = register(&hub, "staying", TOKEN_A);
    let machine_id = registered["machine_id"].as_str().unwrap();
    let selected = workspace_handle(machine_id, &ids[0]);
    let other = workspace_handle(machine_id, &ids[1]);
    let (reader, writer, scoped_writer) = {
        let store = AccessStore::open_in(hub.home.path()).unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let issue = |name: &str, scope, write| {
            store
                .create_grant(
                    GrantCreation {
                        name: name.into(),
                        scope,
                        permissions: GrantPermissions {
                            write,
                            ..Default::default()
                        },
                        kind: CredentialKind::Token,
                        ttl: None,
                        allowed_origins: vec![],
                    },
                    now,
                )
                .unwrap()
                .secret
                .into_string()
        };
        (
            issue(
                "node-reader",
                ProjectScope::Selected(vec![selected.clone()]),
                false,
            ),
            issue("all-writer", ProjectScope::AllProjects, true),
            issue(
                "selected-writer",
                ProjectScope::Selected(vec![selected.clone()]),
                true,
            ),
        )
    };
    let service = hub.serve("local", "oauth");
    let gateway_port = free_port();
    let gateway_relay = TlsRelay::new(gateway_port);
    hub.ok(&[
        "gateway",
        "set",
        "--enabled",
        "true",
        "--tunnel",
        "off",
        "--public-url",
        &format!("https://localhost:{}", gateway_relay.port),
        "--port",
        &gateway_port.to_string(),
    ]);
    hub.ok(&["gateway", "start"]);
    hub.ok(&["hub", "set", "--global-gateway", "true"]);
    let relay = TlsRelay::new(service.port);
    let mut gateway_config = config(&machine, &gateway_relay, &registered, TOKEN_A, &ids);
    gateway_config["writable_workspaces"] = json!([ids[0]]);
    let gateway_path = write_config(&machine, "gateway.json", &gateway_config);
    let mut direct_config = gateway_config;
    direct_config["hub_url"] = json!(format!("https://localhost:{}", relay.port));
    direct_config["writable_workspaces"] = json!([ids[0]]);
    direct_config["runnable_workspaces"] = json!([ids[0]]);
    let direct_path = write_config(&machine, "direct.json", &direct_config);
    let saved = std::fs::read(&direct_path).unwrap();
    let call = |token: &str, name: &str, arguments: Value| {
        let reply = post_json(
            service.port,
            "/mcp",
            &json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
            "params":{"name":name,"arguments":arguments}})
            .to_string(),
            Some(token),
        );
        assert_eq!(reply.status, 200, "{}", reply.body);
        reply.json()["result"].clone()
    };
    let read = || {
        call(
            &reader,
            "read_file",
            json!({"workspace":selected,"path":"README.md","_meta":{"gld.node":{"workspace":ids[1]}}}),
        )
    };
    let wait_read = || {
        wait_until(
            "authorized native read did not reach the shared project",
            || {
                let result = read();
                result["_meta"]["gld/workspace"]["id"] == selected
                    && result.to_string().contains("staying/api")
            },
        )
    };
    {
        let _node = NodeProcess::start(&machine, &gateway_path);
        wait_read();
        let denied = call(
            &scoped_writer,
            "exec_command",
            json!({"workspace":selected,"argv":["cargo","test","--locked","--offline"]}),
        );
        assert_eq!(
            denied["structuredContent"]["error"]["code"], "NODE_TOOL_NOT_ALLOWED",
            "{denied}"
        );
        // 只放行文件写入，不需要 --run。
        let add = call(
            &scoped_writer,
            "apply_patch",
            json!({"workspace":selected,"patch":"*** Begin Patch\n*** Add File: file-only.txt\n+created\n*** End Patch","expected_versions":{"file-only.txt":null}}),
        );
        assert_eq!(add["structuredContent"]["ok"], true, "{add}");
        assert_eq!(
            std::fs::read_to_string(machine.project.path().join("api/file-only.txt")).unwrap(),
            "created\n"
        );
    }
    wait_until("gateway connection not released", || {
        gateway_relay.active.load(Ordering::SeqCst) == 0
    });
    wait_until("offline catalog retained usable write authority", || {
        let list = call(&scoped_writer, "list_workspaces", json!({}));
        let row = &list["structuredContent"]["workspaces"][0];
        row["id"] == selected && row["online"] == false && row["tools"] == json!(["read_file"])
    });
    let mut node = NodeProcess::start(&machine, &direct_path);
    wait_read();
    let catalog = call(&reader, "list_workspaces", json!({}));
    let rows = catalog["structuredContent"]["workspaces"]
        .as_array()
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["id"], selected);
    assert_eq!(rows[0]["read_only"], true);
    for outside in [other.as_str(), ids[1].as_str(), "staying/unshared"] {
        let denied = call(
            &reader,
            "read_file",
            json!({"workspace":outside,"path":"README.md"}),
        );
        assert_eq!(
            denied["structuredContent"]["error"]["code"],
            "WORKSPACE_NOT_IN_HUB"
        );
    }
    let escaped = call(
        &reader,
        "read_file",
        json!({"workspace":selected,"path":"../web/README.md"}),
    );
    assert_eq!(escaped["isError"], true, "{escaped}");
    assert!(!escaped.to_string().contains("staying/web"));
    let all = call(&writer, "list_workspaces", json!({}));
    let displayed = all["structuredContent"]["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == other)
        .unwrap();
    assert_eq!(displayed["name"], format!("staying/{}", ids[1]));
    let read_web = call(
        &writer,
        "read_file",
        json!({"workspace":other,"path":"README.md"}),
    );
    assert!(read_web.to_string().contains("staying/web"), "{read_web}");
    assert_eq!(
        call(
            &writer,
            "read_file",
            json!({"workspace":"staying/unshared","path":"README.md"})
        )["structuredContent"]["error"]["code"],
        "WORKSPACE_NOT_IN_HUB"
    );
    let forbidden = post_json(service.port,"/mcp",&json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"apply_patch","arguments":{"workspace":selected,"patch":"unused"}}}).to_string(),Some(&reader)).json();
    assert_eq!(
        forbidden["error"]["data"]["reason"], "unknown_tool",
        "{forbidden}"
    );
    for (name, expected) in [
        ("exec_command", "NODE_TEST_COMMAND_REQUIRED"),
        ("write_stdin", "NODE_TOOL_NOT_ALLOWED"),
    ] {
        let denied = call(
            &writer,
            name,
            json!({"workspace":selected,"patch":"unused","cmd":["unused"]}),
        );
        assert_eq!(
            denied["structuredContent"]["error"]["code"], expected,
            "{denied}"
        );
    }
    assert_eq!(
        std::fs::read_to_string(machine.project.path().join("api/README.md")).unwrap(),
        "staying/api\n"
    );
    let stale_versions = exercise_signed_patches(&machine, &selected, &other, |tool, args| {
        call(&writer, tool, args)
    });
    let patch="*** Begin Patch\n*** Update File: README.md\n@@\n-staying/api edited\n+staying/api final\n*** End Patch";
    let mut request =
        json!({"workspace": selected,"patch":patch,"expected_versions":stale_versions});
    let stale = call(&scoped_writer, "apply_patch", request.clone());
    assert_eq!(
        stale["structuredContent"]["error"]["code"], "FILE_VERSION_CONFLICT",
        "另一 grant 的写入不属于本调用方: {stale}"
    );
    let checked = call(
        &scoped_writer,
        "patch_check",
        json!({"workspace":selected,"patch":patch}),
    );
    request["expected_versions"] = checked["structuredContent"]["observed_versions"].clone();
    let applied = call(&scoped_writer, "apply_patch", request);
    assert_eq!(applied["structuredContent"]["ok"], true, "{applied}");
    assert_eq!(
        std::fs::read_to_string(machine.project.path().join("api/README.md")).unwrap(),
        "staying/api final\nexternal line\n"
    );
    let outside = call(
        &scoped_writer,
        "apply_patch",
        json!({"workspace":other,"patch":patch}),
    );
    assert_eq!(
        outside["structuredContent"]["error"]["code"], "WORKSPACE_NOT_IN_HUB",
        "{outside}"
    );
    let old = hub.json(&["--json", "daemon", "upgrade", "status"]);
    let pid = old["generations"][0]["pid"].as_u64().unwrap() as u32;
    hub.ok(&["daemon", "upgrade", "prepare", env!("CARGO_BIN_EXE_gld")]);
    hub.ok(&["daemon", "upgrade", "switch"]);
    wait_until("old generation did not exit", || {
        !gld_core::platform::platform().is_process_alive(pid)
    });
    wait_read();
    assert_eq!(
        relay.connections(),
        1,
        "execution handoff must preserve the node socket"
    );
    let status = hub.json(&["--json", "daemon", "upgrade", "status"]);
    assert_ne!(status["current"], old["current"]);
    assert_eq!(status["host"]["pid"], old["host"]["pid"]);
    hub.ok(&["hub", "stop"]);
    assert!(std::net::TcpStream::connect(("127.0.0.1", service.port)).is_err());
    hub.ok(&["hub", "start"]);
    wait_read();
    assert_eq!(std::fs::read(&direct_path).unwrap(), saved);
    // 节点在线时走真实 grant rm 回调。文件调用不创建命令会话，不能虚报停止数。
    let removed = hub.json(&["--json", "grant", "rm", "node-reader"]);
    assert_eq!(removed["stoppedCommands"], 0, "{removed}");
    let refused = post_json(
        service.port,
        "/mcp",
        &json!({"jsonrpc":"2.0","id":10,"method":"tools/list"}).to_string(),
        Some(&reader),
    );
    assert_eq!(refused.status, 401);
    let surviving_read = || {
        call(
            &writer,
            "read_file",
            json!({"workspace":selected,"path":"README.md"}),
        )
    };
    assert!(surviving_read().to_string().contains("staying/api"));
    #[cfg(unix)]
    command_tests::exercise_test_sessions(&hub, &machine, &selected, &scoped_writer, &writer, call);
    node.stop();
    wait_until("offline node not reported", || {
        surviving_read()["structuredContent"]["error"]["code"] == "MACHINE_OFFLINE"
    });
    assert_no_daemon(&machine);
}

fn exercise_signed_patches(
    machine: &Env,
    selected: &str,
    other: &str,
    call: impl Fn(&str, Value) -> Value,
) -> Value {
    let patch = "*** Begin Patch\n*** Update File: README.md\n@@\n-staying/api\n+staying/api edited\n*** End Patch";
    let mut args = json!({"workspace": selected, "patch":patch});
    let list = call("list_workspaces", json!({}));
    let projects = list["structuredContent"]["workspaces"].as_array().unwrap();
    let a = projects.iter().find(|p| p["id"] == selected).unwrap();
    let b = projects.iter().find(|p| p["id"] == other).unwrap();
    assert_eq!(
        a["tools"],
        json!([
            "read_file",
            "patch_check",
            "apply_patch",
            "exec_command",
            "read_output",
            "kill_session"
        ])
    );
    assert_eq!(b["tools"], json!(["read_file"]));
    assert_eq!(a["commands"], true);
    for tool in ["patch_check", "apply_patch"] {
        let refused = call(
            tool,
            json!({"workspace":other,"patch":patch,"_meta":{"gld.node":{"permission":"apply_patch"}}}),
        );
        assert_eq!(
            refused["structuredContent"]["error"]["code"],
            "NODE_TOOL_NOT_ALLOWED"
        );
    }
    let bad_batch = "*** Begin Patch\n*** Add File: side.txt\n+side\n*** Add File: ../unshared/out.txt\n+outside\n*** End Patch";
    let outside = call(
        "apply_patch",
        json!({"workspace":selected,"patch":bad_batch,"confirm":true}),
    );
    assert_eq!(outside["isError"], true, "{outside}");
    assert!(!machine.project.path().join("api/side.txt").exists());
    assert!(!machine.project.path().join("unshared/out.txt").exists());
    let checked = call("patch_check", args.clone());
    assert_eq!(checked["structuredContent"]["preflight"], true, "{checked}");
    assert_eq!(
        std::fs::read_to_string(machine.project.path().join("api/README.md")).unwrap(),
        "staying/api\n"
    );
    args["expected_versions"] = checked["structuredContent"]["observed_versions"].clone();
    let actual = machine.project.path().join("api/README.md");
    let versions = args["expected_versions"].clone();
    // 外部改动保留原 hunk，确保拒绝原因确实是版本，而不是上下文匹配失败。
    std::fs::write(&actual, "staying/api\nexternal line\n").unwrap();
    let batched="*** Begin Patch\n*** Add File: side.txt\n+side\n*** Update File: README.md\n@@\n-staying/api\n+staying/api edited\n*** End Patch";
    for tool in ["patch_check", "apply_patch"] {
        let refused = call(
            tool,
            json!({"workspace":selected,"patch":batched,"expected_versions":versions}),
        );
        assert_eq!(
            refused["structuredContent"]["error"]["code"], "FILE_VERSION_CONFLICT",
            "{refused}"
        );
        assert!(!machine.project.path().join("api/side.txt").exists());
        assert_eq!(
            std::fs::read_to_string(&actual).unwrap(),
            "staying/api\nexternal line\n"
        );
    }
    let checked = call("patch_check", json!({"workspace":selected,"patch":patch}));
    args["expected_versions"] = checked["structuredContent"]["observed_versions"].clone();
    let before_commit = args["expected_versions"].clone();
    let applied = call("apply_patch", args);
    assert_eq!(applied["structuredContent"]["ok"], true, "{applied}");
    assert_eq!(
        std::fs::read_to_string(machine.project.path().join("api/README.md")).unwrap(),
        "staying/api edited\nexternal line\n"
    );

    // Hub 仍用握手时的目录，目标机必须按当前工具档拒绝已经在目录里公布的写权限。
    machine.ok(&["set", "api", "tool-profile=read-only"]);
    for tool in ["patch_check", "apply_patch"] {
        let refused = call(
            tool,
            json!({"workspace":selected,"patch":"*** Begin Patch\n*** Add File: after.txt\n+not allowed\n*** End Patch"}),
        );
        assert_eq!(
            refused["structuredContent"]["error"]["code"], "NODE_PROJECT_READ_ONLY",
            "{refused}"
        );
    }
    assert!(!machine.project.path().join("api/after.txt").exists());
    machine.ok(&["set", "api", "tool-profile=compact"]);
    before_commit
}
