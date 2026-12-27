use super::*;
use crate::auth::{AccessRecord, AccessStore, CredentialRecord};

fn add_token(store: &AccessStore, id: &str, scope: ProjectScope, write: bool) {
    store
        .insert(AccessRecord {
            grant: Grant {
                id: id.into(),
                name: id.into(),
                scope,
                permissions: GrantPermissions {
                    write,
                    service: ServiceCapabilities::default(),
                },
                status: GrantStatus::Active,
            },
            credential: CredentialRecord::prepare(
                format!("credential-{id}"),
                CredentialKind::Token,
                "scope-test-secret",
                1,
                100,
                Some(3600),
                Vec::new(),
            )
            .unwrap(),
        })
        .unwrap();
}

fn request_auth(store: &AccessStore, id: &str) -> AuthContext {
    store
        .reader()
        .authenticate_token(
            HUB_SCOPE,
            &format!("credential-{id}"),
            "scope-test-secret",
            200,
        )
        .unwrap()
}

#[test]
fn completion_state_keeps_read_only_grant_and_workspace_boundaries() {
    use crate::planning::{PlanningService, PLANNING_RELATIVE_PATH};

    let mut f = fixture();
    f.hub.tool_profile = "core".into();
    update_fixed(&f.hub, |profiles, _| {
        for profile in profiles {
            profile.runtime.tool_profile = "core".into();
        }
    });
    let api = PlanningService::new(std::path::Path::new(&f.api.path));
    let own = api
        .create_goal(
            "Owned",
            "Read-only report",
            vec!["Check".into()],
            Vec::new(),
        )
        .unwrap();
    let foreign = PlanningService::new(std::path::Path::new(&f.web.path))
        .create_goal("foreign-goal-marker", "Private", Vec::new(), Vec::new())
        .unwrap();
    let own_path = std::path::Path::new(&f.api.path).join(PLANNING_RELATIVE_PATH);
    let foreign_path = std::path::Path::new(&f.web.path).join(PLANNING_RELATIVE_PATH);
    let before = std::fs::read(&own_path).unwrap();
    let foreign_before = std::fs::read(&foreign_path).unwrap();
    let home = tempfile::tempdir().unwrap();
    let store = AccessStore::open_in(home.path()).unwrap();
    add_token(
        &store,
        "reader",
        ProjectScope::Selected(vec![f.api.id.clone()]),
        false,
    );
    let reader = request_auth(&store, "reader");
    let names = tool_names(&f.hub, &reader);
    assert!(names.iter().any(|name| name == "planning_state"));
    assert!(!names.iter().any(|name| name == "planning_manage"));

    let own_report = call_as(
        &f.hub,
        &reader,
        "planning_state",
        json!({"workspace":f.api.id,"goal_id":own.id}),
    );
    assert_eq!(own_report["ok"], true, "{own_report}");
    assert_eq!(own_report["completion"]["target"]["id"], own.id);
    assert_eq!(own_report["completion"]["state_changed"], false);
    let denied = call_as(
        &f.hub,
        &reader,
        "planning_state",
        json!({"workspace":f.web.id,"goal_id":foreign.id}),
    );
    assert_eq!(denied["error"]["code"], "WORKSPACE_NOT_IN_HUB", "{denied}");
    assert!(!denied.to_string().contains("foreign-goal-marker"));
    let unknown = call_as(
        &f.hub,
        &reader,
        "planning_state",
        json!({"workspace":f.api.id,"goal_id":foreign.id}),
    );
    assert_eq!(
        unknown["error"]["code"], "PLANNING_TARGET_NOT_FOUND",
        "{unknown}"
    );
    let (manager, _) = f.hub.handle_request(&reader, &json!({
        "jsonrpc":"2.0", "id":1, "method":"tools/call",
        "params":{"name":"planning_manage","arguments":{"workspace":f.api.id,"action":"completion","goal_id":own.id}}
    }));
    assert_eq!(
        manager["error"]["data"]["reason"], "unknown_tool",
        "{manager}"
    );
    assert_eq!(std::fs::read(own_path).unwrap(), before);
    assert_eq!(std::fs::read(foreign_path).unwrap(), foreign_before);
}

