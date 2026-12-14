use crate::auth::{AccessRecord, CredentialRecord};
use crate::conversation::{
    append, context, Context, ConversationKey, DirectoryKind, Entry, NewEntry, DEFAULT_BUDGET_CHARS,
};

use super::*;

const GRANT: &str = "00000000000000000000000000000001";

fn key() -> ConversationKey {
    ConversationKey {
        channel: "test".into(),
        account_id: "account".into(),
        conversation_id: "chat".into(),
    }
}

fn store(home: &std::path::Path) -> AccessStore {
    let store = AccessStore::open_in(home).unwrap();
    store
        .insert(AccessRecord {
            grant: bearer_grant(GRANT, &[]).grant().unwrap().clone(),
            credential: CredentialRecord::prepare(
                "test-credential".into(),
                CredentialKind::Token,
                "test-only-material",
                1,
                1,
                None,
                vec![],
            )
            .unwrap(),
        })
        .unwrap();
    store
}

fn set_scope(store: &AccessStore, scope: ProjectScope) {
    let mut record = store
        .snapshot()
        .unwrap()
        .by_grant_id(GRANT)
        .unwrap()
        .clone();
    record.grant.scope = scope;
    store.update(record).unwrap();
}

fn turn(id: &str, text: &str, projects: &[&str]) -> NewEntry {
    serde_json::from_value(json!({
        "kind": "turn", "id": id, "role": "user", "text": text,
        "projects": projects, "refs": [],
    }))
    .unwrap()
}

fn ids(context: &Context) -> Vec<&str> {
    context.entries.iter().map(Entry::id).collect()
}

#[test]
fn scope_shrink_hides_and_restore_shows() {
    let home = tempfile::tempdir().unwrap();
    let store = store(home.path());
    let f = fixture();
    let hub = f.hub.with_conversation_access(store.reader());
    let p1 = f.api.id.as_str();
    let p2 = f.web.id.as_str();
    let auth = bearer_grant(GRANT, &[]);
    let key = key();
    let push = |entry, now| {
        append(
            home.path(),
            &auth,
            &hub.conversation_scope(&auth),
            &key,
            entry,
            now,
        )
    };
    let refs = json!([{"workspace_id": p2, "kind": "task", "id": "task-1"}]);
    let cross = || {
        let mut entry = serde_json::to_value(turn("both", "both", &[p1, p2])).unwrap();
        entry["refs"] = refs.clone();
        serde_json::from_value(entry).unwrap()
    };
    for (i, entry) in [
        turn("first", "first", &[p1]),
        turn("second", "second", &[p2]),
        cross(),
        turn("chitchat", "chitchat", &[]),
    ]
    .into_iter()
    .enumerate()
    {
        push(entry, i as u64).unwrap();
    }
    let summary = |covers: &[&str], projects: &[&str], refs: Value| -> NewEntry {
        serde_json::from_value(json!({
            "kind": "summary", "id": "summary", "covers": covers, "text": "both condensed",
            "projects": projects, "refs": refs,
        }))
        .unwrap()
    };
    for invalid in [
        summary(&["missing"], &[p1, p2], refs.clone()),
        summary(&["both"], &[p2], refs.clone()),
        summary(&["both"], &[p1, p2], json!([])),
        summary(&["both"], &[p1], refs.clone()),
    ] {
        assert_eq!(
            push(invalid, 4).unwrap_err().code(),
            "CONVERSATION_INVALID_ENTRY"
        );
    }
    let summary = summary(&["both"], &[p1, p2], refs);
    push(summary.clone(), 4).unwrap();
    assert!(push(summary, 5).unwrap().duplicate);
    // Keep an independently filterable cross-project turn alongside the summary.
    push(turn("also both", "also both", &[p1, p2]), 6).unwrap();
    let read = || {
        context(
            home.path(),
            &auth,
            &hub.conversation_scope(&auth),
            &key,
            None,
            DEFAULT_BUDGET_CHARS,
            6,
        )
        .unwrap()
    };
    let all = read();
    assert_eq!(
        ids(&all),
        ["first", "second", "chitchat", "summary", "also both"]
    );
    set_scope(&store, ProjectScope::Selected(vec![p1.into()]));
    let narrowed = read();
    assert_eq!(ids(&narrowed), ["first", "chitchat"]);
    assert_eq!(narrowed.withheld, 3);
    assert_eq!(narrowed.out_of_focus, 0);
    assert_eq!(narrowed.directory.len(), 1);
    assert_eq!(narrowed.directory[0].id, p1);
    assert_eq!(narrowed.directory[0].kind, DirectoryKind::Local);
    let output = serde_json::to_value(&narrowed).unwrap();
    assert_eq!(
        output["directory"][0],
        json!({"id":p1, "name":"api", "kind":"local"})
    );
    assert!(output.get("grant_id").is_none());
    assert_eq!(
        push(turn("denied", "", &[p2]), 7).unwrap_err().code(),
        "CONVERSATION_PROJECT_NOT_VISIBLE"
    );
    set_scope(&store, ProjectScope::AllProjects);
    assert_eq!(read(), all);
}

