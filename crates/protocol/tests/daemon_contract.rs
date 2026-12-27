//! 固定 JSON 样例用于验证 Rust 类型迁移没有一起改动收发两侧的线格式。

use gld_protocol::daemon::{
    Request, Response, RpcError, FIRST_PROTOCOL_WITH_GENERATIONS, PROTOCOL_VERSION,
};
use serde_json::{json, Value};

fn canonical_request(input: Value, expected: Value) {
    let request: Request = serde_json::from_value(input).unwrap();
    assert_eq!(serde_json::to_value(request).unwrap(), expected);
}

#[test]
fn application_inputs_keep_legacy_defaults_and_field_names() {
    canonical_request(
        json!({"op":"resolve_workspace","target":{}}),
        json!({"op":"resolve_workspace","target":{"selector":null,"cwd":null}}),
    );
    canonical_request(
        json!({"op":"create_workspace","path":"project","options":{}}),
        json!({"op":"create_workspace","path":"project","options":{
            "name":null,"mcp_port":null,"actions_port":null
        }}),
    );
    canonical_request(
        json!({"op":"hub_add_remote","spec":{"name":"","node":"","workspace":"example"}}),
        json!({"op":"hub_add_remote","spec":{
            "name":"","node":"","workspace":"example","ccnmBin":"","mode":""
        }}),
    );
    canonical_request(
        json!({"op":"set_runtime_settings","runtime":{}}),
        json!({"op":"set_runtime_settings","runtime":{
            "executablePaths":"","aiInstructions":"","instructionSources":[],
            "skillSources":[],"customInstructionPaths":"","customSkillPaths":"",
            "hiddenSkills":[],"allowLanAccess":false,"restoreRuntimeStateOnLaunch":false
        }}),
    );
}

#[test]
fn planning_and_prune_keep_existing_state_spellings() {
    canonical_request(
        json!({"op":"update_plan","target":{"selector":"workspace"},"plan_id":"plan",
            "status":"awaiting_acceptance","step_updates":[{"step_id":"step","status":"in_progress"}],
            "focus":null}),
        json!({"op":"update_plan","target":{"selector":"workspace","cwd":null},"plan_id":"plan",
            "status":"awaiting_acceptance","step_updates":[{
                "step_id":"step","status":"in_progress","notes":null
            }],"focus":null}),
    );
    canonical_request(
        json!({"op":"prune","confirmed":{"missingProjects":[],"leftovers":[{
            "kind":"runs","path":"runs/example","bytes":9
        }]}}),
        json!({"op":"prune","confirmed":{"missingProjects":[],"leftovers":[{
            "kind":"runs","path":"runs/example","bytes":9,"project":""
        }],"busy":[],"applied":false,"failures":[]}}),
    );
}

#[test]
fn dismiss_agent_task_uses_the_version_22_daemon_contract() {
    assert_eq!(PROTOCOL_VERSION, 23);
    for input in [
        json!({"op":"dismiss_agent_task","task_id":"task"}),
        json!({"op":"dismiss_agent_task","task_id":"task","note":"checked"}),
    ] {
        canonical_request(input.clone(), input);
    }
}

#[test]
fn optional_overrides_and_flags_keep_omission_rules() {
    canonical_request(
        json!({"op":"approve_agent_task","task_id":"task"}),
        json!({"op":"approve_agent_task","task_id":"task"}),
    );
    canonical_request(
        json!({"op":"approve_agent_task","task_id":"task","agent":"codex","model":"model","effort":"high"}),
        json!({"op":"approve_agent_task","task_id":"task","agent":"codex","model":"model","effort":"high"}),
    );
    canonical_request(
        json!({"op":"desktop_probe"}),
        json!({"op":"desktop_probe","only_if_used":false}),
    );
    canonical_request(
        json!({"op":"switch_mcp_servers","names":["example"],"on":false}),
        json!({"op":"switch_mcp_servers","names":["example"],"on":false,"all":false}),
    );
    canonical_request(
        json!({"op":"frp_snippet","target":{},"kind":"actions"}),
        json!({"op":"frp_snippet","target":{"selector":null,"cwd":null},"kind":"actions","reveal":false}),
    );
    canonical_request(
        json!({"op":"delete_frp_profile","id":"profile"}),
        json!({"op":"delete_frp_profile","id":"profile","force":false}),
    );
}