#[cfg(feature = "ccnm-bridge")]
#[test]
fn ccnm_rotation_keeps_the_lease_but_a_handle_does_not_keep_write_authority() {
    use crate::auth::GrantCreation;
    let f = coding_fixture(RemoteSpy::new());
    let home = tempfile::tempdir().unwrap();
    let store = AccessStore::open_in(home.path()).unwrap();
    let issued = store
        .create_grant(
            GrantCreation {
                name: "rotate".into(),
                scope: ProjectScope::Selected(vec![f.remote.id.clone()]),
                permissions: GrantPermissions {
                    write: true,
                    ..Default::default()
                },
                kind: CredentialKind::Token,
                ttl: None,
                allowed_origins: vec![],
            },
            100,
        )
        .unwrap();
    let reader = store.reader();
    let authenticate = |secret: &str| {
        reader.authenticate_token(HUB_SCOPE, &issued.record.credential.id, secret, 210)
    };
    let old = issued.secret.into_string();
    let open = |auth: &AuthContext| {
        call_as(
            &f.hub,
            auth,
            remote_tools::CODING_BEGIN,
            json!({"workspace":"prod"}),
        )
    };
    let handle = open(&authenticate(&old).unwrap())["coding_handle"]
        .as_str()
        .unwrap()
        .to_owned();
    let rotated = store.rotate_grant("rotate", None, 200).unwrap();
    let secret = rotated.secret.into_string();
    assert!(authenticate(&old).is_err());
    assert_eq!(
        open(&authenticate(&secret).unwrap())["coding_handle"],
        handle
    );
    assert_eq!(f.spy.opens(), 1);

    let mut record = rotated.record;
    record.grant.permissions.write = false;
    store.update(record).unwrap();
    let restricted = authenticate(&secret).unwrap();
    for tool in [
        remote_tools::CODING_BEGIN,
        remote_tools::CODING_END,
        "remote_read_output",
    ] {
        let result = call_as(
            &f.hub,
            &restricted,
            tool,
            json!({"workspace":"prod","coding_handle":handle,"output_ref":"old"}),
        );
        assert_eq!(
            result["error"]["code"], "GRANT_CANNOT_WRITE_REMOTE",
            "{result}"
        );
    }
    assert!(f.spy.calls().is_empty());
}

#[cfg(feature = "ccnm-bridge")]
#[test]
fn ccnm_coding_never_lifts_hub_or_identity_limits() {
    let mut f = coding_fixture(RemoteSpy::new());
    let project = bearer_grant("project", &[&f.remote.id]);
    let url = AuthContext::verified_mcp(
        HUB_SCOPE,
        project.grant().unwrap().clone(),
        CredentialKind::Url,
        McpSubject::Url,
    )
    .unwrap();
    let actions = AuthContext::actions(
        "actions",
        &f.remote.id,
        gld_policy::ActionsSubject::ApiKey,
        true,
    )
    .unwrap();
    let begin = |hub: &Hub, auth: &AuthContext| {
        call_as(
            hub,
            auth,
            remote_tools::CODING_BEGIN,
            json!({"workspace":"prod"}),
        )
    };
    let names = tool_names(&f.hub, &url);
    assert!(names.iter().any(|n| n == remote_tools::CODING_BEGIN));
    assert!(!url.may_delegate() && !url.may_use_machine_mcp());
    let handle = begin(&f.hub, &url)["coding_handle"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        begin(&f.hub, &actions)["error"]["code"],
        "GRANT_CANNOT_WRITE_REMOTE"
    );
    f.hub.tool_profile = "read-only".into();
    for auth in [&project, &url, &AuthContext::local_operator()] {
        assert!(!tool_names(&f.hub, auth)
            .iter()
            .any(|n| n == remote_tools::CODING_BEGIN));
        assert_eq!(begin(&f.hub, auth)["error"]["code"], "HUB_IS_READ_ONLY");
        let denied = call_as(
            &f.hub,
            auth,
            "remote_apply_patch",
            json!({"workspace":"prod","coding_handle":handle,"files":[]}),
        );
        assert_eq!(denied["error"]["code"], "HUB_IS_READ_ONLY");
    }
    assert!(f.spy.calls().is_empty());
}

fn count(hub: &Hub, auth: &AuthContext) -> u64 {
    call_as(hub, auth, LIST_WORKSPACES, json!({}))["count"]
        .as_u64()
        .unwrap()
}

