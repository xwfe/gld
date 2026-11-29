//! 每台机器只保留一条已认证连接，项目句柄绑定机器与目标项目。
//! 网络等待不持有登记表的锁；断线后不重放调用。

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use gld_core::nodes::identity::forwarded_meta;
use gld_core::nodes::transport::{PeerError, HUB_CALL_TIMEOUT};
#[cfg(test)]
use gld_protocol::node::READ_FILE;
use gld_protocol::node::{
    Catalog, Permission, Project, ProjectAccess, CAPABILITY, PROJECT_TESTS, PROJECT_TESTS_VERSION,
    VERSION,
};
use serde::Deserialize;
use serde_json::{json, Value};

use gld_core::auth::{AccessReader, AuthContext, GrantStatus};
use gld_core::hub::NodeBridge;
use gld_core::nodes::config::{self, AuthenticatedMachine};
use gld_core::nodes::hub_key::MessageSigner;
use gld_core::nodes::{workspace_handle, NativeMember};
use gld_core::tools::workspace::{tool_err, wrap_tool_result, WorkspaceError};

use super::connection::{Connection, ConnectionError};

const HANDSHAKE: Duration = Duration::from_secs(10);

struct Entry {
    generation: String,
    authenticated: AuthenticatedMachine,
    connection: Option<Arc<Connection>>,
    file_projects: Option<Vec<Project>>,
    session_control: bool,
    retired: bool,
}

pub struct Nodes {
    access: AccessReader,
    entries: Mutex<HashMap<String, Entry>>,
    stopped: AtomicBool,
}

/// 先占名额再 Upgrade；握手失败或连接结束时只释放自己的代次。
pub struct Reservation {
    nodes: Weak<Nodes>,
    machine_id: String,
    generation: String,
}

impl Nodes {
    pub fn new(access: AccessReader) -> Self {
        Self {
            access,
            entries: Mutex::default(),
            stopped: AtomicBool::new(false),
        }
    }

