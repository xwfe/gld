//! 验证 App 的持久化变更与宿主提供的清理操作之间的顺序。

#[path = "common/isolated_home.rs"]
mod isolated_home;
use isolated_home::in_isolated_home;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use gld_core::app::{App, GrantCreate, GrantIssued, WorkspaceCreateOptions};
use gld_core::auth::{
    AccessRecord, AccessStore, AuthContext, CredentialKind, CredentialRecord, Grant,
    GrantPermissions, GrantStatus, ProjectScope,
};
use gld_core::conversation::{
    append, context, Context, ConversationKey, NewEntry, Role, DEFAULT_BUDGET_CHARS,
};
use gld_core::hub::{Hub, NodeBridge, HUB_SCOPE};
use gld_core::nodes::NativeMember;
use gld_core::planning::{PlanningMode, PlanningService};
use gld_core::settings::HubConfig;

#[test]
fn planning_cleanup_failure_leaves_the_mode_saved() {
    in_isolated_home("planning_cleanup_failure_leaves_the_mode_saved", || {
        let workspace = tempfile::tempdir().expect("workspace");
        let root = workspace.path().canonicalize().expect("workspace root");
        let app = App::load().expect("app");
        let profile = app
            .create_workspace(&root, WorkspaceCreateOptions::default())
            .expect("project");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime");

        let error = runtime
            .block_on(app.set_planning_mode_with_cleanup(
                &profile.id,
                PlanningMode::Plan,
                move |path| {
                    assert_eq!(path, root.as_path());
                    assert_eq!(
                        PlanningService::new(path).state().expect("saved mode").mode,
                        PlanningMode::Plan
                    );
                    Err("执行代暂时不可用".into())
                },
            ))
            .expect_err("cleanup failure must be reported");

        assert_eq!(
            error.to_string(),
            "已切到 plan 模式，但停止工作区里还在跑的命令时出错：执行代暂时不可用"
        );
        assert_eq!(
            app.planning_state(&profile.id).expect("saved mode").mode,
            PlanningMode::Plan
        );
    });
}

#[test]
fn grant_cleanup_runs_twice_after_the_revocation_is_saved() {
    in_isolated_home(
        "grant_cleanup_runs_twice_after_the_revocation_is_saved",
        || {
            let workspace = tempfile::tempdir().expect("workspace");
            let home = gld_core::home::data_home().expect("isolated home");
            let app = App::load().expect("app");
            let profile = app
                .create_workspace(workspace.path(), WorkspaceCreateOptions::default())
                .expect("project");
            let grant = Grant {
                id: "cleanup-test".into(),
                name: "test grant".into(),
                scope: ProjectScope::Selected(vec![profile.id]),
                permissions: GrantPermissions::default(),
                status: GrantStatus::Active,
            };
            let store = AccessStore::open_in(&home).expect("isolated access store");
            store
                .insert(AccessRecord {
                    grant: grant.clone(),
                    credential: CredentialRecord::prepare(
                        "cleanup-credential".into(),
                        CredentialKind::Token,
                        "test-only-material",
                        1,
                        1,
                        None,
                        vec![],
                    )
                    .expect("test material"),
                })
                .expect("fixture");
            drop(store);
            let reader = app.access_reader().expect("reader shared with writer");
            let id = grant.id.clone();
            let invocations = AtomicUsize::new(0);
            let (send, receive) = mpsc::channel();

            let removed = app
                .remove_grant_with_cleanup(&grant.id, move |grant_id, data_home| {
                    assert_eq!(grant_id, id);
                    assert_eq!(data_home, Some(home.as_path()));
                    let current = reader.snapshot().expect("current snapshot");
                    assert_eq!(
                        current
                            .by_grant_id(grant_id)
                            .expect("tombstone")
                            .grant
                            .status,
                        GrantStatus::Revoked,
                    );
                    let persisted: serde_json::Value = serde_json::from_slice(
                        &std::fs::read(home.join("access/v1/grants.json")).expect("saved state"),
                    )
                    .expect("current format");
                    assert_eq!(persisted["records"][0]["grant"]["status"], "revoked");
                    let invocation = invocations.fetch_add(1, Ordering::Relaxed) + 1;
                    send.send((invocation, Instant::now()))
                        .expect("record cleanup");
                    (invocation + 2, invocation + 3)
                })
                .expect("revocation");

            assert_eq!(removed.grant.id, grant.id);
            assert_eq!(
                (removed.stopped_commands, removed.stopped_agent_tasks),
                (3, 4)
            );
            let (first, first_at) = receive.try_recv().expect("cleanup before returning");
            let (second, second_at) = receive
                .recv_timeout(Duration::from_secs(55))
                .expect("the same cleanup runs again");
            assert_eq!((first, second), (1, 2));
            assert!(second_at.duration_since(first_at) >= Duration::from_secs(35));
        },
    );
}

struct EmptyBridge;

impl NodeBridge for EmptyBridge {
    fn members(&self) -> Result<Vec<NativeMember>, String> {
        Ok(vec![])
    }

    fn call(
        &self,
        _: &AuthContext,
        _: &NativeMember,
        _: &str,
        _: serde_json::Value,
    ) -> serde_json::Value {
        unreachable!("grant cleanup does not call node tools")
    }
}

struct Conversations {
    app: App,
    hub: Hub,
    home: std::path::PathBuf,
    key: ConversationKey,
}

impl Conversations {
    fn open() -> Self {
        let app = App::load().unwrap();
        let hub = Hub::new(&HubConfig::default(), Arc::new(EmptyBridge))
            .with_conversation_access(app.access_reader().unwrap());
        Self {
            app,
            hub,
            home: gld_core::home::data_home().unwrap(),
            key: ConversationKey {
                channel: "test".into(),
                account_id: "account".into(),
                conversation_id: "chat".into(),
            },
        }
    }