fn hidden(hub: &Hub, auth: &AuthContext, profile: &WorkspaceProfile) {
    for selector in [&profile.id, &profile.name] {
        for tool in ["read_file", WORKSPACE_CONTEXT] {
            let args = if tool == "read_file" {
                json!({"workspace":selector, "path":"only-api.txt"})
            } else {
                json!({"workspace":selector})
            };
            let reply = call_as(hub, auth, tool, args);
            assert_eq!(reply["error"]["code"], "WORKSPACE_NOT_IN_HUB", "{reply}");
            let available = reply["error"]["details"]["available"].to_string();
            assert!(!available.contains(&profile.id), "{reply}");
        }
    }
    let initialized = rpc(hub, auth, "initialize", json!({}));
    assert!(!initialized["result"]["instructions"]
        .to_string()
        .contains(&profile.id));
}

#[test]
fn all_tracks_current_members_while_selected_keeps_original_ids() {
    let f = fixture();
    let home = tempfile::tempdir().unwrap();
    let store = AccessStore::open_in(home.path()).unwrap();
    add_token(&store, "all", ProjectScope::AllProjects, false);
    add_token(
        &store,
        "selected",
        ProjectScope::Selected(vec![f.api.id.clone()]),
        false,
    );
    update_fixed(&f.hub, |_, settings| settings.hub.members.clear());
    let original_all = request_auth(&store, "all");
    let original_selected = request_auth(&store, "selected");
    for id in ["all", "selected"] {
        let auth = request_auth(&store, id);
        assert_eq!(count(&f.hub, &auth), 0);
        hidden(&f.hub, &auth, &f.api);
    }

    update_fixed(&f.hub, |_, settings| {
        settings.hub.members.push(f.api.id.clone());
    });
    for id in ["all", "selected"] {
        let auth = request_auth(&store, id);
        assert_eq!(count(&f.hub, &auth), 1);
        let read = call_as(
            &f.hub,
            &auth,
            "read_file",
            json!({"workspace":f.api.id, "path":"only-api.txt"}),
        );
        assert_eq!(read["ok"], true, "{read}");
    }

    update_fixed(&f.hub, |_, settings| {
        settings.hub.members.push(f.web.id.clone());
    });
    assert_eq!(count(&f.hub, &request_auth(&store, "all")), 2);
    assert_eq!(count(&f.hub, &request_auth(&store, "selected")), 1);
    hidden(&f.hub, &request_auth(&store, "selected"), &f.web);
    // 已登记但不是 Hub 成员，也不因 AllProjects 自动进入范围。
    hidden(&f.hub, &request_auth(&store, "all"), &f.outsider);

    update_fixed(&f.hub, |_, settings| {
        settings.hub.members.retain(|id| id != &f.api.id);
    });
    assert_eq!(count(&f.hub, &request_auth(&store, "all")), 1);
    assert_eq!(count(&f.hub, &request_auth(&store, "selected")), 0);
    hidden(&f.hub, &request_auth(&store, "all"), &f.api);
    hidden(&f.hub, &request_auth(&store, "selected"), &f.api);

    // 同一稳定 ID 重新加入仍属于 Selected；改名不改变这个授权。
    update_fixed(&f.hub, |profiles, settings| {
        profiles
            .iter_mut()
            .find(|profile| profile.id == f.api.id)
            .unwrap()
            .name = "renamed-api".into();
        settings.hub.members.push(f.api.id.clone());
    });
    let rejoined = request_auth(&store, "selected");
    assert_eq!(rejoined.id(), original_selected.id());
    assert_eq!(count(&f.hub, &rejoined), 1);
    let read = call_as(
        &f.hub,
        &rejoined,
        "read_file",
        json!({"workspace":"renamed-api", "path":"only-api.txt"}),
    );
    assert_eq!(read["ok"], true, "{read}");
    update_fixed(&f.hub, |_, settings| {
        settings.hub.members.retain(|id| id != &f.api.id);
    });

    let (_replacement_dir, replacement) = workspace("api", &[("only-api.txt", "replacement")]);
    assert_ne!(replacement.id, f.api.id);
    update_fixed(&f.hub, |profiles, settings| {
        profiles.retain(|profile| profile.id != f.api.id);
        profiles.push(replacement.clone());
        settings.hub.members.push(replacement.id.clone());
    });
    let all = request_auth(&store, "all");
    let selected = request_auth(&store, "selected");
    assert_eq!(all.id(), original_all.id());
    assert_eq!(selected.id(), original_selected.id());
    assert_eq!(count(&f.hub, &all), 2);
    assert_eq!(count(&f.hub, &selected), 0);
    hidden(&f.hub, &selected, &replacement);
    let read = call_as(
        &f.hub,
        &all,
        "read_file",
        json!({"workspace":"api", "path":"only-api.txt"}),
    );
    assert_eq!(read["ok"], true, "{read}");
    assert!(read.to_string().contains("replacement"), "{read}");
    let old_id = call_as(
        &f.hub,
        &all,
        "read_file",
        json!({"workspace":f.api.id, "path":"only-api.txt"}),
    );
    assert_eq!(old_id["error"]["code"], "WORKSPACE_NOT_IN_HUB", "{old_id}");
    assert_eq!(
        store
            .snapshot()
            .unwrap()
            .by_grant_id("selected")
            .unwrap()
            .grant
            .scope,
        ProjectScope::Selected(vec![f.api.id]),
    );
}