    pub fn reserve(
        self: &Arc<Self>,
        authenticated: AuthenticatedMachine,
    ) -> Result<Reservation, &'static str> {
        let id = authenticated.machine.id.clone();
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if self.stopped.load(Ordering::Acquire) {
            return Err("HUB_STOPPING");
        }
        // 鉴权到占名额之间可能发生轮换；在同一登记锁下重新检查当前代次。
        if !config::is_current(&authenticated).unwrap_or(false) {
            return Err("INVALID_NODE_CREDENTIALS");
        }
        if let Some(entry) = entries.get(&id) {
            if !(entry.retired && entry.connection.is_none())
                && !entry.connection.as_ref().is_some_and(|c| c.is_closed())
            {
                return Err("MACHINE_ALREADY_CONNECTED");
            }
        }
        let generation = uuid::Uuid::new_v4().simple().to_string();
        entries.insert(
            id.clone(),
            Entry {
                generation: generation.clone(),
                authenticated,
                connection: None,
                file_projects: None,
                session_control: false,
                retired: false,
            },
        );
        Ok(Reservation {
            nodes: Arc::downgrade(self),
            machine_id: id,
            generation,
        })
    }

    pub fn members(&self) -> Result<Vec<NativeMember>, String> {
        let (hub_id, machines) = config::snapshot()?;
        let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let mut members = Vec::new();
        for machine in machines {
            let live = entries
                .get(&machine.id)
                .filter(|entry| {
                    !machine.revoked
                        && !entry.retired
                        && entry.authenticated.hub_id == hub_id
                        && entry.authenticated.machine.credential_sha256
                            == machine.credential_sha256
                        && entry.authenticated.machine.credential_generation
                            == machine.credential_generation
                        && entry.connection.as_ref().is_some_and(|c| !c.is_closed())
                })
                .and_then(|entry| entry.file_projects.as_ref());
            for project in &machine.projects {
                let advertised =
                    live.and_then(|projects| projects.iter().find(|p| p.id == project.id));
                members.push(NativeMember {
                    id: workspace_handle(&machine.id, &project.id),
                    name: format!("{}/{}", machine.name, project.name),
                    machine_id: machine.id.clone(),
                    remote_workspace_id: project.id.clone(),
                    online: advertised.is_some(),
                    revoked: machine.revoked,
                    tool_profile: advertised
                        .map_or(ProjectAccess::ReadOnly, |p| p.access)
                        .profile()
                        .into(),
                });
            }
        }
        Ok(members)
    }

    pub fn call(
        &self,
        auth: &AuthContext,
        member: &NativeMember,
        name: &str,
        mut args: Value,
    ) -> Value {
        let Some(permission) = Permission::for_tool(name) else {
            return failure(
                "NODE_TOOL_NOT_ALLOWED",
                "This tool is not supported by the native node protocol; nothing was sent.",
                false,
            );
        };
        if permission.requires_tests() && !member.project_access().permits_tests() {
            return failure(
                "NODE_TOOL_NOT_ALLOWED",
                "This project does not advertise test sessions.",
                false,
            );
        }
        let target = &member.remote_workspace_id;
        if workspace_handle(&member.machine_id, target) != member.id {
            return failure(
                "NODE_TARGET_MISMATCH",
                "Native project handle does not match the target.",
                false,
            );
        }
        let meta = match forwarded_meta(auth, &member.id, target, permission) {
            Ok(meta) => meta,
            Err(_) => {
                return failure(
                    "NODE_AUTH_REQUIRED",
                    "No grant authority for this project operation.",
                    false,
                )
            }
        };
        let Some(arguments) = args.as_object_mut() else {
            return failure("INVALID_ARGUMENT", "Expected an arguments object.", false);
        };
        arguments.remove("_meta");
        arguments.insert("workspace".into(), json!(target));
        let live = {
            let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            entries.get(&member.machine_id).and_then(|entry| {
                if entry.retired {
                    return None;
                }
                let project = entry
                    .file_projects
                    .as_ref()?
                    .iter()
                    .find(|p| &p.id == target)?;
                let confirmed = NativeMember {
                    id: member.id.clone(),
                    machine_id: member.machine_id.clone(),
                    remote_workspace_id: project.id.clone(),
                    name: format!("{}/{}", entry.authenticated.machine.name, project.name),
                    online: true,
                    revoked: false,
                    tool_profile: project
                        .access
                        .intersection(member.project_access())
                        .intersection(if auth.may_write_project() {
                            ProjectAccess::FileWrite.with_tests(entry.session_control)
                        } else {
                            ProjectAccess::ReadOnly
                        })
                        .profile()
                        .into(),
                };
                Some((
                    entry.connection.clone()?,
                    entry.authenticated.clone(),
                    confirmed,
                ))
            })
        };
        let Some((connection, authenticated, confirmed)) = live else {
            return match config::snapshot() {
                Err(_) => failure(
                    "NODE_REGISTRY_UNAVAILABLE",
                    "Cannot read the node registry.",
                    true,
                ),
                Ok((_, machines))
                    if machines
                        .iter()
                        .any(|m| m.id == member.machine_id && m.revoked) =>
                {
                    failure(
                        "MACHINE_REVOKED",
                        "This machine credential was revoked; nothing was sent.",
                        false,
                    )
                }
                _ => failure(
                    "MACHINE_OFFLINE",
                    "No ready connection for this native project.",
                    true,
                ),
            };
        };
        if !confirmed.project_access().tools().contains(&name) {
            return failure(
                "NODE_TOOL_NOT_ALLOWED",
                "The active node catalog does not permit this project operation.",
                false,
            );
        }
        match connection.with_peer(|peer| {
            match config::is_current(&authenticated) {
                Ok(true) => {}
                Ok(false) => {
                    return Ok(failure(
                        "NODE_AUTH_REQUIRED",
                        "Node registration is no longer current.",
                        false,
                    ))
                }
                Err(_) => {
                    return Ok(failure(
                        "NODE_REGISTRY_UNAVAILABLE",
                        "Cannot read the node registry.",
                        true,
                    ))
                }
            }
            // 与回收 RPC 共用单连接串行点：排队时撤销的请求不能在回收之后创建进程。
            if permission.requires_tests() {
                let Ok(snapshot) = self.access.snapshot() else {
                    return Ok(failure(
                        "NODE_REGISTRY_UNAVAILABLE",
                        "Cannot read the grant registry.",
                        true,
                    ));
                };
                if !auth
                    .grant()
                    .and_then(|g| snapshot.by_grant_id(&g.id))
                    .is_some_and(|r| {
                        r.grant.status == GrantStatus::Active
                            && r.grant.permissions.write
                            && r.grant.scope.allows(&member.id)
                    })
                {
                    return Ok(failure(
                        "NODE_AUTH_REQUIRED",
                        "No current project test grant.",
                        false,
                    ));
                }
            }
            peer.call_tool_with_meta(name, args, meta, HUB_CALL_TIMEOUT)
                .map(|result| tag_result(result, &confirmed))
        }) {
            Ok(result) => result,
            Err(ConnectionError::Busy) => failure(
                "MACHINE_BUSY",
                "The native node is busy; nothing was sent.",
                true,
            ),
            Err(ConnectionError::Closed) => {
                failure("MACHINE_OFFLINE", "The native connection is closed.", true)
            }
            Err(ConnectionError::Peer(error)) => peer_failure(error),
        }
    }

    /// 先询问该发行方仍有进程的 grant，只向命中的在线节点发送撤销 ID。
    pub(crate) async fn revoke_grant(&self, grant_id: &str) -> usize {
        let peers: Vec<_> = self
            .entries
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .values()
            .filter(|entry| !entry.retired && entry.session_control)
            .filter_map(|entry| Some((entry.connection.clone()?, entry.authenticated.clone())))
            .collect();
        let mut jobs = tokio::task::JoinSet::new();
        for (connection, machine) in peers {
            let grant_id = grant_id.to_owned();
            jobs.spawn_blocking(move || {
                connection.with_revoke_peer(|peer| {
                    revoke_reported_grant(&grant_id, |method, params, timeout| {
                        if !config::is_current(&machine).unwrap_or(false) {
                            return Err(PeerError::Handshake(
                                "Node credential no longer current".into(),
                            ));
                        }
                        peer.request(method, params, timeout)
                    })
                })
            });
        }
        let mut stopped: usize = 0;
        // 慢节点不拖过本机 CLI 的请求期限；后台仍按顺序执行，未及时确认的不虚报。
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            match tokio::time::timeout_at(deadline, jobs.join_next()).await {
                Ok(Some(Ok(Ok(count)))) => stopped = stopped.saturating_add(count),
                Ok(Some(_)) => eprintln!("原生节点会话回收未得到确认；不计入停止数"),
                Ok(None) => break,
                Err(_) => {
                    jobs.detach_all();
                    eprintln!("原生节点会话回收仍在后台等待；不计入本次停止数");
                    break;
                }
            }
        }
        stopped
    }

    /// 持久凭据变更后收回失效连接。锁内读当前代次，避免较早的清理误关新连接。
    pub fn close_stale(&self, machine_id: &str) -> Result<(), String> {
        let connection = {
            let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            let Some(entry) = entries.get_mut(machine_id) else {
                return Ok(());
            };
            if config::is_current(&entry.authenticated)? {
                return Ok(());
            }
            entry.retired = true;
            entry.connection.clone()
        };
        // 实际 socket 关闭后才可复用名额；不让该机器的有界调用占登记表锁。
        if let Some(connection) = connection {
            connection.close();
        }
        Ok(())
    }

    pub fn close_all(&self) {
        self.stopped.store(true, Ordering::Release);
        let connections: Vec<_> = self
            .entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .filter_map(|entry| entry.connection.clone())
            .collect();
        // 一起关：每条都可能要等在途调用收尾，一条条来就成了机器数乘等待时间。
        std::thread::scope(|scope| {
            for connection in &connections {
                scope.spawn(|| connection.close());
            }
        });
    }
}

