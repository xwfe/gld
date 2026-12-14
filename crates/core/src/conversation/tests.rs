use std::{fs, path::Path};

use gld_policy::{ActionsSubject, AuthContext, CredentialKind, Grant, GrantStatus, McpSubject};
use serde_json::{json, Value};
use tempfile::tempdir;

use super::*;

const GRANT: &str = "00000000000000000000000000000001";
const OTHER: &str = "00000000000000000000000000000002";
const DAY_MS: u64 = 24 * 60 * 60 * 1000;

struct View(&'static [&'static str]);

impl ScopeView for View {
    fn grant_active(&self) -> bool {
        true
    }

    fn visible(&self, workspace_id: &str) -> bool {
        self.0.contains(&workspace_id)
    }

    fn directory(&self) -> Vec<DirectoryEntry> {
        vec![]
    }
}

const EMPTY: View = View(&[]);

fn auth(grant: &str) -> AuthContext {
    AuthContext::verified_mcp(
        crate::hub::HUB_SCOPE,
        Grant {
            id: grant.into(),
            name: "test grant".into(),
            scope: gld_policy::ProjectScope::AllProjects,
            permissions: Default::default(),
            status: GrantStatus::Active,
        },
        CredentialKind::Token,
        McpSubject::Token,
    )
    .unwrap()
}

fn key(account_id: &str, conversation_id: &str) -> ConversationKey {
    ConversationKey {
        channel: "test".into(),
        account_id: account_id.into(),
        conversation_id: conversation_id.into(),
    }
}

fn turn(id: &str, text: &str, projects: &[&str]) -> NewEntry {
    serde_json::from_value(json!({
        "kind": "turn", "id": id, "role": "user", "text": text,
        "projects": projects, "refs": [],
    }))
    .unwrap()
}

fn file(home: &Path, grant: &str, key: &ConversationKey) -> std::path::PathBuf {
    home.join("conversations")
        .join(grant)
        .join(format!("{}.json", key.hash().unwrap()))
}

fn saved(home: &Path, grant: &str, key: &ConversationKey) -> Value {
    serde_json::from_slice(&fs::read(file(home, grant, key)).unwrap()).unwrap()
}

#[test]
fn conversations_do_not_cross_read() {
    let home = tempdir().unwrap();
    let original = key("account", "chat");
    let cases = [
        (GRANT, original.clone(), "original"),
        (GRANT, key("account", "other-chat"), "other chat"),
        (GRANT, key("other-account", "chat"), "other account"),
        (OTHER, original, "other grant"),
    ];
    for (grant, key, text) in &cases {
        append(
            home.path(),
            &auth(grant),
            &EMPTY,
            key,
            turn("1", text, &[]),
            1,
        )
        .unwrap();
    }
    for (grant, key, text) in &cases {
        let records = store::read(home.path(), &auth(grant), &EMPTY, key, 1).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].text(), *text);
    }
}