#[test]
fn permission_changes_apply_to_discovery_context_and_hard_calls_on_the_next_request() {
    let f = fixture();
    let home = tempfile::tempdir().unwrap();
    let store = AccessStore::open_in(home.path()).unwrap();
    add_token(&store, "client", ProjectScope::AllProjects, true);
    let writer = request_auth(&store, "client");
    let written = call_as(
        &f.hub,
        &writer,
        "apply_patch",
        json!({"workspace":"api","patch":"*** Begin Patch\n*** Add File: accepted.txt\n+accepted\n*** End Patch"}),
    );
    assert_eq!(written["ok"], true, "{written}");
    assert!(std::path::Path::new(&f.api.path)
        .join("accepted.txt")
        .exists());

    let mut changed = store
        .snapshot()
        .unwrap()
        .by_grant_id("client")
        .unwrap()
        .clone();
    changed.grant.scope = ProjectScope::Selected(vec![f.api.id.clone()]);
    changed.grant.permissions.write = false;
    store.update(changed).unwrap();
    let reader = request_auth(&store, "client");
    assert_eq!(writer.id(), reader.id());
    assert_eq!(count(&f.hub, &reader), 1);
    hidden(&f.hub, &reader, &f.web);
    assert!(!tool_names(&f.hub, &reader)
        .iter()
        .any(|name| name == "apply_patch"));
    let context = call_as(
        &f.hub,
        &reader,
        WORKSPACE_CONTEXT,
        json!({"workspace":"api"}),
    );
    assert!(
        !context["tools"].to_string().contains("apply_patch"),
        "{context}"
    );
    let denied = rpc(
        &f.hub,
        &reader,
        "tools/call",
        json!({"name":"apply_patch","arguments":{"workspace":"api",
            "patch":"*** Begin Patch\n*** Add File: denied.txt\n+denied\n*** End Patch"}}),
    );
    assert_eq!(
        denied["error"]["data"]["reason"], "unknown_tool",
        "{denied}"
    );
    assert!(!std::path::Path::new(&f.api.path)
        .join("denied.txt")
        .exists());
    let read = call_as(
        &f.hub,
        &reader,
        "read_file",
        json!({"workspace":"api","path":"accepted.txt"}),
    );
    assert_eq!(read["ok"], true, "{read}");
}

#[test]
fn a_new_unconfined_member_does_not_disable_other_all_projects_members() {
    let f = fixture();
    let home = tempfile::tempdir().unwrap();
    let store = AccessStore::open_in(home.path()).unwrap();
    add_token(&store, "all", ProjectScope::AllProjects, false);
    let before = request_auth(&store, "all");
    update_fixed(&f.hub, |profiles, settings| {
        profiles
            .iter_mut()
            .find(|profile| profile.id == f.outsider.id)
            .unwrap()
            .runtime
            .confine_reads = false;
        settings.hub.members.push(f.outsider.id.clone());
    });
    let after = request_auth(&store, "all");
    assert_eq!(before.id(), after.id());
    assert_eq!(count(&f.hub, &after), 3);
    let denied = call_as(
        &f.hub,
        &after,
        "list_dir",
        json!({"workspace":f.outsider.id, "path":"."}),
    );
    assert_eq!(
        denied["error"]["code"], "GRANT_NEEDS_CONFINED_READS",
        "{denied}"
    );
    let allowed = call_as(
        &f.hub,
        &after,
        "read_file",
        json!({"workspace":f.api.id, "path":"only-api.txt"}),
    );
    assert_eq!(allowed["ok"], true, "{allowed}");
}