impl NodeBridge for Nodes {
    fn members(&self) -> Result<Vec<NativeMember>, String> {
        Nodes::members(self)
    }

    fn call(&self, auth: &AuthContext, member: &NativeMember, tool: &str, args: Value) -> Value {
        Nodes::call(self, auth, member, tool, args)
    }
}

impl Reservation {
    pub(super) async fn accept(self, socket: axum::extract::ws::WebSocket, signer: MessageSigner) {
        let connection = Connection::new(socket, signer);
        let Some(nodes) = self.nodes.upgrade() else {
            let _ = tokio::task::spawn_blocking(move || connection.close()).await;
            return;
        };
        let attached = {
            let mut entries = nodes.entries.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = entries.get_mut(&self.machine_id).filter(|entry| {
                entry.generation == self.generation
                    && !entry.retired
                    && !nodes.stopped.load(Ordering::Acquire)
            }) {
                entry.connection = Some(connection.clone());
                true
            } else {
                false
            }
        };
        if !attached {
            let _ = tokio::task::spawn_blocking(move || connection.close()).await;
            return;
        }
        let initialized = {
            let connection = connection.clone();
            let nodes = nodes.clone();
            let machine_id = self.machine_id.clone();
            let generation = self.generation.clone();
            tokio::task::spawn_blocking(move || {
                nodes.initialize(&machine_id, &generation, &connection)
            })
            .await
        };
        if !matches!(initialized, Ok(Ok(()))) {
            let closing = connection.clone();
            let _ = tokio::task::spawn_blocking(move || closing.close()).await;
            return;
        }
        connection.monitor().await;
    }
}