#[test]
fn confirmed_entries_survive_restart() {
    let home = tempdir().unwrap();
    let key = key("account", "chat");
    let entry = turn("1", "first", &[]);
    let write = |entry, now| append(home.path(), &auth(GRANT), &EMPTY, &key, entry, now);
    assert!(!write(entry.clone(), 1).unwrap().duplicate);
    let path = file(home.path(), GRANT, &key);
    fs::write(path.with_extension("json.tmp"), "incomplete").unwrap();
    let records = store::read(home.path(), &auth(GRANT), &EMPTY, &key, 1).unwrap();
    assert_eq!(records[0].text(), "first");
    assert!(write(entry, 2).unwrap().duplicate);
    assert_eq!(
        saved(home.path(), GRANT, &key)["entries"][0]["recorded_at_ms"],
        1
    );
    assert_eq!(
        write(turn("1", "different", &[]), 3).unwrap_err().code(),
        "CONVERSATION_ENTRY_CONFLICT"
    );
    assert_eq!(
        store::read(home.path(), &auth(GRANT), &EMPTY, &key, 3)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn summarized_turn_replay_is_duplicate() {
    let home = tempdir().unwrap();
    let key = key("account", "chat");
    let write = |entry, now| append(home.path(), &auth(GRANT), &EMPTY, &key, entry, now);
    let first = turn("first", "turn text", &[]);
    assert!(!write(first.clone(), 1).unwrap().duplicate);
    let summary = NewEntry::Summary {
        id: "summary".into(),
        covers: vec!["first".into()],
        text: "summary text".into(),
        projects: vec![],
        refs: vec![],
    };
    assert!(!write(summary, 2).unwrap().duplicate);
    let path = file(home.path(), GRANT, &key);
    let before = fs::read(&path).unwrap();

    assert!(write(first, 3).unwrap().duplicate);

    assert_eq!(fs::read(path).unwrap(), before);
    assert_eq!(
        saved(home.path(), GRANT, &key)["entries"],
        json!([{
            "kind": "summary", "id": "summary", "covers": ["first"], "recorded_at_ms": 2,
            "text": "summary text", "projects": [], "refs": [],
        }])
    );
}

#[test]
fn stored_text_is_redacted_and_transport_fields_rejected() {
    let home = tempdir().unwrap();
    let key = key("account", "chat");
    let text = format!(
        "GITHUB_TOKEN=fake-test-token Bearer fake-test-bearer {}",
        "雪".repeat(4001)
    );
    append(
        home.path(),
        &auth(GRANT),
        &EMPTY,
        &key,
        turn("1", &text, &[]),
        1,
    )
    .unwrap();
    let value = saved(home.path(), GRANT, &key);
    let stored = value["entries"][0]["text"].as_str().unwrap();
    let prefix = "GITHUB_TOKEN=[REDACTED] Bearer [REDACTED] ";
    assert_eq!(
        stored,
        format!(
            "{prefix}{}",
            "雪".repeat(4000 - text.chars().take_while(|c| *c != '雪').count())
        )
    );
    for field in [
        "reply_ref",
        "context_token",
        "grant_id",
        "status",
        "recorded_at_ms",
    ] {
        let mut value = json!({
            "kind": "turn", "id": "1", "role": "user", "text": "hi",
            "projects": [], "refs": [],
        });
        value[field] = json!("unexpected");
        assert!(
            serde_json::from_value::<NewEntry>(value).is_err(),
            "{field}"
        );
    }
}

#[test]
fn retention_ttl_and_cap() {
    let home = tempdir().unwrap();
    let key = key("account", "chat");
    let push = |id: &str, now| {
        append(
            home.path(),
            &auth(GRANT),
            &EMPTY,
            &key,
            turn(id, id, &[]),
            now,
        )
        .unwrap();
    };
    push("too old", 0);
    push("exactly 30 days", 1);
    push("current", 30 * DAY_MS + 1);
    let read = |now| store::read(home.path(), &auth(GRANT), &EMPTY, &key, now).unwrap();
    assert_eq!(
        saved(home.path(), GRANT, &key)["entries"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        read(30 * DAY_MS + 1)
            .iter()
            .map(Entry::id)
            .collect::<Vec<_>>(),
        ["exactly 30 days", "current"]
    );
    for i in 0..200 {
        push(&i.to_string(), 30 * DAY_MS + 2 + i);
    }
    let entries = read(30 * DAY_MS + 201);
    assert_eq!(entries.len(), 200);
    assert_eq!(entries[0].id(), "0");
    assert_eq!(entries[199].id(), "199");
}

#[test]
fn read_and_context_hide_expired_entries_without_writing() {
    let home = tempdir().unwrap();
    let key = key("account", "chat");
    let auth = auth(GRANT);
    let t0 = 7;
    append(
        home.path(),
        &auth,
        &EMPTY,
        &key,
        turn("1", "hello", &[]),
        t0,
    )
    .unwrap();
    let path = file(home.path(), GRANT, &key);
    let before = fs::read(&path).unwrap();

    let read_both = |now_ms| {
        let stored = store::read(home.path(), &auth, &EMPTY, &key, now_ms).unwrap();
        let assembled = context(
            home.path(),
            &auth,
            &EMPTY,
            &key,
            None,
            DEFAULT_BUDGET_CHARS,
            now_ms,
        )
        .unwrap();
        (stored, assembled.entries)
    };
    let at_boundary = t0 + 30 * DAY_MS;
    let (stored, assembled) = read_both(at_boundary);
    assert_eq!(stored.iter().map(Entry::id).collect::<Vec<_>>(), ["1"]);
    assert_eq!(assembled, stored);
    assert_eq!(read_both(at_boundary + 1), (vec![], vec![]));
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn key_cannot_escape_directory() {
    let home = tempdir().unwrap();
    let key = key("account", "../../x");
    let path = file(home.path(), GRANT, &key);
    let grant_path = home.path().join("conversations").join(GRANT);
    append(
        home.path(),
        &auth(GRANT),
        &EMPTY,
        &key,
        turn("1", "hello", &[]),
        1,
    )
    .unwrap();
    assert!(path.is_file());
    assert_eq!(path.parent(), Some(grant_path.as_path()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for dir in [grant_path.parent().unwrap(), &grant_path] {
            assert_eq!(
                fs::metadata(dir).unwrap().permissions().mode() & 0o777,
                0o700
            );
        }
        for file in [&path, &path.with_extension("lock")] {
            assert_eq!(
                fs::metadata(file).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }
    let invalid = append(
        home.path(),
        &auth("../../x"),
        &EMPTY,
        &key,
        turn("1", "", &[]),
        1,
    );
    assert_eq!(invalid.unwrap_err().code(), "CONVERSATION_INVALID_KEY");
    for (field, replacement) in [
        (
            "key",
            json!({"channel":"test","account_id":"other","conversation_id":"../../x"}),
        ),
        ("grant_id", json!(OTHER)),
    ] {
        let mut tampered = saved(home.path(), GRANT, &key);
        tampered[field] = replacement;
        fs::write(&path, serde_json::to_vec(&tampered).unwrap()).unwrap();
        let error = store::read(home.path(), &auth(GRANT), &EMPTY, &key, 1).unwrap_err();
        assert_eq!(error.code(), "CONVERSATION_KEY_MISMATCH");
    }
}

#[test]
fn unsupported_callers_are_rejected() {
    let home = tempdir().unwrap();
    let key = key("account", "chat");
    let actions = AuthContext::actions("actions", "P1", ActionsSubject::Anonymous, false).unwrap();
    for auth in [AuthContext::local_operator(), actions] {
        let err = append(home.path(), &auth, &EMPTY, &key, turn("1", "", &[]), 1).unwrap_err();
        assert_eq!(err.code(), "CONVERSATION_CALLER_UNSUPPORTED");
        assert_eq!(
            store::read(home.path(), &auth, &EMPTY, &key, 1)
                .unwrap_err()
                .code(),
            "CONVERSATION_CALLER_UNSUPPORTED"
        );
    }
}
