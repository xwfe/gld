//! 节点只在验签后解释这份权限；发行方取自已钉住的连接，不接受请求自报。
use super::config::valid_id;
use crate::auth::{AuthContext, CallerIdentity};
use crate::generation::wire::{kind_from_wire, kind_to_wire, subject_from_wire, subject_to_wire};
use gld_protocol::node::{FileAuthority, Permission, CAPABILITY, VERSION};
use serde::Deserialize;
use serde_json::{json, Value};

pub const META_KEY: &str = CAPABILITY;
/// 构造会话与回收共用的发行方键；只接受配对配置里的 HubId。
pub fn issuer_scope(hub_id: &str) -> Result<String, String> {
    if !valid_id(hub_id) {
        return Err("Invalid native Hub ID".into());
    }
    Ok(format!("node:{hub_id}:hub"))
}

pub fn forwarded_meta(
    auth: &AuthContext,
    handle: &str,
    target: &str,
    permission: Permission,
) -> Result<Value, String> {
    let CallerIdentity::McpClient { grant_id, subject } = auth.identity() else {
        return Err("Native projects require a grant-bound MCP client".into());
    };
    if auth.is_node_project_call()
        || auth.scope() != crate::hub::HUB_SCOPE
        || !auth.allows_project(handle)
        || !valid_id(target)
    {
        return Err("Native project is outside the authorized scope".into());
    }
    if permission.requires_write() && !auth.may_write_project() {
        return Err("This operation requires a project write grant".into());
    }
    Ok(json!({META_KEY: FileAuthority {
        version: VERSION, grant_id: grant_id.clone(), subject: subject_to_wire(subject),
        credential_kind: kind_to_wire(auth.credential_kind().ok_or("Missing credential purpose")?),
        workspace: target.into(), permission,
    }}))
}

pub fn auth_from_meta(
    params: &Value,
    verified_hub: &str,
    shares: &[String],
    writable: &[String],
) -> Result<AuthContext, String> {
    auth_from_project_meta(params, verified_hub, shares, writable, &[])
}