impl Nodes {
    fn validate_reservation(
        &self,
        machine_id: &str,
        generation: &str,
    ) -> Result<AuthenticatedMachine, String> {
        let authenticated = {
            let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            if self.stopped.load(Ordering::Acquire) {
                return Err("HUB_STOPPING".into());
            }
            entries
                .get(machine_id)
                .filter(|entry| entry.generation == generation && !entry.retired)
                .ok_or("NODE_CONNECTION_REPLACED")?
                .authenticated
                .clone()
        };
        if !config::is_current(&authenticated)? {
            return Err("INVALID_NODE_CREDENTIALS".into());
        }
        Ok(authenticated)
    }

    fn initialize(
        &self,
        machine_id: &str,
        generation: &str,
        connection: &Arc<Connection>,
    ) -> Result<(), String> {
        self.validate_reservation(machine_id, generation)?;
        let result = connection
            .with_peer(|peer| {
                peer.initialize_with_capabilities(
                    "gld-hub",
                    json!({"experimental":{CAPABILITY:VERSION,PROJECT_TESTS:PROJECT_TESTS_VERSION,gld_protocol::node::SESSION_CONTROL:gld_protocol::node::SESSION_CONTROL_VERSION}}),
                    HANDSHAKE,
                )
            })
            .map_err(|_| "Native node initialization failed")?;
        let catalog = parse_file_catalog(&result)?;
        let session_control = result["capabilities"]["experimental"]
            [gld_protocol::node::SESSION_CONTROL]
            == gld_protocol::node::SESSION_CONTROL_VERSION;
        let remaining = if session_control {
            let deadline = Instant::now() + HUB_CALL_TIMEOUT;
            connection
                .with_peer(|peer| {
                    reconcile_reported_sessions(&self.access, |method, params, timeout| {
                        self.validate_reservation(machine_id, generation)
                            .map_err(PeerError::Handshake)?;
                        let left = deadline.saturating_duration_since(Instant::now());
                        if left.is_zero() {
                            return Err(PeerError::Handshake(
                                "Node session reconciliation timed out".into(),
                            ));
                        }
                        peer.request(method, params, timeout.min(left))
                    })
                })
                .map_err(|_| "Node session reconciliation failed")?
        } else {
            BTreeSet::new()
        };
        // 数据层在写锁内复核凭据代次；目录落盘不占用其他节点的连接表。
        let authenticated = self.validate_reservation(machine_id, generation)?;
        // 落盘只保存既有的共享级别；权限以本次连接协商的逐工具目录为准。
        let saved: Vec<_> = catalog
            .iter()
            .map(|p| config::NodeProject {
                id: p.id.clone(),
                name: p.name.clone(),
                tool_profile: if p.access == ProjectAccess::ReadOnly {
                    "read-only"
                } else {
                    "file-write"
                }
                .into(),
            })
            .collect();
        config::update_projects(&authenticated, &saved)?;
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let entry = entries
            .get_mut(machine_id)
            .filter(|e| !e.retired && e.generation == generation)
            .ok_or("NODE_CONNECTION_REPLACED")?;
        // 与在线撤销取连接名单使用同一把锁：更早提交的撤销在这里可见，更晚的能找到该连接。
        require_active_sessions(&self.access, &remaining)?;
        entry.session_control = session_control;
        entry.file_projects = Some(catalog);
        Ok(())
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if let Some(nodes) = self.nodes.upgrade() {
            let mut entries = nodes.entries.lock().unwrap_or_else(|e| e.into_inner());
            if entries
                .get(&self.machine_id)
                .is_some_and(|e| e.generation == self.generation)
            {
                entries.remove(&self.machine_id);
            }
        }
    }
}