#[test]
fn response_envelopes_and_error_display_keep_the_wire_contract() {
    let ok: Response = Ok(json!({"value":7})).into();
    assert_eq!(
        serde_json::to_value(ok).unwrap(),
        json!({"status":"ok","result":{"value":7}})
    );
    for (code, error) in [
        ("app", RpcError::app("message")),
        ("protocol", RpcError::protocol("message")),
        ("internal", RpcError::internal("message")),
    ] {
        assert_eq!(error.to_string(), "message");
        let response: Response = Err(error).into();
        let fixture = json!({"status":"error","error":{"code":code,"message":"message"}});
        assert_eq!(serde_json::to_value(response).unwrap(), fixture);
        let decoded: Response = serde_json::from_value(fixture).unwrap();
        assert_eq!(decoded.into_result().unwrap_err().to_string(), "message");
    }
    assert_eq!(PROTOCOL_VERSION, 23);
    assert_eq!(FIRST_PROTOCOL_WITH_GENERATIONS, 16);
}

#[test]
fn waiver_approval_requests_are_local_planning_inputs() {
    canonical_request(
        json!({"op":"approve_waiver","target":{},"link_id":"waiver-1"}),
        json!({"op":"approve_waiver","target":{"selector":null,"cwd":null},"link_id":"waiver-1"}),
    );
    canonical_request(
        json!({"op":"reject_waiver","target":{},"link_id":"waiver-1"}),
        json!({"op":"reject_waiver","target":{"selector":null,"cwd":null},"link_id":"waiver-1","reason":null}),
    );
}

#[test]
fn unified_grant_creation_rotation_and_tunnel_binding_have_explicit_v23_inputs() {
    canonical_request(
        json!({"op":"create_grant","spec":{"name":"mobile"}}),
        json!({"op":"create_grant","spec":{
            "name":"mobile","projects":[],"all":false,"via":"token",
            "write":false,"serviceAccess":false,"ttl":null,"allowedOrigins":[]
        }}),
    );
    canonical_request(
        json!({"op":"create_grant","spec":{
            "name":"personal","via":"oauth","write":true,"serviceAccess":true
        }}),
        json!({"op":"create_grant","spec":{
            "name":"personal","projects":[],"all":false,"via":"oauth",
            "write":true,"serviceAccess":true,"ttl":null,"allowedOrigins":[]
        }}),
    );
    canonical_request(
        json!({"op":"rotate_grant","selector":"mobile"}),
        json!({"op":"rotate_grant","selector":"mobile","ttl":null}),
    );
    canonical_request(
        json!({"op":"bind_tunnel","selector":"mobile"}),
        json!({"op":"bind_tunnel","selector":"mobile"}),
    );
    canonical_request(
        json!({"op":"bind_tunnel","selector":"mobile","tunnel":"tunnel_0123456789abcdef0123456789abcdef"}),
        json!({"op":"bind_tunnel","selector":"mobile","tunnel":"tunnel_0123456789abcdef0123456789abcdef"}),
    );
    canonical_request(json!({"op":"unbind_tunnel"}), json!({"op":"unbind_tunnel"}));
    assert!(serde_json::from_value::<Request>(json!({
        "op":"create_grant","spec":{"name":"mobile","unknownField":true}
    }))
    .is_err());
    for retired in [
        "add_grant",
        "add_browser_grant",
        "create_token_grant",
        "rotate_token_grant",
    ] {
        assert!(serde_json::from_value::<Request>(json!({"op": retired})).is_err());
    }
}
