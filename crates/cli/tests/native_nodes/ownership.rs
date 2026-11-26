//! 同一台原生节点用标准 read_file；不借 CCNM、SSH 或本机执行兜底。
use super::*;
use gld_core::auth::{AccessStore, CredentialKind, GrantCreation, GrantPermissions, ProjectScope};
use gld_core::nodes::workspace_handle;

#[test]
fn scoped_native_read_survives_generation_switch_and_hub_restart() {
    let hub = Env::new();
    hub.write("README.md", "hub-only\n");
    let machine = Env::new();
    let ids = projects(&machine, "staying");
    let registered = register(&hub, "staying", TOKEN_A);
    let machine_id = registered["machine_id"].as_str().unwrap();
    let selected = workspace_handle(machine_id, &ids[0]);
    let other = workspace_handle(machine_id, &ids[1]);
    let (reader, writer) = {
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
    let gateway_config = config(&machine, &gateway_relay, &registered, TOKEN_A, &ids);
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
    }
    wait_until("gateway connection not released", || {
        gateway_relay.active.load(Ordering::SeqCst) == 0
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
    for name in ["apply_patch", "exec_command"] {
        let denied = call(
            &writer,
            name,
            json!({"workspace":selected,"patch":"unused","cmd":["unused"]}),
        );
        assert_eq!(
            denied["structuredContent"]["error"]["code"], "NODE_TOOL_NOT_ALLOWED",
            "{denied}"
        );
    }
    assert_eq!(
        std::fs::read_to_string(machine.project.path().join("api/README.md")).unwrap(),
        "staying/api\n"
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
    node.stop();
    wait_until("offline node not reported", || {
        read()["structuredContent"]["error"]["code"] == "MACHINE_OFFLINE"
    });
    assert_no_daemon(&machine);
}