fn revoke_reported_grant(
    grant_id: &str,
    mut request: impl FnMut(&str, Value, Duration) -> Result<Value, PeerError>,
) -> Result<usize, PeerError> {
    if !session_inventory(&mut request)?.contains(grant_id) {
        return Ok(0);
    }
    revoke_sessions(grant_id, &mut request)
}

fn session_inventory(
    request: &mut impl FnMut(&str, Value, Duration) -> Result<Value, PeerError>,
) -> Result<BTreeSet<String>, PeerError> {
    use gld_protocol::node::{SessionInventory, SESSION_GRANTS};
    let reply = request(SESSION_GRANTS, json!({}), HANDSHAKE)?;
    let reported = SessionInventory::deserialize(&reply).map_err(|_| PeerError::Malformed {
        method: SESSION_GRANTS.into(),
        detail: "invalid grant inventory".into(),
    })?;
    Ok(reported.grants)
}

fn revoke_sessions(
    grant_id: &str,
    request: &mut impl FnMut(&str, Value, Duration) -> Result<Value, PeerError>,
) -> Result<usize, PeerError> {
    use gld_protocol::node::{SessionRevocation, StoppedSessions, REVOKE_SESSIONS};
    let reply = request(
        REVOKE_SESSIONS,
        json!(SessionRevocation {
            grant_id: grant_id.into()
        }),
        Duration::from_secs(30),
    )?;
    StoppedSessions::deserialize(&reply)
        .map(|result| result.stopped)
        .map_err(|_| PeerError::Malformed {
            method: REVOKE_SESSIONS.into(),
            detail: "invalid stopped count".into(),
        })
}

fn reconcile_reported_sessions(
    access: &AccessReader,
    mut request: impl FnMut(&str, Value, Duration) -> Result<Value, PeerError>,
) -> Result<BTreeSet<String>, PeerError> {
    let reported = session_inventory(&mut request)?;
    if reported.is_empty() {
        return Ok(reported);
    }
    let snapshot = access
        .snapshot()
        .map_err(|_| PeerError::Handshake("Cannot read grant snapshot".into()))?;
    let mut revoked = false;
    for id in &reported {
        // 轮换和凭据到期只阻止新请求，不停止已接受的命令；未知 ID 也不是撤销证据。
        if snapshot
            .by_grant_id(id)
            .is_some_and(|r| r.grant.status == GrantStatus::Revoked)
        {
            revoke_sessions(id, &mut request)?;
            revoked = true;
        }
    }
    let remaining = if revoked {
        session_inventory(&mut request)?
    } else {
        reported
    };
    require_active_sessions(access, &remaining).map_err(PeerError::Handshake)?;
    Ok(remaining)
}

fn require_active_sessions(
    access: &AccessReader,
    remaining: &BTreeSet<String>,
) -> Result<(), String> {
    if remaining.is_empty() {
        return Ok(());
    }
    let snapshot = access
        .snapshot()
        .map_err(|_| "Cannot read grant snapshot")?;
    if remaining.iter().all(|id| {
        snapshot
            .by_grant_id(id)
            .is_some_and(|r| r.grant.status == GrantStatus::Active)
    }) {
        Ok(())
    } else {
        Err("Node still reports a revoked or unknown session grant".into())
    }
}

fn parse_file_catalog(result: &Value) -> Result<Vec<Project>, String> {
    let catalog: Catalog =
        Catalog::deserialize(&result["capabilities"]["experimental"][CAPABILITY])
            .map_err(|_| "Missing or invalid native authorization protocol")?;
    if catalog.version != VERSION {
        return Err("Unsupported native authorization protocol".into());
    }
    let extensions = &result["capabilities"]["experimental"];
    if catalog.projects.iter().any(|p| p.access.permits_tests())
        && (extensions[PROJECT_TESTS] != PROJECT_TESTS_VERSION
            || extensions[gld_protocol::node::SESSION_CONTROL]
                != gld_protocol::node::SESSION_CONTROL_VERSION)
    {
        return Err(
            "Node test sessions require negotiated project tests and session control".into(),
        );
    }
    Ok(catalog.projects)
}