    fn authenticate(&self, issued: GrantIssued) -> AuthContext {
        let secret = issued.secret.into_string();
        self.app
            .access_reader()
            .unwrap()
            .authenticate_token(
                HUB_SCOPE,
                &issued.grant.credential.id,
                &secret,
                issued.grant.credential.issued_at_unix_secs,
            )
            .unwrap()
    }

    fn grant(&self, name: &str) -> AuthContext {
        self.authenticate(self.app.create_grant(GrantCreate::new(name), None).unwrap())
    }

    fn write(&self, auth: &AuthContext) -> Result<(), gld_core::conversation::ConversationError> {
        append(
            &self.home,
            auth,
            &self.hub.conversation_scope(auth),
            &self.key,
            NewEntry::Turn {
                id: "turn".into(),
                role: Role::User,
                sender_id: None,
                received_at_ms: None,
                text: "test entry".into(),
                projects: vec![],
                refs: vec![],
            },
            1,
        )?;
        Ok(())
    }

    fn read(
        &self,
        auth: &AuthContext,
    ) -> Result<Context, gld_core::conversation::ConversationError> {
        context(
            &self.home,
            auth,
            &self.hub.conversation_scope(auth),
            &self.key,
            None,
            DEFAULT_BUDGET_CHARS,
            1,
        )
    }

    fn directory(&self, auth: &AuthContext) -> std::path::PathBuf {
        self.home
            .join("conversations")
            .join(auth.id().grant_id().unwrap())
    }
}

#[test]
fn rotation_keeps_and_new_grant_does_not_inherit() {
    in_isolated_home("rotation_keeps_and_new_grant_does_not_inherit", || {
        let f = Conversations::open();
        let old = f.grant("same name");
        f.write(&old).unwrap();
        let id = old.id().grant_id().unwrap();
        let rotated = f.app.rotate_token_grant(id, None).unwrap();
        assert_eq!(rotated.grant.credential.revision, 2);
        let rotated = f.authenticate(rotated);
        assert_eq!(rotated.id().grant_id(), Some(id));
        assert_eq!(f.read(&rotated).unwrap().entries[0].text(), "test entry");
        f.app.remove_grant_local(id).unwrap();
        let replacement = f.grant("same name");
        assert_ne!(replacement.id().grant_id(), Some(id));
        assert!(f.read(&replacement).unwrap().entries.is_empty());
    });
}

#[test]
fn revoked_grant_is_rejected_and_purged() {
    in_isolated_home("revoked_grant_is_rejected_and_purged", || {
        let f = Conversations::open();
        let revoked = f.grant("to revoke");
        let other = f.grant("other");
        f.write(&revoked).unwrap();
        f.write(&other).unwrap();
        let dir = f.directory(&revoked);
        assert!(dir.is_dir());
        f.app
            .remove_grant_local(revoked.id().grant_id().unwrap())
            .unwrap();
        assert!(
            !dir.exists(),
            "local removal must purge the conversation directory"
        );
        assert_preserved(&f, &other);
        assert_eq!(
            f.write(&revoked).unwrap_err().code(),
            "CONVERSATION_GRANT_INACTIVE"
        );
        assert_eq!(
            f.read(&revoked).unwrap_err().code(),
            "CONVERSATION_GRANT_INACTIVE"
        );
    });
}

#[test]
fn revoked_grant_is_rejected_and_purged_with_custom_cleanup() {
    in_isolated_home(
        "revoked_grant_is_rejected_and_purged_with_custom_cleanup",
        || {
            let f = Conversations::open();
            let revoked = f.grant("to revoke");
            let other = f.grant("other");
            f.write(&revoked).unwrap();
            f.write(&other).unwrap();
            let dir = f.directory(&revoked);
            assert!(dir.is_dir());
            let access = f.app.access_reader().unwrap();
            let (send, receive) = mpsc::channel();
            let removed = f
                .app
                .remove_grant_with_cleanup(revoked.id().grant_id().unwrap(), move |id, _| {
                    assert_eq!(
                        access
                            .snapshot()
                            .unwrap()
                            .by_grant_id(id)
                            .unwrap()
                            .grant
                            .status,
                        GrantStatus::Revoked
                    );
                    send.send(()).unwrap();
                    (2, 3)
                })
                .unwrap();
            assert_eq!(
                (removed.stopped_commands, removed.stopped_agent_tasks),
                (2, 3)
            );
            receive
                .try_recv()
                .expect("initial cleanup before returning");
            assert!(
                !dir.exists(),
                "routed removal must purge the conversation directory"
            );
            assert_preserved(&f, &other);
            assert_eq!(
                f.write(&revoked).unwrap_err().code(),
                "CONVERSATION_GRANT_INACTIVE"
            );
            assert_eq!(
                f.read(&revoked).unwrap_err().code(),
                "CONVERSATION_GRANT_INACTIVE"
            );

            recreate_in_flight_write(&dir);
            receive
                .recv_timeout(Duration::from_secs(55))
                .expect("delayed cleanup");
            assert!(
                !dir.exists(),
                "delayed cleanup must purge an in-flight write"
            );
            assert_preserved(&f, &other);
        },
    );
}

fn assert_preserved(f: &Conversations, other: &AuthContext) {
    assert!(f.directory(other).is_dir());
    assert_eq!(f.read(other).unwrap().entries[0].text(), "test entry");
}

fn recreate_in_flight_write(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("in-flight"), "test only").unwrap();
}