#[derive(Default)]
struct TestBridge(Mutex<Vec<NativeMember>>);

impl NodeBridge for TestBridge {
    fn members(&self) -> Result<Vec<NativeMember>, String> {
        Ok(self.0.lock().unwrap().clone())
    }

    fn call(&self, _: &AuthContext, _: &NativeMember, _: &str, _: Value) -> Value {
        unreachable!("conversation only reads the directory")
    }
}

#[test]
fn missing_project_is_hidden_not_deleted() {
    let home = tempfile::tempdir().unwrap();
    let store = store(home.path());
    let f = fixture();
    let bridge = Arc::new(TestBridge::default());
    let hub = f
        .hub
        .with_node_bridge(bridge.clone())
        .with_conversation_access(store.reader());
    let native_id = crate::nodes::workspace_handle("machine", "native");
    let native = NativeMember {
        id: native_id.clone(),
        name: "machine/native".into(),
        machine_id: "machine".into(),
        remote_workspace_id: "native".into(),
        online: true,
        revoked: false,
        tool_profile: "read-only".into(),
    };
    *bridge.0.lock().unwrap() = vec![native.clone()];
    let auth = bearer_grant(GRANT, &[]);
    let key = key();
    let push = |id, projects: &[&str], now| {
        append(
            home.path(),
            &auth,
            &hub.conversation_scope(&auth),
            &key,
            turn(id, id, projects),
            now,
        )
        .unwrap();
    };
    let read = || {
        context(
            home.path(),
            &auth,
            &hub.conversation_scope(&auth),
            &key,
            None,
            DEFAULT_BUDGET_CHARS,
            3,
        )
        .unwrap()
    };
    push("native", &[&native_id], 1);
    push("local", &[&f.web.id], 2);
    assert_eq!(ids(&read()), ["native", "local"]);
    assert!(read()
        .directory
        .iter()
        .any(|entry| entry.id == native_id && entry.kind == DirectoryKind::Node));
    bridge.0.lock().unwrap().clear();
    update_fixed(&hub, |profiles, settings| {
        profiles.retain(|p| p.id != f.web.id);
        settings.hub.members.retain(|id| id != &f.web.id);
    });
    let missing = read();
    assert!(missing.entries.is_empty());
    assert_eq!(missing.withheld, 2);
    push("new", &[], 3);
    let after_write = read();
    assert_eq!(ids(&after_write), ["new"]);
    assert_eq!(
        after_write.withheld, 2,
        "the write must not delete hidden entries"
    );
    let (_dir, replacement) = workspace(&f.web.name, &[]);
    assert_ne!(replacement.id, f.web.id);
    update_fixed(&hub, |profiles, settings| {
        settings.hub.members.push(replacement.id.clone());
        profiles.push(replacement.clone());
    });
    *bridge.0.lock().unwrap() = vec![native];
    let restored = read();
    assert_eq!(ids(&restored), ["native", "new"]);
    assert_eq!(restored.withheld, 1);
    assert!(restored
        .directory
        .iter()
        .any(|entry| entry.id == replacement.id));
}

#[test]
fn focus_excludes_unrelated_projects() {
    let home = tempfile::tempdir().unwrap();
    let store = store(home.path());
    let f = fixture();
    let hub = f.hub.with_conversation_access(store.reader());
    let auth = bearer_grant(GRANT, &[]);
    let key = key();
    let view = hub.conversation_scope(&auth);
    let p1 = f.api.id.as_str();
    let p2 = f.web.id.as_str();
    for (id, projects) in [
        ("first", &[p1][..]),
        ("second", &[p2][..]),
        ("both", &[p1, p2][..]),
        ("chitchat", &[][..]),
    ] {
        append(home.path(), &auth, &view, &key, turn(id, id, projects), 1).unwrap();
    }
    let focus = [p1.into()];
    let result = context(
        home.path(),
        &auth,
        &view,
        &key,
        Some(&focus),
        DEFAULT_BUDGET_CHARS,
        1,
    )
    .unwrap();
    assert_eq!(ids(&result), ["first", "chitchat"]);
    assert_eq!(result.withheld, 0);
    assert_eq!(result.out_of_focus, 2);
    assert_eq!(result.directory.len(), 2);
}

#[test]
fn budget_keeps_newest() {
    let home = tempfile::tempdir().unwrap();
    let store = store(home.path());
    let hub = fixture().hub.with_conversation_access(store.reader());
    let auth = bearer_grant(GRANT, &[]);
    let key = key();
    let view = hub.conversation_scope(&auth);
    for (recorded, received) in [(1, 30), (2, 10), (3, 20)] {
        let mut entry = serde_json::to_value(turn(&received.to_string(), "雪☀", &[])).unwrap();
        entry["received_at_ms"] = json!(received);
        append(
            home.path(),
            &auth,
            &view,
            &key,
            serde_json::from_value(entry).unwrap(),
            recorded,
        )
        .unwrap();
    }
    let result = context(home.path(), &auth, &view, &key, None, 4, 3).unwrap();
    assert_eq!(ids(&result), ["20", "30"]);
}