fn tag_result(mut result: Value, member: &NativeMember) -> Value {
    let old = result.get("structuredContent").cloned();
    if let Some(structured) = result
        .get_mut("structuredContent")
        .and_then(Value::as_object_mut)
    {
        structured.insert("hub_workspace".into(), member.listed());
    }
    // 只同步 structuredContent 的等值 JSON 文本副本，不重写远端正文或图片。
    let updated = result.get("structuredContent").cloned();
    if let (Some(old), Some(updated), Some(content)) = (
        old,
        updated,
        result.get_mut("content").and_then(Value::as_array_mut),
    ) {
        for block in content {
            if block["type"] == "text"
                && block["text"].as_str().is_some_and(|text| {
                    serde_json::from_str::<Value>(text).is_ok_and(|value| value == old)
                })
            {
                block["text"] = json!(updated.to_string());
            }
        }
    }
    if let Some(object) = result.as_object_mut() {
        let meta = object.entry("_meta").or_insert_with(|| json!({}));
        if !meta.is_object() {
            *meta = json!({});
        }
        meta["gld/workspace"] = member.listed();
    }
    result
}

fn peer_failure(error: PeerError) -> Value {
    match error {
        PeerError::Unsupported { argument: Some(_), .. } =>
            failure("NODE_ARGUMENT_UNSUPPORTED", "This node does not accept one of the supplied arguments; nothing was sent.", false),
        PeerError::Unsupported { .. } =>
            failure("NODE_TOOL_UNSUPPORTED", "This node does not offer this tool; nothing was sent.", false),
        PeerError::Remote { .. } =>
            failure("NODE_REQUEST_REJECTED", "The node rejected the JSON-RPC request.", false),
        PeerError::Write(error) if error.kind() == std::io::ErrorKind::InvalidInput =>
            failure("NODE_REQUEST_TOO_LARGE", "The request exceeds the node message limit; nothing was sent.", false),
        PeerError::Write(error) if error.kind() == std::io::ErrorKind::NotConnected =>
            failure("MACHINE_OFFLINE", "The selected machine is offline; nothing was sent.", true),
        _ => failure("NODE_OUTCOME_UNKNOWN", "The connection failed before a valid reply arrived. The outcome is unknown; the request was not replayed.", false),
    }
}