pub(super) fn auth_from_project_meta(
    params: &Value,
    verified_hub: &str,
    shares: &[String],
    writable: &[String],
    runnable: &[String],
) -> Result<AuthContext, String> {
    let meta: FileAuthority = FileAuthority::deserialize(&params["_meta"][META_KEY])
        .map_err(|_| "Invalid native project authority")?;
    if meta.version != VERSION
        || !valid_id(&meta.workspace)
        || params["name"].as_str().and_then(Permission::for_tool) != Some(meta.permission)
        || (meta.permission.requires_write() && !writable.contains(&meta.workspace))
        || (meta.permission.requires_tests() && !runnable.contains(&meta.workspace))
        || params["arguments"]["workspace"] != meta.workspace
        || params["arguments"].get("_meta").is_some()
        || !shares.contains(&meta.workspace)
    {
        return Err(
            "Native project authority does not match this operation or shared project".into(),
        );
    }
    // grant 身份不变，只投影本次目标；整份 Hub 范围、服务能力和写权限不进节点。
    AuthContext::verified_node_file(
        issuer_scope(verified_hub)?,
        meta.grant_id,
        meta.workspace,
        kind_from_wire(meta.credential_kind),
        subject_from_wire(meta.subject),
        meta.permission.requires_write(),
    )
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::{Grant, GrantPermissions, GrantStatus, ProjectScope};
    use serde_json::json;

    const HUB: &str = "11111111111111111111111111111111";
    const OTHER: &str = "22222222222222222222222222222222";
    const PROJECT: &str = "33333333333333333333333333333333";

    #[test]
    fn local_operator_cannot_be_serialized_as_a_network_caller() {
        assert!(forwarded_meta(
            &AuthContext::local_operator(),
            "n_test",
            PROJECT,
            Permission::ReadFile
        )
        .is_err());
    }

    #[test]
    fn missing_and_invalid_metadata_are_rejected() {
        for params in [
            Value::Null,
            json!({}),
            json!({"_meta":null}),
            json!({"_meta":{META_KEY:"invalid"}}),
        ] {
            assert!(auth_from_meta(&params, HUB, &[PROJECT.into()], &[]).is_err());
        }
    }

    #[test]
    fn legacy_subject_metadata_cannot_create_a_project_grant() {
        let meta = json!({META_KEY:{"hub_id":HUB,"subject":"hub:secret"}});
        for params in [
            json!({"_meta":meta}),
            json!({"arguments":{"workspace":PROJECT,"_meta":meta}}),
            json!({"_meta":meta,"arguments":{"workspace":PROJECT,"writable_workspaces":[PROJECT]}}),
        ] {
            assert!(auth_from_meta(&params, HUB, &[PROJECT.into()], &[]).is_err());
        }
    }

    #[test]
    fn signed_projection_preserves_original_subject_but_not_broader_authority() {
        use crate::auth::{CredentialKind, McpSubject, ServiceCapabilities};
        let caller = |client: &str| {
            AuthContext::verified_mcp(
                crate::hub::HUB_SCOPE,
                Grant {
                    id: "source-grant".into(),
                    name: "private-grant-label".into(),
                    scope: ProjectScope::AllProjects,
                    permissions: GrantPermissions {
                        write: true,
                        service: ServiceCapabilities {
                            machine_mcp: true,
                            ..Default::default()
                        },
                    },
                    status: GrantStatus::Active,
                },
                CredentialKind::OAuth,
                McpSubject::OAuth {
                    client_id: client.into(),
                },
            )
            .unwrap()
        };
        let request = |client: &str| {
            json!({"name":"read_file","arguments":{"workspace":PROJECT},
            "_meta":forwarded_meta(&caller(client),"n_target",PROJECT,Permission::ReadFile).unwrap()})
        };
        let writer = caller("a");
        let mut grant = writer.grant().unwrap().clone();
        grant.permissions.write = false;
        let reader = AuthContext::verified_mcp(
            crate::hub::HUB_SCOPE,
            grant,
            CredentialKind::Token,
            McpSubject::Token,
        )
        .unwrap();
        for operation in [Permission::PatchCheck, Permission::ApplyPatch] {
            assert!(forwarded_meta(&reader, "n_target", PROJECT, operation).is_err());
        }
        let params = request("a");
        let verify =
            |p: &Value, hub: &str| auth_from_meta(p, hub, &[PROJECT.into(), OTHER.into()], &[]);
        let a = verify(&params, HUB).unwrap();
        assert_eq!(a.identity(), caller("a").identity());
        assert_ne!(a.id(), verify(&params, OTHER).unwrap().id());
        assert_ne!(a.id(), verify(&request("b"), HUB).unwrap().id());
        assert!(a.allows_project(PROJECT) && !a.allows_project(OTHER));
        assert!(!a.may_write_project() && !a.may_use_machine_mcp() && !a.may_delegate());
        assert!(!params.to_string().contains("private-grant-label"));
        for (pointer, value) in [
            ("/arguments/workspace", json!(OTHER)),
            ("/name", json!("apply_patch")),
            ("/_meta/gld.node/version", json!(1)),
            ("/_meta/gld.node/permission", json!("write")),
            ("/_meta/gld.node/credential_kind", json!("token")),
        ] {
            let mut changed = params.clone();
            *changed.pointer_mut(pointer).unwrap() = value;
            assert!(verify(&changed, HUB).is_err(), "{pointer}");
        }
        for (tool, op) in [
            ("patch_check", Permission::PatchCheck),
            ("apply_patch", Permission::ApplyPatch),
        ] {
            let mut patch = json!({"name":tool,"arguments":{"workspace":PROJECT},"_meta":forwarded_meta(&caller("a"),"n_target",PROJECT,op).unwrap()});
            assert!(verify(&patch, HUB).is_err(), "未本地放行写入");
            let projected =
                auth_from_meta(&patch, HUB, &[PROJECT.into()], &[PROJECT.into()]).unwrap();
            assert_eq!(projected.id(), a.id());
            assert!(
                projected.may_write_project()
                    && !projected.may_delegate()
                    && !projected.may_use_machine_mcp()
            );
            assert!(crate::generation::wire::auth_to_wire(&projected).is_err());
            patch["name"] = json!(if tool == "patch_check" {
                "apply_patch"
            } else {
                "patch_check"
            });
            assert!(auth_from_meta(&patch, HUB, &[PROJECT.into()], &[PROJECT.into()]).is_err());
        }
        for name in ["exec_command", "read_output", "kill_session"] {
            let req = json!({"name":name, "arguments":{"workspace":PROJECT}, "_meta":
                forwarded_meta(&writer, "n_target", PROJECT, Permission::for_tool(name).unwrap()).unwrap()});
            let shares = [PROJECT.into()];
            assert!(auth_from_project_meta(&req, HUB, &shares, &shares, &[OTHER.into()]).is_err());
            assert!(auth_from_project_meta(&req, HUB, &shares, &[], &shares).is_err());
            assert_eq!(
                auth_from_project_meta(&req, HUB, &shares, &shares, &shares)
                    .unwrap()
                    .id(),
                a.id()
            );
        }
        let mut forged = params.clone();
        forged["_meta"][META_KEY]["hub_id"] = json!(OTHER);
        assert!(verify(&forged, HUB).is_err());
        assert!(auth_from_meta(&params, HUB, &[OTHER.into()], &[]).is_err());
    }
}