fn failure(code: &'static str, message: &str, retryable: bool) -> Value {
    wrap_tool_result(tool_err(WorkspaceError::Tool {
        code,
        message: message.into(),
        category: "runtime",
        retryable,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::test_home::run_isolated;
    use gld_core::auth::{
        ActionsSubject, CredentialKind, Grant, GrantPermissions, GrantStatus, McpSubject,
        ProjectScope,
    };
    use serde_json::json;

    fn isolated_access() -> (tempfile::TempDir, gld_core::auth::AccessStore) {
        let home = tempfile::tempdir().unwrap();
        let store = gld_core::auth::AccessStore::open_in(home.path()).unwrap();
        (home, store)
    }

    #[test]
    fn reconnect_cleans_tombstones_and_only_publishes_current_survivors() {
        use gld_core::auth::GrantCreation;
        use gld_protocol::node::{REVOKE_SESSIONS, SESSION_GRANTS};
        let (_home, store) = isolated_access();
        let issue = |name: &str| {
            store
                .create_grant(
                    GrantCreation {
                        name: name.into(),
                        scope: ProjectScope::AllProjects,
                        permissions: GrantPermissions::default(),
                        kind: CredentialKind::Token,
                        ttl: None,
                        allowed_origins: vec![],
                    },
                    1,
                )
                .unwrap()
                .record
                .grant
                .id
        };
        let old = issue("retire");
        let keep = issue("keep");
        store.revoke(&old).unwrap();
        store.rotate_grant("keep", None, 2).unwrap();
        let current = store.reader();
        let exchange = |confirm: bool| {
            let mut sent = vec![];
            let remaining =
                reconcile_reported_sessions(&current, |method, params, _| match method {
                    SESSION_GRANTS if sent.is_empty() || !confirm => {
                        Ok(json!({"grants":[old,keep]}))
                    }
                    SESSION_GRANTS => Ok(json!({"grants":[keep]})),
                    REVOKE_SESSIONS => {
                        sent.push(params);
                        Ok(json!({"stopped":1}))
                    }
                    _ => unreachable!(),
                });
            assert_eq!(sent, vec![json!({"grant_id":old})]);
            remaining
        };
        assert!(exchange(false).is_err(), "不能只凭 stopped 数宣布上线");
        let remaining = exchange(true).unwrap();
        assert_eq!(remaining, BTreeSet::from([keep.clone()]));
        assert!(reconcile_reported_sessions(&current, |method, _, _| {
            assert_eq!(method, SESSION_GRANTS, "未知 ID 不应当作撤销依据");
            Ok(json!({"grants":["unknown"]}))
        })
        .is_err());
        store.revoke(&keep).unwrap();
        assert!(
            require_active_sessions(&current, &remaining).is_err(),
            "握手期间新提交的撤销不能漏过"
        );
    }

    #[test]
    fn native_revocation_only_names_a_grant_reported_by_this_node() {
        use gld_protocol::node::{REVOKE_SESSIONS, SESSION_GRANTS};
        for (inventory, expected) in [
            (json!({"grants":["grant-extra"]}), Some(0)),
            (json!({"grants":["grant"]}), Some(2)),
            (json!({"grants":null}), None),
        ] {
            let mut calls = vec![];
            let count = revoke_reported_grant("grant", |name, params, _| {
                calls.push(name.to_string());
                match name {
                    SESSION_GRANTS => {
                        assert_eq!(params, json!({}));
                        Ok(inventory.clone())
                    }
                    REVOKE_SESSIONS => {
                        assert_eq!(params, json!({"grant_id":"grant"}));
                        Ok(json!({"stopped":2}))
                    }
                    _ => unreachable!(),
                }
            });
            assert_eq!(count.ok(), expected);
            assert_eq!(calls.len(), if expected == Some(2) { 2 } else { 1 });
        }
    }

    #[test]
    fn an_old_or_ambiguous_catalog_cannot_grant_file_write_access() {
        for value in [
            json!(null),
            json!({"projects":[]}),
            json!({"version":1,"projects":[]}),
            json!({"version":VERSION,"projects":[{"id":"p","name":"p"}]}),
            json!({"version":VERSION,"projects":[{"id":"p","name":"p","access":"commands"}]}),
            json!({"version":VERSION,"projects":[{"id":"p","name":"p","write":true}]}),
            json!({"version":VERSION,"projects":[{"id":"p","name":"p","access":"file-write-tests"}]}),
        ] {
            assert!(parse_file_catalog(
                &json!({"capabilities":{"experimental":{CAPABILITY:value}}})
            )
            .is_err());
        }
    }

    #[test]
    fn workspace_handles_are_stable_and_machine_scoped() {
        assert_eq!(
            workspace_handle("one", "api"),
            workspace_handle("one", "api")
        );
        assert_ne!(
            workspace_handle("one", "api"),
            workspace_handle("two", "api")
        );
        assert_ne!(workspace_handle("a:b", "c"), workspace_handle("a", "b:c"));
        assert!(workspace_handle("one", "api").starts_with("n_"));
    }

    #[test]
    fn a_selected_handle_cannot_be_retargeted_by_a_generation() {
        let project = "1".repeat(32);
        let machine = "2".repeat(32);
        let handle = workspace_handle(&machine, &project);
        let auth = AuthContext::verified_mcp(
            "hub",
            Grant {
                id: "selected".into(),
                name: "selected".into(),
                scope: ProjectScope::Selected(vec![handle.clone()]),
                permissions: GrantPermissions::default(),
                status: GrantStatus::Active,
            },
            CredentialKind::Token,
            McpSubject::Token,
        )
        .unwrap();
        let mut other = NativeMember {
            id: handle,
            name: "ignored".into(),
            machine_id: machine,
            remote_workspace_id: "3".repeat(32),
            online: true,
            revoked: false,
            tool_profile: "commands".into(),
        };
        let (_home, store) = isolated_access();
        let nodes = Nodes::new(store.reader());
        assert_eq!(
            nodes.call(&auth, &other, READ_FILE, json!({}))["structuredContent"]["error"]["code"],
            "NODE_TARGET_MISMATCH"
        );
        other.id = workspace_handle(&other.machine_id, &other.remote_workspace_id);
        assert_eq!(
            nodes.call(&auth, &other, READ_FILE, json!({}))["structuredContent"]["error"]["code"],
            "NODE_AUTH_REQUIRED"
        );
    }

    #[test]
    fn no_identity_can_send_an_exec_request_over_the_file_protocol() {
        let (_home, store) = isolated_access();
        let nodes = Nodes::new(store.reader());
        let member = NativeMember {
            id: "n_project".into(),
            name: "node/project".into(),
            machine_id: "machine".into(),
            remote_workspace_id: "project".into(),
            online: true,
            revoked: false,
            tool_profile: "commands".into(),
        };
        let grant = Grant {
            id: "grant-id".into(),
            name: "fixture".into(),
            scope: ProjectScope::AllProjects,
            permissions: GrantPermissions {
                write: true,
                ..GrantPermissions::default()
            },
            status: GrantStatus::Active,
        };
        for auth in [
            AuthContext::local_operator(),
            AuthContext::verified_mcp(
                "hub",
                grant.clone(),
                CredentialKind::Token,
                McpSubject::Token,
            )
            .unwrap(),
            AuthContext::verified_mcp(
                "hub",
                grant.clone(),
                CredentialKind::OAuth,
                McpSubject::OAuth {
                    client_id: "client".into(),
                },
            )
            .unwrap(),
            AuthContext::verified_mcp("hub", grant, CredentialKind::Url, McpSubject::Url).unwrap(),
            AuthContext::actions("actions", "project", ActionsSubject::ApiKey, true).unwrap(),
            AuthContext::actions("actions", "project", ActionsSubject::Anonymous, true).unwrap(),
        ] {
            let result = nodes.call(&auth, &member, "exec_command", json!({"cmd": "unused"}));
            assert_eq!(
                result["structuredContent"]["error"]["code"],
                "NODE_TOOL_NOT_ALLOWED"
            );
            assert_eq!(result["isError"], true);
        }
    }

    #[test]
    fn readiness_rechecks_current_credentials_and_reservation_generation() {
        run_isolated(
            module_path!(),
            "readiness_rechecks_current_credentials_and_reservation_generation",
            || {
                let machine = "22222222222222222222222222222222";
                let first_token = "synthetic-node-credential-0000000000000001";
                let second_token = "synthetic-node-credential-0000000000000002";
                config::register_machine("test-node", Some(machine), first_token).unwrap();
                let (_home, store) = isolated_access();
                let nodes = Arc::new(Nodes::new(store.reader()));
                let first = nodes
                    .reserve(config::authenticate(machine, first_token).unwrap())
                    .unwrap();
                assert!(nodes
                    .validate_reservation(machine, &first.generation)
                    .is_ok());
                assert_eq!(
                    nodes
                        .validate_reservation(machine, "different-generation")
                        .unwrap_err(),
                    "NODE_CONNECTION_REPLACED"
                );

                config::rotate_credential(machine, second_token).unwrap();
                assert_eq!(
                    nodes
                        .validate_reservation(machine, &first.generation)
                        .unwrap_err(),
                    "INVALID_NODE_CREDENTIALS"
                );
                nodes.close_stale(machine).unwrap();
                let fresh = nodes
                    .reserve(config::authenticate(machine, second_token).unwrap())
                    .unwrap();
                let current_generation = fresh.generation.clone();
                drop(first);
                assert!(nodes
                    .validate_reservation(machine, &current_generation)
                    .is_ok());

                config::revoke_machine(machine).unwrap();
                assert_eq!(
                    nodes
                        .validate_reservation(machine, &current_generation)
                        .unwrap_err(),
                    "INVALID_NODE_CREDENTIALS"
                );
                nodes.close_stale(machine).unwrap();
                assert_eq!(
                    nodes
                        .validate_reservation(machine, &current_generation)
                        .unwrap_err(),
                    "NODE_CONNECTION_REPLACED"
                );
                nodes.close_all();
                assert_eq!(
                    nodes
                        .validate_reservation(machine, &current_generation)
                        .unwrap_err(),
                    "HUB_STOPPING"
                );
                drop(fresh);
            },
        );
    }
}
