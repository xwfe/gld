//! 聚合入口（hub）：一条 MCP 连接访问多个工作区。
//!
//! 它是什么、怎么用、代价是什么见 docs/concepts.md 的「聚合入口」一节；
//! 这里只记实现上必须守住的规矩。
//!
//! 隔离靠下面三条，改代码时哪条都别松：
//!
//! 1. **服务端不记"当前工作区"。** 除 `list_workspaces`、`work_session` 的 start/list
//!    和转发本机 MCP server 的三个工具（见 [`crate::machine_mcp`]）外，每次
//!    `tools/call` 都必须带 `workspace`。hub 被所有对话、所有客户端共用，服务端
//!    一旦记住"刚切到了 api"，另一个对话里没带参数的调用就会落到 api 上——单工作区里 `set_default_cwd`
//!    已经这么坑过人。所以 hub 连 `set_default_cwd` / `get_default_cwd` 都不暴露。
//! 2. **每个成员一份独立的 [`ToolContext`]**，和成员自己的监听器走同一个
//!    [`build_tool_context`]：根目录边界、命令白名单、读限制、Planning 闸门、
//!    Durable Task 基线都跟着成员走。A 里起的 session 拿到 B 去读，得到的是
//!    SESSION_NOT_FOUND，而不是 A 的输出。
//!
//!    **exec 会话表不在上下文里**，归 [`crate::tools::workspace_runtime`] 按
//!    「目录 + 调用方主体」发。hub 的上下文是按成员 id 缓存的，所有客户端共用
//!    一份——会话表要是挂在它上面，B 拿到 A 工具返回里的 `session_id` 就能读 A
//!    的命令输出。所以 [`Hub::call_local`] 必须把 `auth` 带下去
//!    （[`call_tool_as`]），换成 [`crate::tools::call_tool`] 等于把所有连接并
//!    成一个人。
//! 3. **只收紧、不放宽。** 一个工具要同时在 hub 的工具集和成员自己的工具集里
//!    才能调。成员是 read-only，经 hub 照样写不了。
//!
//! 另外两条是"别漏出去"：不在 hub 里的工作区和不存在的工作区报同一个错，
//! 不给枚举机会；成员的说明文件 / Skill / 历史摘要不在 initialize 里混着注入，
//! 由 `workspace_context` 按工作区单独取，免得 A 的 AGENTS.md 被拿去指导 B。
//!
//! ## 成员有三种
//!
//! [`Member::Local`] 是本机的一个工作区目录，[`Member::Remote`] 是另一台机器上
//! 由 ccnm 管着的 workspace。两者**不共用类型、不互相伪装**（RFC-0002 5.1）：
//! 远端成员没有本机根目录、没有 [`ToolContext`]、不建 Planning 文件，gld 这边
//! 连它在对面是哪个目录都不知道。
//! 原生 gld 节点是独立的 Native 成员，记录机器和目标项目 ID，复用本机工具名。
//! 它没有 Hub 本机根目录；工具在节点的受限项目上下文里执行。
//!
//! 工具也是两套，名字不重叠：远端的一律带 `remote_` 前缀，见
//! [`crate::bridge::tools`]。用错了直接报错，**绝不落到另一边执行**——
//! gld 本机也有 `search_text` 和 `list_files`，跟 ccnm 的同名工具根本不是
//! 一个契约（分页、参数、错误码都不同）。

mod grant_scope;
mod native;
#[cfg(test)]
mod node_transport_tests;
pub mod runtime;
mod work_sessions;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use gld_policy::{CallerIdentity, McpSubject};
use serde_json::{json, Value};

use crate::agent_context::render_skill_catalog_for_profile;
use crate::auth::AuthContext;
use crate::bridge::member::{CcnmMember, Mode};
use crate::bridge::peer::PeerError;
#[cfg(test)]
use crate::bridge::session::Open;
use crate::bridge::session::{CodingError, Connections};
use crate::bridge::tools::{self as remote_tools, RemoteTool};
use crate::data::DataStore;
use crate::machine_mcp::{self, installed::Installed, relay::Relay};
use crate::nodes::config::NodeAccess;
use crate::nodes::NativeMember;
use crate::planning::PlanningService;
use crate::settings::{AppSettings, HubConfig};
use crate::tools::registry::{
    canonical_tool_name, exposed_tool_names, list_tools_for_profile, normalize_tool_profile,
};
use crate::tools::workspace::{tool_err, tool_ok, WorkspaceError};
use crate::tools::{build_tool_context, call_tool_as, wrap_mcp_tool_result, SharedToolContext};
use crate::usage::ServiceUsage;
use crate::workspace::{AuthConfig, WorkspaceProfile};

/// 日志目录、OAuth 客户端注册表、密钥共用的作用域名。
///
/// 工作区 id 是 32 位十六进制，`hub` 不可能和它撞上。
pub const HUB_SCOPE: &str = "hub";

/// `serverInfo.name`。不用任何成员的名字：它代表的是一组工作区。
pub const SERVER_NAME: &str = "gld-hub";

/// hub 自己的凭据名。存在数据文件的 `app_secrets["hub"]` 里，和任何工作区、
/// 共享密钥池都不共用——工作区凭据泄露不该连带打开 hub。
pub const HUB_SECRET_KEYS: &[&str] = &[
    "bearer_token",
    "oauth_password",
    "oauth_token_secret",
    "oauth_client_id",
    "openai_tunnel_key",
];

/// 启动监听器要的凭据，由调用方（`App`）从它的数据存储里取出来传进来。
pub struct HubSecrets {
    pub oauth_client_id: String,
    pub oauth_token_secret: String,
    /// 只有公网入口是 OpenAI 隧道时才有：tunnel-client 给每个转发进来的请求带上
    /// [`OPENAI_TUNNEL_HEADER`]，监听器认出它就放行，ChatGPT 那边不用再授权。
    pub openai_tunnel_key: Option<String>,
}

/// OpenAI 隧道转发进来的请求带的请求头，值是服务凭据 `openai_tunnel_key`。
///
/// 不用 `Authorization`：tunnel-client 会把 ChatGPT 带来的请求头最后套上、
/// 同名的盖掉静态值，连接器要是配了别的认证就把它冲掉了。
pub const OPENAI_TUNNEL_HEADER: &str = "x-gld-tunnel-key";

/// 起隧道要的密钥，只能由用户给（`gld secret set`），不能重新生成：
/// 随机一串 Cloudflare、OpenAI 都不认。
pub const HUB_TUNNEL_SECRET_KEYS: &[&str] = &["cloudflare_token", "openai_runtime_key"];

/// 按配置推得出的公网基地址（不带 `/mcp`）；没有公网入口、或者要等隧道起来才知道
/// （Cloudflare 临时地址）时为空串。跑着的服务以 [`runtime::public_base`] 为准。
///
/// 服务自己的隧道（RFC-0004）优先；没配隧道时走老路子：经全局入口是
/// `<入口公网地址>/hub`，入口按这个前缀转到本地端口；入口没启用就退回手动填的
/// public_url，和工作区 `effective_public_url` 一个口径。
pub fn public_base_url(settings: &AppSettings) -> String {
    let hub = &settings.hub;
    match hub.tunnel_type.as_str() {
        "frp" => return crate::tunnel::standalone::frp_public_base(&frp_spec(hub), settings),
        "cloudflare" if hub.cloudflare_mode == "named" => {
            return hub.public_url.trim_end_matches('/').to_string()
        }
        // 临时地址要等隧道起来才知道；OpenAI 隧道根本没有公网地址，ChatGPT 按隧道 ID 找过来。
        "cloudflare" | "openai" => return String::new(),
        _ => {}
    }
    if settings.hub.use_global_gateway && settings.global_gateway.enabled {
        let base = settings.global_gateway.public_url.trim_end_matches('/');
        if base.is_empty() {
            return String::new();
        }
        return format!("{base}/hub");
    }
    settings.hub.public_url.trim_end_matches('/').to_string()
}

/// 服务那条 FRP 隧道的参数。`name` 也是它的 frpc 配置和日志目录名，和
/// [`HUB_SCOPE`] 一样，于是 frpc 的日志就落在服务自己的日志目录里。
pub fn frp_spec(hub: &HubConfig) -> crate::tunnel::standalone::FrpSpec<'_> {
    crate::tunnel::standalone::FrpSpec {
        name: HUB_SCOPE,
        port: hub.local_port,
        frp_profile_id: &hub.frp_profile_id,
        frp_server: "",
        frp_server_port: 0,
        subdomain: &hub.frp_subdomain,
        use_proxy: hub.use_proxy,
    }
}

/// hub 自己提供的两个工具。列成员不需要 `workspace`，取说明需要。
pub const LIST_WORKSPACES: &str = "list_workspaces";
pub const WORKSPACE_CONTEXT: &str = "workspace_context";

/// 经 hub 不暴露的工具：它们改的是所有对话共享的服务端状态，见模块说明第 1 条。
const HIDDEN_TOOLS: &[&str] = &["set_default_cwd", "get_default_cwd"];

const INSTRUCTIONS: &str = "This server is a gld hub: one connection to several workspaces. Every workspace tool call must include `workspace` (a project id or name returned by list_workspaces, or the exact managed ID returned by work_session). Listing projects, work_session start/list and machine MCP relay calls do not need a workspace. The server keeps no current workspace, so pass it again on every workspace call and never rely on the workspace of an earlier call. Workspaces are isolated from each other: paths are relative to the selected workspace root, command sessions and output_ref values only exist in the workspace that created them, and planning mode, permissions and tool sets are enforced per workspace. Before working in a workspace for the first time in a conversation, call workspace_context for it and follow only that workspace's instructions; never apply one workspace's instructions or skills to another. Planning mode is controlled exclusively by the gld CLI, and only the human operator can accept Goal or Plan reviews. If an operation returns DANGEROUS_OPERATION_REQUIRES_CONFIRMATION, retry the same tool with confirm=true only when the user's request already clearly authorizes it; otherwise ask the user. A workspace listed with kind=node is on a native gld machine: use its exact hub workspace id with the normal tools; offline nodes never fall back to this machine. A workspace listed with kind=remote is managed by ccnm and is reached only through the tools named remote_*, which it lists; the hub's own tools do not work on it and the remote_* tools do not work on a local workspace. The two sets are different contracts even where the names look alike, so never substitute one for the other, and read a remote workspace only through its own tools rather than assuming anything about it from a local one.";

/// 成员名单从哪儿来。
enum Members {
    /// 每次请求从数据文件读：增删成员、成员改配置立刻生效，不用重启 hub。
    DataFile,
    /// 节点只共享明确选中的本机项目；不启动监听器或继承 Hub 成员。
    Node {
        access: NodeAccess,
        issuer_scope: String,
    },
    /// 固定的一份，给单元测试用；套 Mutex 是为了测"改完配置下一次调用就生效"。
    #[cfg(test)]
    Fixed(Box<Mutex<Fixed>>),
}

/// 测试里那份固定的成员名单。
#[cfg(test)]
#[derive(Clone)]
struct Fixed {
    profiles: Vec<WorkspaceProfile>,
    remotes: Vec<CcnmMember>,
    settings: AppSettings,
}

/// hub 里的一个成员。
///
/// **不拿假路径把远端塞进本地那套**（RFC-0002 5.1）：`Local` 有本机根目录、
/// 工具上下文、Planning 和 Harness，`Remote` 一样都没有，它只有「哪台机器上的
/// 哪个 workspace」和一个访问上限。
/// 本地 profile 比远端标识大；沿用整份配置快照，不为成员列表额外装箱。
#[allow(clippy::large_enum_variant)]
enum Member {
    Local(WorkspaceProfile),
    Remote(CcnmMember),
    Native(NativeMember),
}

impl Member {
    fn id(&self) -> &str {
        match self {
            Member::Local(profile) => &profile.id,
            Member::Remote(remote) => &remote.id,
            Member::Native(native) => &native.id,
        }
    }

    fn name(&self) -> &str {
        match self {
            Member::Local(profile) => &profile.name,
            Member::Remote(remote) => &remote.name,
            Member::Native(native) => &native.name,
        }
    }
}

struct CachedContext {
    fingerprint: String,
    context: SharedToolContext,
}

/// 一次请求实际落到了哪个成员，监听器拿它往那个工作区的日志里记一笔。
pub struct Routed {
    pub workspace_id: String,
    /// 落到远端成员时是 `None`——远端没有本机工具上下文，这正是分型的意义。
    pub context: Option<SharedToolContext>,
}

/// 本机 MCP server 转发在路由表里的名字，见 [`Hub::execution_route`]。
const MACHINE_MCP_ROUTE: &str = "machine-mcp";

/// Hub 只查询和调用节点；宿主注入实际登记表，执行代注入私有管道桥，不转移连接关闭权。
pub trait NodeBridge: Send + Sync {
    fn members(&self) -> Result<Vec<NativeMember>, String>;
    fn call(&self, auth: &AuthContext, member: &NativeMember, tool: &str, args: Value) -> Value;
}

pub use gld_protocol::generation::ExecutionRoute;

/// 经宿主问节点失败时给模型的回包。等不到回复时节点可能已经执行了，所以不能叫它直接重试。
pub fn node_bridge_failure(message: &str) -> Value {
    plain_result(tool_err(WorkspaceError::Tool {
        code: "NODE_RESULT_UNKNOWN",
        message: format!(
            "Did not get a result from the node; the call may already have run there: {message}"
        ),
        category: "runtime",
        retryable: false,
    }))
}

pub struct Hub {
    members: Members,
    tool_profile: String,
    /// 只用来让 `server_info` 报出真实的认证方式（hub 的，不是成员自己监听器的）。
    auth: AuthConfig,
    usage: Arc<ServiceUsage>,
    contexts: Mutex<HashMap<String, CachedContext>>,
    /// 远端成员的 bridge 连接。本地成员一条都用不到。
    connections: Arc<Connections>,
    /// 宿主注入实际节点表，执行代注入管道桥；节点自身不再转发到其他节点。
    node_bridge: Option<Arc<dyn NodeBridge>>,
    /// 转发本机装好的 MCP server（`gld mcp on` 开了才有东西）。
    relay: Relay,
    /// 测试用：不读这台机器的 `~/.claude.json`，用给定的一份；也不真起进程。
    #[cfg(test)]
    installed: Option<Installed>,
    #[cfg(test)]
    opener: Option<Box<dyn toexec_mcp::Open>>,
    #[cfg(test)]
    managed_home: Option<PathBuf>,
}

impl Hub {
    pub fn new(config: &HubConfig, node_bridge: Arc<dyn NodeBridge>) -> Self {
        Self::with_members(config, Members::DataFile, Connections::new())
            .with_node_bridge(node_bridge)
    }

    #[cfg(test)]
    fn fixed(config: &HubConfig, fixed: Fixed) -> Self {
        Self::with_members(
            config,
            Members::Fixed(Box::new(Mutex::new(fixed))),
            Connections::new(),
        )
    }

    /// 测试用：成员名单固定，远端连接也用合成通道，不起任何子进程。
    #[cfg(test)]
    fn fixed_with_opener(config: &HubConfig, fixed: Fixed, opener: Box<dyn Open>) -> Self {
        Self::with_members(
            config,
            Members::Fixed(Box::new(Mutex::new(fixed))),
            Connections::with_opener(opener),
        )
    }

    fn with_members(config: &HubConfig, members: Members, connections: Connections) -> Self {
        Self {
            members,
            tool_profile: normalize_tool_profile(&config.tool_profile).into(),
            auth: AuthConfig {
                auth_type: config.auth_type.clone(),
                ..AuthConfig::default()
            },
            usage: Arc::new(ServiceUsage::default()),
            contexts: Mutex::new(HashMap::new()),
            connections: Arc::new(connections),
            node_bridge: None,
            relay: Relay::new(),
            #[cfg(test)]
            installed: None,
            #[cfg(test)]
            opener: None,
            #[cfg(test)]
            managed_home: None,
        }
    }

    pub fn with_node_bridge(mut self, bridge: Arc<dyn NodeBridge>) -> Self {
        self.node_bridge = Some(bridge);
        self
    }

    fn node_members(&self) -> Result<Vec<NativeMember>, String> {
        match &self.node_bridge {
            Some(bridge) => bridge.members(),
            None => Ok(Vec::new()),
        }
    }

    fn node_call(
        &self,
        auth: &AuthContext,
        member: &NativeMember,
        tool: &str,
        args: Value,
    ) -> Value {
        match &self.node_bridge {
            Some(bridge) => bridge.call(auth, member, tool, args),
            None => node_bridge_failure("服务没在跑"),
        }
    }

    /// 这条请求的工作区归属。宿主在转发前调，只看不执行；解析规则和 [`Self::call`] 共用。
    ///
    /// 选不中成员（名字错了、grant 看不到）按 `Unbound` 走：错误由执行代按原来的样子报，
    /// 这里只决定路由，不提前拒绝，也不因此记下一个不存在的工作区。
    pub fn execution_route(&self, auth: &AuthContext, body: &Value) -> ExecutionRoute {
        if body.get("method").and_then(Value::as_str) != Some("tools/call") {
            return ExecutionRoute::Discovery;
        }
        let params = body.get("params").cloned().unwrap_or(Value::Null);
        let Some(name) = params.get("name").and_then(Value::as_str) else {
            return ExecutionRoute::Unbound;
        };
        let canonical = canonical_tool_name(name);
        // 本机 MCP server 的进程不分工作区，但有连接和会话，整个算一个“工作区”。
        if machine_mcp::is_tool(canonical) {
            return ExecutionRoute::Owned(MACHINE_MCP_ROUTE.into());
        }
        let args = crate::mcp::tool_arguments(name, &params);
        let Some(selector) = args
            .get("workspace")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        else {
            return ExecutionRoute::Unbound;
        };
        if crate::managed_workspaces::is_id(selector) {
            // 只认登记着的：不然谁都能编一个 id，让路由表记下一堆不存在的工作区，这一代也就退不了。
            let live = self
                .work_store()
                .ok()
                .and_then(|store| store.live().ok())
                .is_some_and(|records| records.iter().any(|record| record.id == selector));
            return if live {
                ExecutionRoute::Owned(selector.to_string())
            } else {
                ExecutionRoute::Unbound
            };
        }
        let Ok((members, _)) = self.snapshot() else {
            return ExecutionRoute::Unbound;
        };
        let members = visible_for(members, auth, &self.tool_profile);
        match resolve_member(&members, selector) {
            Ok(member) => member_route(member),
            Err(_) => ExecutionRoute::Unbound,
        }
    }

    /// 这个归属键（远端成员、本机 MCP 转发）还开着连接吗。开着就不换代：连接上的状态带不走，
    /// 用户开着的浏览器页面、远端的后台命令不能因为升级没了。
    pub fn holds_connection(&self, key: &str) -> bool {
        if key == MACHINE_MCP_ROUTE {
            return self.relay.holds_state();
        }
        self.connections.holds_member(key)
    }

    pub(crate) fn revoke_ccnm_writers(&self, grant_id: &str) {
        self.connections.revoke_grant_writers(grant_id);
    }

    /// 按现在的成员名单收掉已经离开的成员。平时每次工具调用顺手做；切换后旧代可能再也收不到调用，
    /// 宿主定期叫它做一次，不然被 `gld rm` 的项目在旧代里起的命令就没人收了。
    pub fn reconcile(&self) -> Result<(), String> {
        let before = self.connections.before_member_snapshot();
        let (members, _) = self.snapshot()?;
        self.forget_departed(&members, before)
            .map_err(|error| error.message())
    }

    /// 执行代处理宿主路由过来的请求：宿主和这边看到的归属对不上就不执行。
    ///
    /// 两边各读一次配置，中间可能隔着改名、新增、一次读失败。宿主按“没有主人”送到当前代，
    /// 这边却认出了一个已经归旧代的工作区，照跑的话同一个目录就有两代在写，写入序号会漏记。
    pub fn handle_routed(
        &self,
        auth: &AuthContext,
        body: &Value,
        route: &ExecutionRoute,
    ) -> (Value, Option<Routed>) {
        self.handle(auth, body, Some(route))
    }

    /// 测试用：换成内存里的 MCP server，装了哪些也由测试给。
    #[cfg(test)]
    fn with_relay(mut self, opener: Box<dyn toexec_mcp::Open>, installed: Installed) -> Self {
        self.opener = Some(opener);
        self.installed = Some(installed);
        self
    }

    fn installed_mcp(&self) -> Installed {
        #[cfg(test)]
        if let Some(installed) = &self.installed {
            return installed.clone();
        }
        machine_mcp::read_installed()
    }

    /// 开着而且装着的 MCP server 转给 AI 的那三个工具；一个都没有、或者服务是
    /// read-only 时不列（转过去的工具能做什么由 server 决定，只读管不住它）。
    fn relay_definitions(&self, settings: &AppSettings) -> Vec<Value> {
        if self.tool_profile == "read-only" || settings.relayed_mcp_servers.is_empty() {
            return Vec::new();
        }
        let installed = self.installed_mcp();
        let offered = machine_mcp::relay::offered(&settings.relayed_mcp_servers, &installed);
        if offered.is_empty() {
            return Vec::new();
        }
        Relay::definitions(&offered)
    }

    fn call_relay(
        &self,
        auth: &AuthContext,
        tool: &str,
        args: &Value,
        settings: &AppSettings,
    ) -> Value {
        if self.tool_profile == "read-only"
            || !auth.may_use_machine_mcp()
            || (tool == machine_mcp::relay::CALL && !auth.may_call_machine_mcp())
        {
            return plain_result(tool_err(WorkspaceError::Tool {
                code: "TOOL_NOT_ALLOWED",
                message: format!(
                    "{tool} requires the machine_mcp service capability; calling a relayed MCP tool also requires project write permission and a writable service profile."
                ),
                category: "permission",
                retryable: false,
            }));
        }
        let installed = self.installed_mcp();
        let caller = auth.tag();
        let real = machine_mcp::open::Opener::new(machine_mcp::launch(settings));
        #[allow(unused_mut)]
        let mut opener: &dyn toexec_mcp::Open = &real;
        #[cfg(test)]
        if let Some(fake) = &self.opener {
            opener = fake.as_ref();
        }
        self.relay.call(
            tool,
            args,
            &machine_mcp::Scope {
                on: &settings.relayed_mcp_servers,
                installed: &installed,
                opener,
                caller: &caller,
            },
        )
    }

    pub fn usage(&self) -> Arc<ServiceUsage> {
        self.usage.clone()
    }

    /// 结束**经 hub** 起的、还在跑的命令，并关掉所有远端 bridge。
    ///
    /// 只停 [`HUB_SCOPE`] 这个入口的：会话表按目录 + 主体分，同一个目录上
    /// 还有命令行和工作区自己监听器起的命令，操作员停的是 hub，不该连累它们。
    ///
    /// 注入的节点桥由宿主管理，本方法不关闭它。
    /// 会阻塞等进程退出，必须在 `spawn_blocking` 里调。
    pub fn shutdown(&self) {
        self.shutdown_with(|| {});
    }

    pub(crate) fn session_scope(&self) -> &str {
        match &self.members {
            Members::Node { issuer_scope, .. } => issuer_scope,
            _ => HUB_SCOPE,
        }
    }

    /// 宿主在 CCNM 与本机 MCP 之间关闭自己的节点连接，保持原先的关闭顺序。
    /// 调用方须在阻塞线程里调用，且只关此 Hub 对应的节点表。
    pub fn shutdown_with(&self, close_nodes: impl FnOnce()) {
        let contexts: Vec<CachedContext> = self
            .contexts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .drain()
            .map(|(_, cached)| cached)
            .collect();
        for cached in contexts {
            cached
                .context
                .runtime
                .terminate_sessions_in_scope(self.session_scope());
        }
        // 远端 bridge 必须走正常关闭：直接留着进程不管，远端 Runtime 的写锁
        // 会留下 held 标记要人工恢复。
        self.connections.close_all();
        close_nodes();
        self.relay.close_all();
    }

    /// 处理一条 JSON-RPC 请求。会同步跑工具，必须在 `spawn_blocking` 里调。
    ///
    /// `auth` 是监听器验完鉴权之后的主体。远端成员的 bridge 按它分：同一个
    /// 工作区、两个不同的主体，拿到的是两条连接（RFC-0002 5.3）。
    pub fn handle_request(&self, auth: &AuthContext, body: &Value) -> (Value, Option<Routed>) {
        self.handle(auth, body, None)
    }

    fn handle(
        &self,
        auth: &AuthContext,
        body: &Value,
        route: Option<&ExecutionRoute>,
    ) -> (Value, Option<Routed>) {
        let method = body.get("method").and_then(Value::as_str).unwrap_or("");
        let id = body.get("id").cloned().unwrap_or(Value::Null);
        let params = body.get("params").cloned().unwrap_or(Value::Null);

        if id.is_null() && method.starts_with("notifications/") {
            return (Value::Null, None);
        }

        let mut routed = None;
        let result = match method {
            "initialize" => Ok(self.initialize_result(auth)),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({ "tools": self.list_tools_for(auth) })),
            "tools/call" => self.call(auth, &params, &mut routed, route),
            _ => Err(json!({
                "code": -32601,
                "message": format!("Method not found: {method}")
            })),
        };
        let response = match result {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err(error) => json!({ "jsonrpc": "2.0", "id": id, "error": error }),
        };
        (response, routed)
    }

    fn initialize_result(&self, auth: &AuthContext) -> Value {
        let catalog = match self
            .snapshot()
            .map(|(members, settings)| (visible_for(members, auth, &self.tool_profile), settings))
        {
            Ok((members, settings)) if members.is_empty() => {
                if self.work_sessions_offered(&settings, auth) {
                    "No user projects are registered. For a non-project task use work_session action=start; no gld add or Git repository is needed.".into()
                } else {
                    "No workspaces are in this hub yet; the operator adds them from the gld CLI."
                        .into()
                }
            }
            Ok((members, _)) => {
                let lines = members
                    .iter()
                    .map(|member| match member {
                        // 一键放行的项目在连上的第一眼就标出来，workspace_context 里再给全文。
                        Member::Local(local) if local.runtime.command_policy == "all" => format!(
                            "- {} (id {}, command-policy=all: every command is allowed there; tell the user it is on and what you will run before anything risky)",
                            member.name(),
                            member.id()
                        ),
                        Member::Local(_) => format!("- {} (id {})", member.name(), member.id()),
                        Member::Native(native) => format!("- {} (id {}, native node, online={}; use this hub's workspace tools)", native.name, native.id, native.online),
                        Member::Remote(_) => format!(
                            "- {} (id {}, remote: use the remote_* tools)",
                            member.name(),
                            member.id()
                        ),
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                format!(
                    "Workspaces in this hub when the connection was made (call list_workspaces for the current list):\n{lines}"
                )
            }
            Err(error) => format!("The workspace list is unavailable right now: {error}"),
        };
        let relayed = match self.snapshot() {
            Ok((_, settings)) if auth.may_use_machine_mcp() && !self.relay_definitions(&settings).is_empty() => format!(
                "\n\nMCP servers installed on this machine are relayed too, outside any workspace: {} lists them and their tools, {} calls one.",
                machine_mcp::relay::LIST,
                machine_mcp::relay::CALL
            ),
            _ => String::new(),
        };
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {
                "tools": { "listChanged": false },
                "logging": {}
            },
            "serverInfo": {
                "name": SERVER_NAME,
                "title": "hub · gld",
                "version": env!("CARGO_PKG_VERSION")
            },
            "instructions": format!("{INSTRUCTIONS}\n\n{catalog}{relayed}")
        })
    }

    /// 本机操作员看到的工具表。
    pub fn list_tools(&self) -> Vec<Value> {
        self.list_tools_for(&AuthContext::local_operator())
    }

    /// 这条连接被授权的工具表；项目权限、服务能力和节点上限取交集。
    fn list_tools_for(&self, auth: &AuthContext) -> Vec<Value> {
        let read_only = auth.read_only();
        let mut tools = vec![list_workspaces_definition(), workspace_context_definition()];
        tools.extend(
            list_tools_for_profile(&self.tool_profile)
                .into_iter()
                .filter(|tool| {
                    tool.get("name")
                        .and_then(Value::as_str)
                        .is_some_and(|name| {
                            !HIDDEN_TOOLS.contains(&name)
                                && self.node_tool_allowed(name)
                                && (!read_only || read_only_allows(name))
                        })
                })
                .map(|mut tool| {
                    require_workspace(&mut tool["inputSchema"]);
                    tool
                }),
        );
        // 有远端成员才报远端工具。一个只有本地成员的 hub 列出四个永远调不通
        // 的 `remote_*`，只会引着模型去试；`listChanged` 是 false，但这里本来
        // 就以 list_workspaces 为准，跟成员名单一个口径。
        //
        // coding 那几个同理，再窄一层：要有成员的上限真的到 coding 才列。
        // 全是只读成员时列出 `remote_coding_begin`，模型只会得到一个必然
        // 失败的调用。
        if let Ok((members, settings)) = self.snapshot() {
            if self.work_sessions_offered(&settings, auth) {
                tools.push(work_sessions::definition());
            }
            if auth.may_use_machine_mcp() {
                tools.extend(
                    self.relay_definitions(&settings)
                        .into_iter()
                        .filter(|tool| {
                            tool["name"].as_str() != Some(machine_mcp::relay::CALL)
                                || auth.may_call_machine_mcp()
                        }),
                );
            }
            let members = visible_for(members, auth, &self.tool_profile);
            let remotes: Vec<&CcnmMember> = members
                .iter()
                .filter_map(|m| match m {
                    Member::Remote(remote) => Some(remote),
                    Member::Local(_) | Member::Native(_) => None,
                })
                .collect();
            if !remotes.is_empty() {
                let any_coding = remotes
                    .iter()
                    .any(|r| self.ccnm_write_access(auth, r).is_ok());
                tools.extend(remote_tools::definitions(any_coding));
            }
        }
        tools
    }

    /// server_info 里补上**这条连接**的 tools/list 实际给出的工具表（审查 D04）。
    ///
    /// 成员自己的 server_info 报的是成员工具集那一份：含 hub 隐藏掉的
    /// get/set_default_cwd，不含 list_workspaces、远端和中继工具，也没有参数。
    /// 拿它跟客户端看到的表对，对不上也说明不了问题。
    fn with_connection_surface(&self, mut info: Value, auth: &AuthContext) -> Value {
        if let Some(object) = info.as_object_mut() {
            let mut surface = crate::tools::registry::surface_digest(&self.list_tools_for(auth));
            surface["note"] = json!(
                "The tool list this connection's tools/list returns right now. If your own tool list lacks any of these tools or parameters, the client is using a cached older list: refresh the connector's tools (ChatGPT: connector settings → refresh) instead of guessing arguments or asking for permissions."
            );
            object.insert("connection".into(), surface);
        }
        info
    }

    /// 和 [`Self::list_tools_for`] 一个口径：表里没有的，硬发 `tools/call` 也是 Unknown tool。
    fn exposes(&self, name: &str, auth: &AuthContext) -> bool {
        if !self.node_tool_allowed(name) {
            return false;
        }
        let read_only = auth.read_only();
        name == LIST_WORKSPACES
            || name == WORKSPACE_CONTEXT
            || (name == work_sessions::TOOL && auth.may_manage_workspaces())
            || (auth.may_use_machine_mcp()
                && machine_mcp::is_tool(name)
                && (name != machine_mcp::relay::CALL || auth.may_call_machine_mcp()))
            || remote_tools::find(name).is_some()
            || remote_tools::is_session_tool(name)
            || (!HIDDEN_TOOLS.contains(&name)
                && exposed_tool_names(&self.tool_profile).contains(&name)
                && (!read_only || read_only_allows(name)))
    }

    fn call(
        &self,
        auth: &AuthContext,
        params: &Value,
        routed: &mut Option<Routed>,
        route: Option<&ExecutionRoute>,
    ) -> Result<Value, Value> {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| json!({ "code": -32602, "message": "Missing tool name" }))?;
        let canonical = canonical_tool_name(name);
        if !self.exposes(canonical, auth) {
            return Err(json!({
                "code": -32602,
                "message": format!("Unknown tool: {name}"),
                "data": { "reason": "unknown_tool" }
            }));
        }

        let before = self.connections.before_member_snapshot();
        let (members, settings) = match self.snapshot() {
            Ok(snapshot) => snapshot,
            Err(error) => {
                return Ok(plain_result(tool_err(WorkspaceError::Tool {
                    code: "HUB_UNAVAILABLE",
                    message: format!("The hub cannot read its workspace list: {error}"),
                    category: "storage",
                    retryable: true,
                })))
            }
        };
        // 用完整名单：按 grant 过滤之后再判"谁离开了"，就会把别的成员当成走了、
        // 停掉它们的命令。
        if let Err(error) = self.forget_departed(&members, before) {
            return Ok(plain_result(tool_err(error)));
        }
        self.relay.retain(&settings.relayed_mcp_servers);
        let members = visible_for(members, auth, &self.tool_profile);
        if canonical == LIST_WORKSPACES {
            let mut listed = self.node_catalog(&members, auth);
            let caller = match auth.id().identity() {
                CallerIdentity::LocalOperator => Some(json!({"kind": "local_operator"})),
                CallerIdentity::McpClient { grant_id, subject } => {
                    let credential = match subject {
                        McpSubject::Token => "token",
                        McpSubject::OAuth { .. } => "oauth",
                        McpSubject::Url => "url",
                        McpSubject::Tunnel { .. } => "tunnel",
                    };
                    Some(json!({"kind": "mcp", "grant_id": grant_id, "credential": credential}))
                }
                CallerIdentity::ActionsClient { .. } => None,
            };
            if let Some(caller) = caller {
                listed["caller"] = caller;
            }
            if self.work_sessions_offered(&settings, auth) {
                listed["work_sessions"] = json!({
                    "tool": work_sessions::TOOL,
                    "usage": "For a non-project task call work_session action=start with a unique client_request_id; use its returned workspace ID on every subsequent workspace tool call."
                });
            }
            return Ok(plain_result(listed));
        }
        if canonical == work_sessions::TOOL {
            return Ok(self.call_work_session(
                auth,
                &crate::mcp::tool_arguments(name, params),
                &settings,
            ));
        }
        if machine_mcp::is_tool(canonical) {
            let args = crate::mcp::tool_arguments(name, params);
            return Ok(self.call_relay(auth, canonical, &args, &settings));
        }

        let mut args = crate::mcp::tool_arguments(name, params);
        // 必须从参数里拿掉：工具的 schema 大多是 additionalProperties=false，
        // 带着它进 call_tool 的话，校验更严的工具会把整次调用拒掉。
        let selector = args
            .as_object_mut()
            .and_then(|object| object.remove("workspace"));
        let Some(selector) = selector
            .as_ref()
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        else {
            return Ok(plain_result(workspace_required(canonical, &members)));
        };
        if crate::managed_workspaces::is_id(selector) {
            if route.is_some_and(|route| *route != ExecutionRoute::Owned(selector.to_string())) {
                return Ok(plain_result(route_changed(selector)));
            }
            return self
                .call_managed_workspace(auth, canonical, selector, &args, &settings, routed);
        }
        let member = match resolve_member(&members, selector) {
            Ok(member) => member,
            Err(error) => return Ok(plain_result(error)),
        };
        if route.is_some_and(|route| *route != member_route(member)) {
            return Ok(plain_result(route_changed(selector)));
        }

        // 会话工具（begin/end）也是远端的，先分出去。
        if remote_tools::is_session_tool(canonical) {
            return Ok(match member {
                Member::Remote(remote) => {
                    *routed = Some(Routed {
                        workspace_id: remote.id.clone(),
                        context: None,
                    });
                    self.coding_session(auth, canonical, remote, &args)
                }
                Member::Local(_) | Member::Native(_) => plain_result(tool_err(WorkspaceError::ToolDetails {
                    code: "TOOL_IS_FOR_REMOTE_WORKSPACES",
                    message: format!(
                        "{canonical} only works on a remote ccnm workspace; {} uses the hub workspace tools.",
                        member.name()
                    ),
                    category: "validation",
                    retryable: false,
                    details: json!({ "workspace": member_ref(member) }),
                })),
            });
        }

        // 原生节点复用项目工具；ccnm 的 remote_* 保持独立，绝不跨类型兜底执行。
        match (remote_tools::find(canonical), member) {
            (remote_tool, Member::Native(native)) => {
                *routed = Some(Routed { workspace_id: native.id.clone(), context: None });
                if remote_tool.is_some() {
                    return Ok(plain_result(tool_err(WorkspaceError::Tool {
                        code: "TOOL_IS_FOR_REMOTE_WORKSPACES",
                        message: "Native nodes use the normal workspace tools, not remote_*.".into(),
                        category: "validation", retryable: false,
                    })));
                }
                if !native.project_access().tools().contains(&canonical) {
                    return Ok(plain_result(tool_err(WorkspaceError::Tool {
                        code:"NODE_TOOL_NOT_ALLOWED",message:"This tool is not permitted for this caller on the selected native project.".into(),
                        category:"permission",retryable:false,
                    })));
                }
                let result = self.node_call(auth, native, canonical, args.clone());
                Ok(result)
            }
            (Some(tool), Member::Remote(remote)) => {
                *routed = Some(Routed {
                    workspace_id: remote.id.clone(),
                    context: None,
                });
                Ok(self.call_remote(auth, tool, remote, &args))
            }
            (Some(_), Member::Local(local)) => Ok(plain_result(tool_err(
                WorkspaceError::ToolDetails {
                    code: "TOOL_IS_FOR_REMOTE_WORKSPACES",
                    message: format!(
                        "{canonical} only works on a remote ccnm workspace, and {} is a local one. Use this hub's own tools for it.",
                        local.name
                    ),
                    category: "validation",
                    retryable: false,
                    details: json!({ "workspace": member_ref(member) }),
                },
            ))),
            (None, Member::Remote(remote)) => {
                let tools = remote_tool_names(self.ccnm_write_access(auth, remote).is_ok());
                Ok(plain_result(tool_err(WorkspaceError::ToolDetails {
                    code: "TOOL_IS_LOCAL_ONLY",
                    message: format!(
                        "{canonical} runs on this machine, and {} is a remote ccnm workspace. Remote workspaces have their own tools: {}. They are a different contract, not the same tool over a network.",
                        remote.name,
                        tools.join(", ")
                    ),
                    category: "validation",
                    retryable: false,
                    details: json!({
                        "workspace": member_ref(member),
                        "remote_tools": tools,
                    }),
                })))
            }
            (None, Member::Local(local)) => {
                self.call_local(auth, canonical, local, &args, &settings, routed)
            }
        }
    }

    /// 本地成员：和分型之前一模一样，只多带一个调用方主体。
    fn call_local(
        &self,
        auth: &AuthContext,
        canonical: &str,
        member: &WorkspaceProfile,
        args: &Value,
        settings: &AppSettings,
        routed: &mut Option<Routed>,
    ) -> Result<Value, Value> {
        let context = match self.context_for(member, settings) {
            Ok(context) => context,
            Err(message) => {
                return Ok(plain_result(tool_err(WorkspaceError::ToolDetails {
                    code: "WORKSPACE_UNAVAILABLE",
                    message: format!("Workspace {} cannot be opened: {message}", member.name),
                    category: "runtime",
                    retryable: false,
                    details: json!({ "workspace": local_ref(member) }),
                })))
            }
        };
        *routed = Some(Routed {
            workspace_id: member.id.clone(),
            context: Some(context.clone()),
        });

        // 项目关了 confine-reads 时，读工具能读整台机器（数据目录除外）。那是操作员给自己
        // 开的方便，不该跟着开给 grant：grant 用这个项目一律拒，说清楚怎么办（RFC-0007）。
        if auth.grant().is_some() && !member.runtime.confine_reads {
            let result = plain_result(tool_err(WorkspaceError::ToolDetails {
                code: "GRANT_NEEDS_CONFINED_READS",
                message: format!(
                    "Workspace {} lets its read tools reach outside its directory (confine-reads=false), so connections that came in with a grant cannot use it. The operator turns it back on with `gld set {} confine-reads=true`.",
                    member.name, member.name
                ),
                category: "permission",
                retryable: false,
                details: json!({ "workspace": local_ref(member) }),
            }));
            return Ok(result);
        }

        let structured = if matches!(self.members, Members::Node { .. })
            && matches!(canonical, "patch_check" | "apply_patch")
            && (self.node_project_read_only(member) || !auth.may_write_project())
        {
            tool_err(WorkspaceError::Tool {
                code: "NODE_PROJECT_READ_ONLY",
                message: "File patching is not allowed on this node project.".into(),
                category: "permission",
                retryable: false,
            })
        } else if canonical == WORKSPACE_CONTEXT {
            self.workspace_context(member, &context, auth)
        } else if (native::runs_commands(canonical)
            || (auth.is_node_project_call() && canonical == "read_output"))
            && !self.node_project_runs_commands(member)
        {
            native::commands_not_allowed(canonical, member)
        } else if !exposed_tool_names(&context.tool_profile).contains(&canonical) {
            tool_not_in_workspace(canonical, member, &context.tool_profile)
        } else if canonical == "exec_command" && auth.is_node_project_call() {
            native::run_project_test(&context, auth, args)
        } else if canonical == "server_info" {
            let mut info = call_tool_as(&context, auth, canonical, args);
            // 成员的 server_info 按项目工具集报 tools；只读 grant 调不了其中写和执行的那些，
            // 照报的话模型会去试（审查 D07）。
            if auth.read_only() {
                if let Some(tools) = info.get_mut("tools").and_then(Value::as_array_mut) {
                    tools.retain(|name| name.as_str().is_some_and(read_only_allows));
                    let count = tools.len();
                    info["tool_count"] = json!(count);
                }
            }
            self.restrict_node_surface(&mut info, member, auth);
            self.with_connection_surface(info, auth)
        } else {
            call_tool_as(&context, auth, canonical, args)
        };
        let result = wrap_mcp_tool_result(canonical, args, tag_workspace(structured, member));
        context.record_context_block("tool_return", &result);
        Ok(result)
    }

    /// 远端成员：参数过白名单，经 bridge 转一次，结果原样带回来。
    ///
    /// 远端的 `content` / `structuredContent` / `isError` 一个字都不改
    /// （验收项 H04）——那是 ccnm 的契约，改了模型看到的就不是远端说的话。
    /// 是哪个成员答的放在 `_meta` 里，不往 ccnm 的结构化结果里塞字段。
    fn call_remote(
        &self,
        auth: &AuthContext,
        tool: &'static RemoteTool,
        member: &CcnmMember,
        args: &Value,
    ) -> Value {
        let missing = tool.missing_required(args);
        if !missing.is_empty() {
            return plain_result(tool_err(WorkspaceError::ToolDetails {
                code: "MISSING_ARGUMENT",
                message: format!("{} needs {}", tool.name, missing.join(", ")),
                category: "validation",
                retryable: false,
                details: json!({ "missing": missing }),
            }));
        }
        // 超了 gld 这边上限的参数（现在只有 wait_ms）：在这边拒，不替调用方
        // 改小——改小它会以为自己等过了（见 remote_tools::MAX_WAIT_MS）。
        if let Some((argument, max)) = tool.over_limit(args) {
            return plain_result(tool_err(WorkspaceError::ToolDetails {
                code: "ARGUMENT_OUT_OF_RANGE",
                message: format!(
                    "{} takes {argument} up to {max} through this hub, which cuts a remote call off at {} seconds. Ask for less, and call again if the command is still running.",
                    tool.name,
                    crate::bridge::session::CALL_TIMEOUT.as_secs()
                ),
                category: "validation",
                retryable: false,
                details: json!({ "argument": argument, "max": max }),
            }));
        }
        // exec_command 的期限要分前台后台看：后台的期限是命令自己的事（调用
        // 立刻返回），前台的却要跟 hub 的调用预算比——远端那个 120000 的默认
        // 值本身就打得爆它，见 remote_tools::MAX_FOREGROUND_TIMEOUT_MS。
        let foreground = remote_tools::foreground_timeout(tool, args);
        if let remote_tools::ForegroundTimeout::TooLong { max } = foreground {
            return plain_result(tool_err(WorkspaceError::ToolDetails {
                code: "ARGUMENT_OUT_OF_RANGE",
                message: format!(
                    "{} takes timeout_ms up to {max} in the foreground through this hub, which cuts a remote call off at {} seconds; a longer call would end the coding session and stop every background command in it. Set run_in_background instead, then watch it with remote_read_output.",
                    tool.name,
                    crate::bridge::session::CALL_TIMEOUT.as_secs()
                ),
                category: "validation",
                retryable: false,
                details: json!({ "argument": "timeout_ms", "max": max }),
            }));
        }
        let mut forwarded = tool.forward_arguments(args);
        if let remote_tools::ForegroundTimeout::Fill(ms) = foreground {
            forwarded["timeout_ms"] = json!(ms);
        }
        if remote_tools::needs_coding(tool) {
            return self.call_coding(auth, tool, member, args, forwarded);
        }
        match self
            .connections
            .call(&auth.tag(), member, tool.remote_name, forwarded)
        {
            Ok(result) => tag_remote(result, member, Mode::Read),
            Err(error) => plain_result(remote_failure(tool.name, member, error)),
        }
    }

    /// 调用侧先按当前成员名单和稳定项目 ID 解析目标；这里判断该成员可否开写连接。
    fn ccnm_write_access(
        &self,
        auth: &AuthContext,
        member: &CcnmMember,
    ) -> Result<(), (&'static str, &'static str)> {
        if !auth.may_write_project() || (auth.grant().is_none() && !auth.is_local_operator()) {
            return Err((
                "GRANT_CANNOT_WRITE_REMOTE",
                "Remote writing requires a project write grant.",
            ));
        }
        if self.tool_profile == "read-only" {
            return Err(("HUB_IS_READ_ONLY", "The hub is configured read-only."));
        }
        if member.max_mode == Mode::Read {
            return Err(("REMOTE_IS_READ_ONLY", "The workspace is configured read-only. To allow writing, remove it and run `gld remote add <project>` again without --mode read."));
        }
        Ok(())
    }

    fn call_coding(
        &self,
        auth: &AuthContext,
        tool: &'static RemoteTool,
        member: &CcnmMember,
        args: &Value,
        forwarded: Value,
    ) -> Value {
        if let Err(why) = self.ccnm_write_access(auth, member) {
            return remote_write_denied(member, why);
        }
        let Some(handle) = args
            .get(remote_tools::HANDLE_ARG)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        else {
            return plain_result(tool_err(WorkspaceError::ToolDetails {
                code: "MISSING_ARGUMENT",
                message: format!(
                    "{} needs {}: call remote_coding_begin on {} first.",
                    tool.name,
                    remote_tools::HANDLE_ARG,
                    member.name
                ),
                category: "validation",
                retryable: false,
                details: json!({ "missing": [remote_tools::HANDLE_ARG] }),
            }));
        };
        match self
            .connections
            .call_coding(auth.id(), member, handle, tool.remote_name, forwarded)
        {
            Ok(result) => tag_remote(result, member, Mode::Coding),
            Err(error) => plain_result(coding_failure(tool.name, member, error)),
        }
    }

    /// `remote_coding_begin` / `remote_coding_end`。
    fn coding_session(
        &self,
        auth: &AuthContext,
        tool: &str,
        member: &CcnmMember,
        args: &Value,
    ) -> Value {
        if let Err(why) = self.ccnm_write_access(auth, member) {
            return remote_write_denied(member, why);
        }
        if tool == remote_tools::CODING_END {
            let handle = args
                .get(remote_tools::HANDLE_ARG)
                .and_then(Value::as_str)
                .unwrap_or_default();
            self.connections.end_coding(auth.id(), member, handle);
            // 幂等：句柄本来就没了也报成功。调用方重试一次关闭不该拿到失败，
            // 而"已经关了"和"刚刚关掉"对它是同一件事。
            return plain_result(tool_ok(json!({
                "closed": true,
                "workspace": remote_ref(member),
                "note": "Only a matching session is closed and loses its output refs. An old or unrecognized handle does not release another session's write lock."
            })));
        }
        match self.connections.begin_coding(auth.id(), member) {
            Ok(handle) => plain_result(tool_ok(json!({
                "coding_handle": handle,
                "workspace": remote_ref(member),
                "tools": remote_tools::CODING_TOOLS.iter().map(|t| t.name).collect::<Vec<_>>(),
                "note": "This holds the write lock on that machine. Call remote_coding_end as soon as you are done; it also ends by itself after a few idle minutes, and its output_ref values do not survive that."
            }))),
            Err(error) => plain_result(coding_failure(remote_tools::CODING_BEGIN, member, error)),
        }
    }

    /// 当前成员（按加入顺序，跳过已经不存在的 id）和这一刻的全局设置。
    ///
    /// 一个 id 先在本地工作区里找，找不到再去远端成员里找。两边的 id 撞上
    /// 是配置错误，不是这里该兜的事——本地 id 是 32 位十六进制，远端 id 由
    /// 操作员起，撞上得手动改。
    fn snapshot(&self) -> Result<(Vec<Member>, AppSettings), String> {
        let (profiles, remotes, settings) = match &self.members {
            Members::DataFile => DataStore::read_file(|data| {
                Ok((
                    data.profiles.clone(),
                    data.ccnm_members.clone(),
                    AppSettings::from_data(data),
                ))
            })
            .map_err(|error| error.to_string())?,
            Members::Node { access, .. } => self.node_snapshot(&access.shared)?,
            #[cfg(test)]
            Members::Fixed(fixed) => {
                let fixed = fixed.lock().expect("fixed members").clone();
                (fixed.profiles, fixed.remotes, fixed.settings)
            }
        };
        let mut members: Vec<Member> = settings
            .hub
            .members
            .iter()
            .filter_map(|id| {
                profiles
                    .iter()
                    .find(|profile| &profile.id == id)
                    .cloned()
                    .map(Member::Local)
                    .or_else(|| {
                        remotes
                            .iter()
                            .find(|remote| &remote.id == id)
                            .cloned()
                            .map(Member::Remote)
                    })
            })
            .collect();
        if !matches!(self.members, Members::Node { .. }) {
            members.extend(self.node_members()?.into_iter().map(Member::Native));
        }
        Ok((members, settings))
    }

    /// 拿成员的工具上下文；配置变了就按新配置重建。
    ///
    /// 不重建的后果是：`gld ws set allowed-commands=...` 收紧了白名单，
    /// 成员自己的监听器重启后已经生效，经 hub 却还能跑旧白名单里的命令。
    fn context_for(
        &self,
        member: &WorkspaceProfile,
        settings: &AppSettings,
    ) -> Result<SharedToolContext, String> {
        let fingerprint = context_fingerprint(member, settings);
        let mut contexts = self
            .contexts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(cached) = contexts.get(&member.id) {
            if cached.fingerprint == fingerprint {
                return Ok(cached.context.clone());
            }
        }
        let mut context = build_tool_context(
            PathBuf::from(&member.path),
            &member.name,
            self.auth.clone(),
            &member.runtime,
            settings,
            self.usage.clone(),
        )?;
        if matches!(self.members, Members::Node { .. }) {
            // 节点不自动带出整机 Skill / 用户说明；项目根说明走受限文件读取。
            context.agent_context = None;
            context.ai_instructions = member.runtime.ai_instructions.clone();
            context.skills.clear();
        }
        let context = Arc::new(context);
        contexts.insert(
            member.id.clone(),
            CachedContext {
                fingerprint,
                context: context.clone(),
            },
        );
        // 这里**不收命令**。以前是收的，理由是"旧上下文里起的命令不会再有人来
        // 读，不收就是孤儿进程"——会话表跟着上下文走，上下文一换那些 session_id
        // 就查不到了。现在表归目录 + 主体所有，换上下文不影响，同一个客户端接着
        // 拿旧 session_id 读得到。
        //
        // 所以那个理由没了，而收命令的代价一直都在：指纹里有 AI 说明、可执行
        // 路径这些字段，改一行全局说明就会重建一次上下文，正在跑的 `npm run dev`
        // 被顺手杀掉。要停某个入口的命令有专门的办法，见 [`Hub::shutdown`]。
        Ok(context)
    }

    /// 被移出 hub 或已经 destroy 的成员：丢掉上下文，收掉它的命令和远端连接。
    ///
    /// 远端那半是 RFC-0002 5.1「成员删除/权限收紧/配置变化须使对应旧会话
    /// 失效」——操作员把成员摘出去了，正在开着的 bridge 不能还留着。
    fn forget_departed(&self, members: &[Member], before: u64) -> Result<(), WorkspaceError> {
        let departed: Vec<CachedContext> = {
            let mut contexts = self
                .contexts
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            // 在 context 锁内读取完整登记：并发 start 不能在过期快照之后插入一个
            // context，紧接着就被别的请求误判为离开。此处绝不按调用方过滤。
            let managed = self.work_store()?.live()?;
            let gone: Vec<String> = contexts
                .keys()
                .filter(|id| {
                    !members.iter().any(|member| member.id() == id.as_str())
                        && !managed.iter().any(|record| &record.id == *id)
                })
                .cloned()
                .collect();
            gone.iter().filter_map(|id| contexts.remove(id)).collect()
        };
        // 只收经 hub 起的：操作员收回的是"经这个入口访问它"的权限，那个工作区
        // 自己的监听器和命令行起的命令不在这次收回的范围里。节点入口按配对 Hub 区分：
        // 项目移除后调用方连 kill_session 都调不到它了，这里不收就没人收。
        let scope = self.session_scope();
        for cached in departed {
            cached.context.runtime.terminate_sessions_in_scope(scope);
        }
        self.connections.reconcile_members(before, |held| {
            members
                .iter()
                .any(|member| matches!(member, Member::Remote(remote) if remote == held))
        });
        Ok(())
    }

    fn workspace_context(
        &self,
        member: &WorkspaceProfile,
        context: &SharedToolContext,
        auth: &AuthContext,
    ) -> Value {
        let member_tools = exposed_tool_names(&context.tool_profile);
        let read_only = auth.read_only();
        let tools: Vec<&str> = exposed_tool_names(&self.tool_profile)
            .into_iter()
            .filter(|name| {
                !HIDDEN_TOOLS.contains(name)
                    && member_tools.contains(name)
                    && (!read_only || read_only_allows(name))
            })
            .collect();
        // 目录怎么给（compact 有字符预算）和单工作区 initialize 走同一个函数，
        // 两边口径不会漂。
        let skills =
            render_skill_catalog_for_profile(&context.current_skills(), &context.tool_profile).text;
        let mut out = json!({
            "name": member.name,
            "path": member.path,
            "tool_profile": context.tool_profile,
            "command_policy": context.policy.command_policy,
            "tools": tools,
            "planning_mode": PlanningService::new(context.workspace.root())
                .state()
                .ok()
                .map(|state| state.mode),
            "instructions": if matches!(self.members, Members::Node { .. }) {
                native::project_instructions(context)
            } else { context.current_ai_instructions() },
            "skills": skills,
            "history_context": crate::tools::history::context_snapshot(context).ok().flatten(),
            "scope": "These instructions and skills apply to this workspace only."
        });
        if context.policy.allows_all_commands() {
            out["risk"] = json!(crate::tools::policy::ALLOW_ALL_NOTICE);
        }
        self.restrict_node_surface(&mut out, member, auth);
        tool_ok(out)
    }
}

/// 决定成员上下文长什么样的全部输入。
///
/// 和 [`build_tool_context`] 读的字段一一对应：那边多读一个字段而这里没加，
/// 改了那个配置 hub 就会一直用旧的。不直接拿整份设置比，是因为里面有密钥、
/// hub 成员列表这些常变但无关的东西，每次变都重建会把正在跑的命令一起杀掉。
pub(crate) fn context_fingerprint(member: &WorkspaceProfile, settings: &AppSettings) -> String {
    serde_json::to_string(&(
        &member.path,
        &member.name,
        &member.runtime,
        &settings.global_executable_paths,
        &settings.global_ai_instructions,
        &settings.global_instruction_sources,
        &settings.global_skill_sources,
        &settings.global_custom_instruction_paths,
        &settings.global_custom_skill_paths,
        &settings.global_hidden_skills,
    ))
    .unwrap_or_default()
}

/// 现在还算数的工作区归属键。不在里面的说明项目已经删了、work_session 已经收尾，
/// 不用再占着旧代。读不出来时报错，宁可多留也不能误判。
pub fn known_owner_keys() -> Result<std::collections::HashSet<String>, String> {
    let (mut keys, _) = DataStore::read_file(|data| {
        let mut keys = std::collections::HashSet::new();
        for profile in &data.profiles {
            keys.insert(crate::generation::root_key(std::path::Path::new(
                &profile.path,
            )));
        }
        for remote in &data.ccnm_members {
            keys.insert(remote.id.clone());
        }
        Ok((keys, ()))
    })
    .map_err(|error| error.to_string())?;
    keys.insert(MACHINE_MCP_ROUTE.to_string());
    let home = crate::home::data_home().map_err(|error| error.to_string())?;
    let live = crate::managed_workspaces::Store::new(home)
        .live()
        .map_err(|error| error.message())?;
    keys.extend(live.into_iter().map(|record| record.id));
    Ok(keys)
}

/// 这个成员的工作区状态归谁管。节点上的状态在节点那台机器上，这边哪一代转发都一样。
fn member_route(member: &Member) -> ExecutionRoute {
    match member {
        Member::Local(profile) => ExecutionRoute::Owned(crate::generation::root_key(
            std::path::Path::new(&profile.path),
        )),
        Member::Remote(remote) => ExecutionRoute::Owned(remote.id.clone()),
        Member::Native(_) => ExecutionRoute::Unbound,
    }
}

/// 没执行，重试一次就对了：重试时两边读到的是同一份配置。
fn route_changed(selector: &str) -> Value {
    tool_err(WorkspaceError::Tool {
        code: "WORKSPACE_ROUTE_CHANGED",
        message: format!(
            "The workspace list changed while routing this call to {selector}. Nothing ran; call again."
        ),
        category: "runtime",
        retryable: true,
    })
}

/// 这把凭据看得到的成员（RFC-0007）。范围外的当成不存在：不列、不进任何报错的候选，
/// 按名字或 id 去调报的也是 `WORKSPACE_NOT_IN_HUB`。
fn visible_for(members: Vec<Member>, auth: &AuthContext, hub_profile: &str) -> Vec<Member> {
    let mut native_ceiling = None;
    members
        .into_iter()
        .filter(|member| {
            auth.allows_project(member.id())
                && (!matches!(member, Member::Native(_))
                    || auth.is_local_operator()
                    || (auth.scope() == HUB_SCOPE && auth.grant().is_some()))
        })
        .map(|mut member| {
            if let Member::Native(node) = &mut member {
                node.limit_access(*native_ceiling.get_or_insert_with(|| {
                    if auth.grant().is_some() && auth.may_write_project() {
                        native::profile_project_access(hub_profile)
                    } else {
                        gld_protocol::node::ProjectAccess::ReadOnly
                    }
                }));
            }
            member
        })
        .collect()
}

fn remote_write_denied(member: &CcnmMember, (code, reason): (&'static str, &'static str)) -> Value {
    plain_result(tool_err(WorkspaceError::ToolDetails {
        code,
        message: format!("{}: {reason}", member.name),
        category: "permission",
        retryable: false,
        details: json!({ "workspace": remote_ref(member) }),
    }))
}

/// 只读 grant 能调的本地工具：就是 read-only 工具集那一份，和服务、项目自己的工具集
/// 再取交集。
fn read_only_allows(name: &str) -> bool {
    exposed_tool_names("read-only").contains(&name)
}

/// 按 id、名称、不分大小写的名称、id 前缀（≥4 位）的顺序找成员。
///
/// 不复用命令行的 `-w` 解析：那边还认路径、报错教人跑 `gld workspace list`，
/// 而这里的读者是模型，候选列表只能来自 hub 成员——漏出其他工作区的名字就是泄露。
fn resolve_member<'a>(members: &'a [Member], selector: &str) -> Result<&'a Member, Value> {
    // 已发出的原生句柄只能按 ID 解析。摘掉节点或过滤授权后，不能落到碰巧同名的本机目录。
    if selector
        .strip_prefix("n_")
        .is_some_and(crate::nodes::config::valid_id)
    {
        return members
            .iter()
            .find(|m| matches!(m, Member::Native(_)) && m.id() == selector)
            .ok_or_else(|| workspace_not_in_hub(selector, members));
    }
    if let Some(found) = members.iter().find(|member| member.id() == selector) {
        return Ok(found);
    }
    let rules: [&dyn Fn(&Member) -> bool; 3] = [
        &|member| member.name() == selector,
        &|member| member.name().eq_ignore_ascii_case(selector),
        &|member| selector.len() >= 4 && member.id().starts_with(selector),
    ];
    for rule in rules {
        let matched: Vec<&Member> = members.iter().filter(|member| rule(member)).collect();
        match matched.as_slice() {
            [] => continue,
            [only] => return Ok(only),
            several => {
                return Err(tool_err(WorkspaceError::ToolDetails {
                    code: "WORKSPACE_AMBIGUOUS",
                    message: format!(
                        "\"{selector}\" matches several workspaces in this hub; pass the full id instead: {}",
                        describe(several.iter().copied())
                    ),
                    category: "validation",
                    retryable: false,
                    details: json!({ "candidates": several.iter().map(|member| member_ref(member)).collect::<Vec<_>>() }),
                }))
            }
        }
    }
    Err(workspace_not_in_hub(selector, members))
}

fn workspace_not_in_hub(selector: &str, members: &[Member]) -> Value {
    tool_err(WorkspaceError::ToolDetails {
        code: "WORKSPACE_NOT_IN_HUB",
        message: format!(
            "No workspace \"{selector}\" in this hub. Available: {}",
            describe(members.iter())
        ),
        category: "validation",
        retryable: false,
        details: json!({ "available": members.iter().map(member_ref).collect::<Vec<_>>() }),
    })
}

fn workspace_required(tool: &str, members: &[Member]) -> Value {
    tool_err(WorkspaceError::ToolDetails {
        code: "WORKSPACE_REQUIRED",
        message: format!(
            "{tool} needs a `workspace` argument: this hub serves several workspaces and keeps no current one. Available: {}",
            describe(members.iter())
        ),
        category: "validation",
        retryable: false,
        details: json!({ "available": members.iter().map(member_ref).collect::<Vec<_>>() }),
    })
}

fn tool_not_in_workspace(tool: &str, member: &WorkspaceProfile, profile: &str) -> Value {
    tool_err(WorkspaceError::ToolDetails {
        code: "TOOL_NOT_ALLOWED_IN_WORKSPACE",
        message: format!(
            "{tool} is not available in workspace {} (its tool profile is {profile}). The hub never widens a workspace's own tool set.",
            member.name
        ),
        category: "permission",
        retryable: false,
        details: json!({ "workspace": local_ref(member), "tool_profile": profile }),
    })
}

fn list_workspaces(members: &[Member], can_code: impl Fn(&CcnmMember) -> bool) -> Value {
    tool_ok(json!({
        "workspaces": members
            .iter()
            .map(|member| match member {
                Member::Native(native) => native.listed(),
                Member::Local(local) => {
                    let mut entry = json!({
                        "id": local.id,
                        "name": local.name,
                        "kind": "local",
                        "path": local.path,
                        "tool_profile": normalize_tool_profile(&local.runtime.tool_profile),
                    });
                    if !std::path::Path::new(&local.path).is_dir() {
                        entry["available"] = json!(false);
                    }
                    if local.runtime.command_policy == "all" {
                        entry["command_policy"] = json!("all");
                        entry["risk"] = json!(crate::tools::policy::ALLOW_ALL_NOTICE);
                    }
                    entry
                }
                // 远端不报 path：那是对面机器上的目录，gld 这边根本不知道，
                // 报一个假的比不报更糟。也不报 node —— 模型路由只需要 id。
                Member::Remote(remote) => {
                    let coding = can_code(remote);
                    json!({
                        "id": remote.id,
                        "name": remote.name,
                        "kind": "remote",
                        "mode": if coding { "coding" } else { "read" },
                        "tools": remote_tool_names(coding),
                    })
                }
            })
            .collect::<Vec<_>>(),
        "count": members.len(),
        "usage": "Pass one of these ids or names as `workspace` on every other tool call. A workspace with kind=node uses the normal workspace tools and its exact id, including when its machine is offline. A workspace with kind=remote uses only the remote_* tools it lists."
    }))
}

/// hub 暴露的远端工具名，用在报错和 `list_workspaces` 里。
fn remote_tool_names(with_coding: bool) -> Vec<&'static str> {
    let mut names: Vec<_> = remote_tools::READ_TOOLS.iter().map(|t| t.name).collect();
    if with_coding {
        names.extend([remote_tools::CODING_BEGIN, remote_tools::CODING_END]);
        names.extend(remote_tools::CODING_TOOLS.iter().map(|t| t.name));
    }
    names
}

fn member_ref(member: &Member) -> Value {
    json!({ "id": member.id(), "name": member.name() })
}

fn local_ref(member: &WorkspaceProfile) -> Value {
    json!({ "id": member.id, "name": member.name })
}

fn remote_ref(member: &CcnmMember) -> Value {
    json!({ "id": member.id, "name": member.name })
}

fn describe<'a>(members: impl Iterator<Item = &'a Member>) -> String {
    let listed = members
        .map(|member| format!("{} (id {})", member.name(), member.id()))
        .collect::<Vec<_>>();
    if listed.is_empty() {
        "none".into()
    } else {
        listed.join(", ")
    }
}

/// 一次远端调用没走通，翻译成模型和操作员都能照着做事的错。
///
/// 每种失败一个码：告诉模型「重试有没有用」，告诉操作员「该去看哪儿」。
/// 合成一个 REMOTE_ERROR 的话，「ccnm 没装」和「网络抖了一下」看起来一样。
///
/// `Closed` 会把远端 stderr 的最后一段带出来——ccnm 的 `CCNM_E_*` 诊断只在
/// 那里，丢掉就只剩「连接断了」，没人查得下去。gld 从不往 bridge 传凭据，
/// 这段文本里也就不会有。
fn remote_failure(tool: &str, member: &CcnmMember, error: PeerError) -> Value {
    let (code, category, retryable) = match &error {
        // 本机根本没起来这个程序：装没装、路径对不对，是操作员的事。
        PeerError::Spawn { .. } => ("REMOTE_BRIDGE_NOT_STARTED", "runtime", false),
        PeerError::Write(_) => ("REMOTE_BRIDGE_CLOSED", "runtime", true),
        PeerError::Closed { stderr, .. } => classify_startup_failure(stderr),
        // 只读工具没有副作用，重试是安全的。写操作另走 coding_failure。
        PeerError::Timeout { .. } => ("REMOTE_TIMEOUT", "runtime", true),
        PeerError::Malformed { .. } => ("REMOTE_PROTOCOL_ERROR", "runtime", false),
        PeerError::Remote { .. } => ("REMOTE_REFUSED", "runtime", false),
        PeerError::Handshake(_) => ("REMOTE_PROTOCOL_MISMATCH", "runtime", false),
        // 远端那一版没这个工具 / 不收这个参数。**调用没发出去**，所以它跟
        // 「断在半路」是两回事：那边什么都没做，重试也没用，要升级 ccnm。
        PeerError::Unsupported { .. } => ("REMOTE_TOOL_UNSUPPORTED", "validation", false),
    };
    // 拒绝是照着对面哪一份能力做的，说出来才判断得了"我升过 ccnm 了吗"、
    // "是不是连错机器了"（跨仓评审 X10：能力代次不用另造，握手的 serverInfo
    // 加 tools/list 就是）。只有这一种错有这份依据——别的错发生在核对之前。
    let mut details = json!({ "workspace": remote_ref(member) });
    if let PeerError::Unsupported { remote, .. } = &error {
        details["remote_capabilities"] = remote.to_value();
    }
    // 远端的 ccnm 只在有 server 可转时才列 call_mcp_tool（P49），所以"没有这个
    // 工具"多半不是版本旧，而是那边没东西可转：说"升级 ccnm"会把人支错方向。
    let message = match &error {
        PeerError::Unsupported {
            argument: None,
            remote,
            ..
        } if tool == "remote_call_mcp_tool" => format!(
            "{tool} on remote workspace {}: the ccnm on that machine offers no MCP server to relay -- none is declared in the project's .mcp.json or installed for the account the runtime uses, [runtime_mcp] is off in its config, or it predates relaying MCP servers. It reports itself as {}; the call was not sent.",
            member.name,
            remote.label()
        ),
        _ => format!("{tool} on remote workspace {}: {error}", member.name),
    };
    tool_err(WorkspaceError::ToolDetails {
        code,
        message,
        category,
        retryable,
        details,
    })
}

/// 远端在 MCP 握手之前就失败了，从它 stderr 上那句话认出是哪一种。
///
/// ccnm 的写锁有两种拿不到（协议第 7 节），**给调用方的指示完全相反**：
///
/// - **busy**：别人正开着一个会话。等一会儿，或者改用只读。可重试。
/// - **unknown**：锁的状态说不清（锁文件坏了、上次的持有者被打断留下了
///   `held`）。协议原话是「人去看现场，不要重试到它"好了"」——因为"好了"
///   的另一种可能是两个 Agent 同时在改一棵树。**绝不标可重试。**
///
/// **只看消息的第一行。**ccnm 的 fixture 自己写着「第一行之后是给人的排查
/// 指引，措辞会变」：busy 那条后面跟着三行"去哪儿找持有者"，里面也带着
/// `held`、`guard` 这些词。在整段 stderr 上做包含匹配，ccnm 哪天改一句指引，
/// 一个 busy 就会被读成 unknown。
///
/// 认不出来按「连接断了、可以重试」走——那是原来的行为。但 unknown 的关键词
/// 优先匹配：把 unknown 说成可重试才是危险的那一边。
fn classify_startup_failure(stderr: &str) -> (&'static str, &'static str, bool) {
    let line = guard_message_line(stderr);
    if line.contains("state is unknown")
        || line.contains("state is incomplete or unknown")
        || line.contains("left held")
        || line.contains("refusing to transfer write authority")
    {
        return ("REMOTE_WRITE_LOCK_UNKNOWN", "runtime", false);
    }
    if line.contains("write guard is busy") {
        return ("REMOTE_WRITE_LOCK_BUSY", "runtime", true);
    }
    ("REMOTE_BRIDGE_CLOSED", "runtime", true)
}

/// ccnm 启动失败的 stderr 里，真正表示"哪一种失败"的那一行。
///
/// 形状是固定的（协议 11.2）：第一行是 `CCNM_E_*:` 这个名字，第二行是消息，
/// 再往后是给人看的排查步骤。所以取的是**跳过错误码名之后的第一行非空内容**。
fn guard_message_line(stderr: &str) -> String {
    stderr
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        // `CCNM_E_POLICY:` 这类名字本身不带信息量，跳过去看下一行。
        .find(|line| !(line.starts_with("CCNM_E_") && line.ends_with(':')))
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// coding 会话调用失败。
fn coding_failure(tool_name: &str, member: &CcnmMember, error: CodingError) -> Value {
    let tool = tool_name;
    match error {
        // 握手失败时还没有发工具调用，不能把它报成写操作结果未知。
        CodingError::Peer(error) if tool == remote_tools::CODING_BEGIN => {
            remote_failure(tool, member, error)
        }
        CodingError::WriterBusy => tool_err(WorkspaceError::ToolDetails {
            code: "REMOTE_WRITE_LOCK_BUSY",
            message: format!("{tool} on {}: {error}", member.name),
            category: "runtime",
            retryable: true,
            details: json!({ "workspace": remote_ref(member), "reason": "writer_busy" }),
        }),
        CodingError::NoSuchSession => tool_err(WorkspaceError::ToolDetails {
            code: "REMOTE_CODING_HANDLE_UNKNOWN",
            message: format!("{tool} on {}: {error}", member.name),
            category: "validation",
            retryable: false,
            details: json!({ "workspace": remote_ref(member) }),
        }),
        // 同一个会话上还有调用在跑。这个可以重试——等前一个完事就行，
        // 跟"远端做没做不知道"完全是两回事。
        CodingError::Busy => tool_err(WorkspaceError::ToolDetails {
            code: "REMOTE_CODING_BUSY",
            message: format!("{tool} on {}: {error}", member.name),
            category: "runtime",
            retryable: true,
            details: json!({ "workspace": remote_ref(member) }),
        }),
        CodingError::SessionEnded => tool_err(WorkspaceError::ToolDetails {
            code: "REMOTE_CODING_SESSION_ENDED",
            message: format!("{tool} on {}: {error}", member.name),
            category: "runtime",
            // 可重试，但重试的是「重新 begin」，不是「再发一次这条」。
            retryable: false,
            details: json!({
                "workspace": remote_ref(member),
                "next": "remote_coding_begin"
            }),
        }),
        // 写操作断在半路：**远端做没做，这边不知道**。不标可重试——
        // 重发一次 apply_patch 或 exec_command 可能是第二次执行
        // （RFC-0002 5.4 / 验收项 H07）。
        // 远端没这个工具 / 不收这个参数：调用根本没发出去，远端什么都没做。
        // 绝不能报成 outcome unknown——那会让人去远端翻有没有半截的改动。
        CodingError::Peer(PeerError::Unsupported {
            tool,
            argument,
            remote,
        }) => remote_failure(
            tool_name,
            member,
            PeerError::Unsupported {
                tool,
                argument,
                remote,
            },
        ),
        CodingError::Peer(peer) => {
            let unknown = matches!(
                peer,
                PeerError::Timeout { .. } | PeerError::Closed { .. } | PeerError::Write(_)
            );
            if unknown {
                tool_err(WorkspaceError::ToolDetails {
                    code: "REMOTE_OUTCOME_UNKNOWN",
                    message: format!(
                        "{tool} on {} lost the connection mid-call, so whether the remote machine did it is unknown: {peer}. The coding session went with the connection, and so did anything it had running in the background there. Check the remote workspace before trying again; do not just resend.",
                        member.name
                    ),
                    category: "runtime",
                    retryable: false,
                    details: json!({
                        "workspace": remote_ref(member),
                        "outcome": "unknown",
                        "next": "remote_coding_begin, then look at the workspace"
                    }),
                })
            } else {
                remote_failure(tool, member, peer)
            }
        }
    }
}

/// 在远端结果上标一句「谁答的、什么模式」。
///
/// 放 `_meta` 不放 `structuredContent`：那是 ccnm 的契约，往里塞字段会跟
/// 它自己的键撞（验收项 H04 要求原样保留）。
fn tag_remote(mut result: Value, member: &CcnmMember, mode: Mode) -> Value {
    if let Some(object) = result.as_object_mut() {
        object.insert(
            "_meta".into(),
            json!({ "gld/workspace": remote_ref(member), "gld/mode": mode.as_str() }),
        );
    }
    result
}

/// 在结果里注明是哪个工作区答的。
///
/// 单独用 `hub_workspace` 这个键：`server_info`、`check_exec_environment` 的结果里
/// 已经有一个表示根目录路径的 `workspace`，覆盖掉就丢了信息。
fn tag_workspace(mut structured: Value, member: &WorkspaceProfile) -> Value {
    if let Some(object) = structured.as_object_mut() {
        object.insert("hub_workspace".into(), local_ref(member));
    }
    structured
}

fn plain_result(structured: Value) -> Value {
    wrap_mcp_tool_result("", &json!({}), structured)
}

fn require_workspace(schema: &mut Value) {
    let Some(object) = schema.as_object_mut() else {
        return;
    };
    let properties = object.entry("properties").or_insert_with(|| json!({}));
    if let Some(properties) = properties.as_object_mut() {
        properties.insert("workspace".into(), workspace_property());
    }
    let required = object.entry("required").or_insert_with(|| json!([]));
    if let Some(required) = required.as_array_mut() {
        required.insert(0, json!("workspace"));
    }
}

fn workspace_property() -> Value {
    json!({
        "type": "string",
        "minLength": 1,
        "description": "Target project id/name from list_workspaces or exact managed workspace ID from work_session. Required on every workspace call; the hub keeps no current workspace."
    })
}

fn list_workspaces_definition() -> Value {
    json!({
        "name": LIST_WORKSPACES,
        "title": "List workspaces",
        "description": "List the workspaces reachable through this hub. Pass one of their ids or names as `workspace` on every other tool call.",
        "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
        "annotations": {
            "title": "List workspaces",
            "readOnlyHint": true,
            "destructiveHint": false,
            "idempotentHint": true,
            "openWorldHint": false
        }
    })
}

fn workspace_context_definition() -> Value {
    let mut schema = json!({ "type": "object", "properties": {}, "additionalProperties": false });
    require_workspace(&mut schema);
    json!({
        "name": WORKSPACE_CONTEXT,
        "title": "Workspace context",
        "description": "Load one workspace's agent instructions, skills, selected history context, planning mode and available tools. Call it before working in a workspace for the first time; its instructions apply to that workspace only.",
        "inputSchema": schema,
        "annotations": {
            "title": "Workspace context",
            "readOnlyHint": true,
            "destructiveHint": false,
            "idempotentHint": true,
            "openWorldHint": false
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::{AccessStore, GrantCreation, IssuedAccess};
    use crate::planning::PlanningMode;
    use gld_policy::{
        CredentialKind, Grant, GrantPermissions, GrantStatus, McpSubject, ProjectScope,
        ServiceCapabilities,
    };

    mod access_scope;
    mod node_bridge;
    mod routing;

    struct Fixture {
        _dirs: Vec<tempfile::TempDir>,
        hub: Hub,
        api: WorkspaceProfile,
        web: WorkspaceProfile,
        outsider: WorkspaceProfile,
    }

    fn workspace(name: &str, files: &[(&str, &str)]) -> (tempfile::TempDir, WorkspaceProfile) {
        let dir = tempfile::tempdir().expect("workspace dir");
        for (path, content) in files {
            std::fs::write(dir.path().join(path), content).expect("fixture file");
        }
        let root = dir.path().canonicalize().expect("canonical root");
        let profile = WorkspaceProfile::new(root.display().to_string(), Some(name.into()));
        (dir, profile)
    }

    /// 宿主和执行代对这条请求的归属看法不一致时不执行，免得同一个目录有两代在写。
    #[test]
    fn a_routed_call_only_runs_when_both_sides_agree_on_the_owner() {
        let f = fixture();
        let body = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "read_file", "arguments": { "workspace": "api", "path": "only-api.txt" } }
        });
        let auth = caller();
        let right = f.hub.execution_route(&auth, &body);
        assert!(matches!(right, ExecutionRoute::Owned(_)), "{right:?}");
        let (reply, _) = f.hub.handle_routed(&auth, &body, &right);
        assert!(reply.to_string().contains("api secret"), "{reply}");

        for wrong in [
            ExecutionRoute::Unbound,
            ExecutionRoute::Owned("/somewhere/else".into()),
        ] {
            let (reply, routed) = f.hub.handle_routed(&auth, &body, &wrong);
            let text = reply.to_string();
            assert!(text.contains("WORKSPACE_ROUTE_CHANGED"), "{text}");
            assert!(!text.contains("api secret"), "{text}");
            assert!(routed.is_none(), "没执行就不该记在成员头上");
        }
    }

    /// 编出来的 work_session id 不进路由表，否则谁都能把它撑大、让旧代永远退不了。
    #[test]
    fn a_made_up_managed_id_is_not_an_owned_workspace() {
        let f = fixture();
        let body = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "read_file", "arguments": {
                "workspace": format!("work-{}", "a".repeat(32)), "path": "x"
            } }
        });
        assert_eq!(
            f.hub.execution_route(&caller(), &body),
            ExecutionRoute::Unbound
        );
    }

    /// 两个成员 api / web，外加一个登记了但没加进 hub 的 outsider。
    fn fixture() -> Fixture {
        crate::home::isolate_for_tests();
        let (api_dir, api) = workspace("api", &[("only-api.txt", "api secret\n")]);
        let (web_dir, web) = workspace("web", &[("only-web.txt", "web page\n")]);
        let (outsider_dir, outsider) = workspace("outsider", &[]);
        let mut settings = AppSettings::default();
        settings.hub.members = vec![api.id.clone(), web.id.clone()];
        let config = settings.hub.clone();
        let hub = Hub::fixed(
            &config,
            Fixed {
                profiles: vec![api.clone(), web.clone(), outsider.clone()],
                remotes: Vec::new(),
                settings,
            },
        );
        Fixture {
            _dirs: vec![api_dir, web_dir, outsider_dir],
            hub,
            api,
            web,
            outsider,
        }
    }

    fn service_client(subject: McpSubject) -> AuthContext {
        let kind = if matches!(&subject, McpSubject::OAuth { .. }) {
            CredentialKind::OAuth
        } else {
            CredentialKind::Token
        };
        AuthContext::verified_mcp(
            HUB_SCOPE,
            Grant {
                id: "service-test".into(),
                name: "Explicit service test".into(),
                scope: ProjectScope::AllProjects,
                permissions: GrantPermissions {
                    write: true,
                    service: ServiceCapabilities {
                        user_prompts: true,
                        machine_mcp: true,
                        managed_workspaces: true,
                    },
                },
                status: GrantStatus::Active,
            },
            kind,
            subject,
        )
        .unwrap()
    }

    fn caller() -> AuthContext {
        service_client(McpSubject::Token)
    }

    fn oauth_client(id: &str) -> AuthContext {
        service_client(McpSubject::OAuth {
            client_id: id.into(),
        })
    }

    fn operator_call(hub: &Hub, tool: &str, arguments: Value) -> Value {
        call_as(hub, &AuthContext::local_operator(), tool, arguments)
    }

    fn operator_raw_call(hub: &Hub, tool: &str, arguments: Value) -> Value {
        let (response, _) = hub.handle_request(
            &AuthContext::local_operator(),
            &json!({
                "jsonrpc":"2.0", "id":1, "method":"tools/call",
                "params":{"name":tool,"arguments":arguments}
            }),
        );
        response["result"].clone()
    }

    fn call(hub: &Hub, tool: &str, arguments: Value) -> Value {
        call_as(hub, &caller(), tool, arguments)
    }

    /// 同上，但指定是谁在调。
    fn call_as(hub: &Hub, auth: &AuthContext, tool: &str, arguments: Value) -> Value {
        let (response, _) = hub.handle_request(
            auth,
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": tool, "arguments": arguments }
            }),
        );
        response["result"]["structuredContent"].clone()
    }

    /// 整个 MCP result，不只是 structuredContent——远端调用要看 content/isError。
    fn raw_call(hub: &Hub, tool: &str, arguments: Value) -> Value {
        let (response, _) = hub.handle_request(
            &caller(),
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": tool, "arguments": arguments }
            }),
        );
        response["result"].clone()
    }

    fn update_fixed(hub: &Hub, change: impl FnOnce(&mut Vec<WorkspaceProfile>, &mut AppSettings)) {
        let Members::Fixed(fixed) = &hub.members else {
            unreachable!("tests use fixed members")
        };
        let mut guard = fixed.lock().expect("fixed members");
        let fixed = &mut *guard;
        change(&mut fixed.profiles, &mut fixed.settings);
    }

    #[test]
    fn public_base_url_follows_the_gateway_only_when_it_is_enabled() {
        let mut settings = AppSettings::default();
        settings.hub.public_url = "https://hub.example.com/".into();
        assert_eq!(public_base_url(&settings), "https://hub.example.com");

        settings.hub.use_global_gateway = true;
        settings.global_gateway.public_url = "https://gw.example.com".into();
        // 入口没启用：走它也没用，退回手动地址。
        assert_eq!(public_base_url(&settings), "https://hub.example.com");

        settings.global_gateway.enabled = true;
        assert_eq!(public_base_url(&settings), "https://gw.example.com/hub");
    }

    /// 服务自己的隧道优先于老路子（全局入口、手填地址）。临时地址推不出来，
    /// 是空的——跑着的时候以运行时拿到的为准。
    #[test]
    fn the_services_own_tunnel_decides_the_public_address() {
        let mut settings = AppSettings::default();
        settings.hub.public_url = "https://fixed.example.com".into();
        settings.hub.use_global_gateway = true;
        settings.global_gateway.enabled = true;
        settings.global_gateway.public_url = "https://gw.example.com".into();

        settings.hub.tunnel_type = "cloudflare".into();
        settings.hub.cloudflare_mode = "quick".into();
        assert_eq!(public_base_url(&settings), "");

        settings.hub.cloudflare_mode = "named".into();
        assert_eq!(public_base_url(&settings), "https://fixed.example.com");

        settings.hub.tunnel_type = "frp".into();
        settings.hub.frp_profile_id = "p1".into();
        settings.hub.frp_subdomain = "mcp".into();
        settings.frp_profiles.push(crate::settings::FrpProfile {
            id: "p1".into(),
            name: "公司".into(),
            server: "frp.example.com".into(),
            server_port: 7000,
        });
        assert_eq!(public_base_url(&settings), "https://mcp.frp.example.com");
    }

    #[test]
    fn every_workspace_tool_requires_the_workspace_argument() {
        let fixture = fixture();
        let tools = fixture.hub.list_tools();
        let names: Vec<&str> = tools
            .iter()
            .filter_map(|tool| tool["name"].as_str())
            .collect();

        assert!(names.contains(&LIST_WORKSPACES));
        assert!(names.contains(&"read_file"));
        // 改服务端共享状态的工具不进 hub，见模块说明第 1 条。
        assert!(!names.contains(&"set_default_cwd"));
        assert!(!names.contains(&"get_default_cwd"));
        for tool in &tools {
            if tool["name"] == LIST_WORKSPACES {
                continue;
            }
            let required = tool["inputSchema"]["required"]
                .as_array()
                .unwrap_or_else(|| panic!("{} 没有 required", tool["name"]));
            assert!(
                required.contains(&json!("workspace")),
                "{} 没把 workspace 设成必填",
                tool["name"]
            );
        }
    }

    /// 客户端拿到的工具表 = 注册表那一档，去掉 hub 隐藏的、每个加上 workspace，
    /// 逐个工具、逐个参数对得上；server_info 报的指纹就是这一份（审查 D04）。
    ///
    /// 审查时客户端看不到 check_command 等四个工具和几个参数，查下来服务端每一层
    /// 都给了——是客户端缓存了旧表。这条把"服务端确实给了"钉住，再出现同样的
    /// 现象，先怀疑客户端。
    #[test]
    fn the_served_tool_list_matches_the_registry_and_server_info_reports_it() {
        let fixture = fixture();
        let served = fixture.hub.list_tools();
        let params = |tool: &Value| {
            let mut names: Vec<String> = tool["inputSchema"]["properties"]
                .as_object()
                .map(|properties| properties.keys().cloned().collect())
                .unwrap_or_default();
            names.sort();
            names
        };
        for tool in list_tools_for_profile(&fixture.hub.tool_profile) {
            let name = tool["name"].as_str().expect("name");
            let offered = served.iter().find(|offered| offered["name"] == name);
            if HIDDEN_TOOLS.contains(&name) {
                assert!(offered.is_none(), "{name} 应该被 hub 隐藏");
                continue;
            }
            let offered = offered.unwrap_or_else(|| panic!("hub 没给 {name}"));
            let mut expected = params(&tool);
            expected.push("workspace".into());
            expected.sort();
            assert_eq!(params(offered), expected, "{name} 的参数和注册表对不上");
        }

        let digest = crate::tools::registry::surface_digest(&served);
        for (tool, param) in [
            ("check_command", "cmd"),
            ("list_skills", "workspace"),
            ("get_skill", "name"),
            ("read_notebook", "path"),
            ("read_file", "start_byte"),
            ("apply_patch", "expected_versions"),
            ("apply_patch", "notebook_edits"),
            ("exec_command", "argv"),
            ("exec_command", "stdin_mode"),
        ] {
            let listed = digest["tools"][tool]
                .as_array()
                .unwrap_or_else(|| panic!("服务端没给 {tool}"));
            assert!(listed.contains(&json!(param)), "{tool} 没有 {param}");
        }

        let info = call(&fixture.hub, "server_info", json!({ "workspace": "api" }));
        assert_eq!(info["ok"], true, "{info}");
        assert_eq!(
            info["connection"]["tools_fingerprint"], digest["tools_fingerprint"],
            "{info}"
        );
        assert_eq!(info["connection"]["tool_count"], served.len());
        assert!(info.get("build_commit").is_some(), "{info}");
    }

    /// 没带 workspace 就拒绝，并把能选的列出来——模型按报错重试一次就能对。
    /// 绝不能退回到"上一次用的那个"或"第一个成员"。
    #[test]
    fn a_call_without_workspace_is_refused_instead_of_guessing() {
        let fixture = fixture();
        let first = call(
            &fixture.hub,
            "read_file",
            json!({ "workspace": "api", "path": "only-api.txt" }),
        );
        assert_eq!(first["ok"], true, "{first}");

        let refused = call(&fixture.hub, "read_file", json!({ "path": "only-api.txt" }));

        assert_eq!(refused["error"]["code"], "WORKSPACE_REQUIRED", "{refused}");
        let available = refused["error"]["details"]["available"].to_string();
        assert!(
            available.contains("api") && available.contains("web"),
            "{available}"
        );
    }

    #[test]
    fn paths_resolve_inside_the_selected_workspace_only() {
        let fixture = fixture();

        let own = call(
            &fixture.hub,
            "read_file",
            json!({ "workspace": "api", "path": "only-api.txt" }),
        );
        assert_eq!(own["ok"], true, "{own}");
        assert_eq!(own["hub_workspace"]["id"], fixture.api.id.as_str());

        let other = call(
            &fixture.hub,
            "read_file",
            json!({ "workspace": "web", "path": "only-api.txt" }),
        );
        assert_eq!(other["ok"], false, "web 读到了 api 的文件：{other}");

        // 拿 api 的绝对路径从 web 读：默认 confine-reads 挡住。
        let absolute = format!("{}/only-api.txt", fixture.api.path);
        let escaped = call(
            &fixture.hub,
            "read_file",
            json!({ "workspace": "web", "path": absolute }),
        );
        assert_eq!(escaped["ok"], false, "{escaped}");
    }

    /// 不在 hub 里的工作区和根本不存在的，模型看到的要一模一样，
    /// 候选列表里也不能出现它的名字。
    #[test]
    fn a_workspace_outside_the_hub_looks_the_same_as_a_missing_one() {
        let fixture = fixture();

        let outsider = call(
            &fixture.hub,
            "list_dir",
            json!({ "workspace": fixture.outsider.id, "path": "." }),
        );
        let missing = call(
            &fixture.hub,
            "list_dir",
            json!({ "workspace": "no-such-workspace", "path": "." }),
        );

        assert_eq!(outsider["error"]["code"], "WORKSPACE_NOT_IN_HUB");
        assert_eq!(outsider["error"]["code"], missing["error"]["code"]);
        assert!(!outsider.to_string().contains("outsider"), "{outsider}");
        assert!(!missing.to_string().contains("outsider"), "{missing}");
        let listed = call(&fixture.hub, LIST_WORKSPACES, json!({}));
        assert_eq!(listed["count"], 2, "{listed}");
        assert!(!listed.to_string().contains("outsider"), "{listed}");
    }

    #[test]
    fn a_command_session_cannot_be_read_from_another_workspace() {
        let fixture = fixture();
        let started = call(
            &fixture.hub,
            "exec_command",
            json!({
                "workspace": "api",
                "cmd": "python3 -c \"import time; time.sleep(5)\"",
                "yield_time_ms": 0,
                "timeout_ms": 10_000
            }),
        );
        assert_eq!(started["ok"], true, "{started}");
        let output_ref = started["output_refs"]["stdout"]
            .as_str()
            .unwrap_or_else(|| panic!("没有 output_ref：{started}"))
            .to_string();
        let session_id = started["session_id"]
            .as_str()
            .expect("session id")
            .to_string();

        let from_web = call(
            &fixture.hub,
            "read_output",
            json!({ "workspace": "web", "output_ref": output_ref }),
        );
        assert_eq!(from_web["error"]["code"], "SESSION_NOT_FOUND", "{from_web}");

        let from_api = call(
            &fixture.hub,
            "read_output",
            json!({ "workspace": "api", "output_ref": output_ref }),
        );
        assert_eq!(from_api["ok"], true, "{from_api}");

        let killed = call(
            &fixture.hub,
            "kill_session",
            json!({ "workspace": "api", "session_id": session_id }),
        );
        assert_eq!(killed["ok"], true, "{killed}");
    }

    /// 同一个工作区上，另一个客户端拿着你的 `session_id` 什么也读不到。
    ///
    /// hub 是所有对话、所有客户端共用的一条连接，成员上下文也是按成员 id 缓存
    /// 的。会话表要是挂在上下文上，这里两个客户端看到的就是同一张表——B 拿到
    /// A 的 `session_id`（它就在 A 的工具返回里，模型之间转述一句就有了）就能
    /// 读 A 的命令输出。所以会话按目录 + 主体分表，这条钉的就是那件事。
    #[test]
    fn one_client_cannot_read_another_clients_command_session() {
        let fixture = fixture();
        let (alpha, beta) = (oauth_client("alpha"), oauth_client("beta"));

        let started = call_as(
            &fixture.hub,
            &alpha,
            "exec_command",
            json!({
                "workspace": "api",
                "cmd": "python3 -c \"import time; time.sleep(5)\"",
                "yield_time_ms": 0,
                "timeout_ms": 10_000
            }),
        );
        assert_eq!(started["ok"], true, "{started}");
        let output_ref = started["output_refs"]["stdout"]
            .as_str()
            .unwrap_or_else(|| panic!("没有 output_ref：{started}"))
            .to_string();
        let session_id = started["session_id"]
            .as_str()
            .expect("session id")
            .to_string();

        let stolen = call_as(
            &fixture.hub,
            &beta,
            "read_output",
            json!({ "workspace": "api", "output_ref": output_ref }),
        );
        // 报的是"查无此 id"而不是"不许读"：另一个客户端连"这条会话存在"
        // 都不该知道。
        assert_eq!(stolen["error"]["code"], "SESSION_NOT_FOUND", "{stolen}");

        let stolen_kill = call_as(
            &fixture.hub,
            &beta,
            "kill_session",
            json!({ "workspace": "api", "session_id": session_id }),
        );
        assert_eq!(
            stolen_kill["error"]["code"], "SESSION_NOT_FOUND",
            "别人的命令被停掉了：{stolen_kill}"
        );

        let mine = call_as(
            &fixture.hub,
            &alpha,
            "read_output",
            json!({ "workspace": "api", "output_ref": output_ref }),
        );
        assert_eq!(mine["ok"], true, "自己的会话读不到了：{mine}");

        let killed = call_as(
            &fixture.hub,
            &alpha,
            "kill_session",
            json!({ "workspace": "api", "session_id": session_id }),
        );
        assert_eq!(killed["ok"], true, "{killed}");
    }

    /// `command-policy=all`：不在白名单的命令照跑，回包注明绕过了哪道关；删 `.git` 照样拦；
    /// AI 从连上、列项目、进项目三处都能读到风险提示，好转告用户（审查 §60）。别的项目不受影响。
    #[cfg(unix)]
    #[test]
    fn allowing_all_commands_runs_them_and_tells_the_ai_everywhere() {
        let fixture = fixture();
        let run = |argv: Value| {
            call(
                &fixture.hub,
                "exec_command",
                json!({ "workspace": "api", "argv": argv, "yield_time_ms": 30_000 }),
            )
        };
        let refused = run(json!(["sh", "-c", "echo ran"]));
        assert_eq!(refused["ok"], false, "默认关卡下 sh 不在白名单：{refused}");

        let api_id = fixture.api.id.clone();
        update_fixed(&fixture.hub, |profiles, _| {
            for profile in profiles.iter_mut().filter(|p| p.id == api_id) {
                profile.runtime.command_policy = "all".into();
            }
        });
        let ran = run(json!(["sh", "-c", "echo ran"]));
        assert_eq!(ran["ok"], true, "{ran}");
        assert_eq!(
            ran["policy_bypassed"]["rule"], "command_not_allowlisted",
            "{ran}"
        );
        assert!(ran["policy_bypassed"]["note"]
            .as_str()
            .unwrap_or("")
            .contains("Tell the user"));
        let plain = run(json!(["python3", "-c", "print(1)"]));
        assert_eq!(plain["ok"], true, "{plain}");
        assert!(
            plain.get("policy_bypassed").is_none(),
            "默认也放行的不用提：{plain}"
        );
        let git = run(json!(["rm", "-rf", ".git"]));
        assert_eq!(git["ok"], false, "删 .git 照样拦：{git}");

        let listed = call(&fixture.hub, LIST_WORKSPACES, json!({}));
        let workspaces = listed["workspaces"].as_array().expect("workspaces");
        let entry = |name: &str| {
            workspaces
                .iter()
                .find(|w| w["name"] == name)
                .cloned()
                .expect("项目")
        };
        assert_eq!(entry("api")["command_policy"], "all", "{listed}");
        assert!(entry("api")["risk"].as_str().is_some(), "{listed}");
        assert!(entry("web").get("risk").is_none(), "{listed}");

        let api = call(
            &fixture.hub,
            WORKSPACE_CONTEXT,
            json!({ "workspace": "api" }),
        );
        assert_eq!(api["command_policy"], "all", "{api}");
        assert!(api["risk"]
            .as_str()
            .unwrap_or("")
            .contains("tell the user this is on"));
        let web = call(
            &fixture.hub,
            WORKSPACE_CONTEXT,
            json!({ "workspace": "web" }),
        );
        assert_eq!(web["command_policy"], "guarded", "{web}");
        assert!(web.get("risk").is_none(), "{web}");

        let (initialized, _) = fixture.hub.handle_request(
            &caller(),
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize" }),
        );
        let text = initialized["result"]["instructions"]
            .as_str()
            .expect("instructions");
        let api_line = text
            .lines()
            .find(|line| line.starts_with("- api "))
            .unwrap_or_default();
        assert!(api_line.contains("command-policy=all"), "{text}");
        let web_line = text
            .lines()
            .find(|line| line.starts_with("- web "))
            .unwrap_or_default();
        assert!(!web_line.contains("command-policy"), "{text}");
    }

    /// 配置一变，hub 就按新配置重建成员上下文。正在跑的命令不该被这件事顺手
    /// 杀掉，`session_id` 也得还认。
    ///
    /// 以前是杀的，理由是"会话表跟着旧上下文一起没了，不收就是孤儿进程"。
    /// 现在表归目录 + 主体所有，那个理由不成立了，而代价一直都在：改一行全局
    /// AI 说明就会重建上下文，正在跑的 `npm run dev` 跟着被杀。
    #[test]
    fn rebuilding_a_member_context_keeps_its_running_commands() {
        let fixture = fixture();
        let started = call(
            &fixture.hub,
            "exec_command",
            json!({
                "workspace": "api",
                "cmd": "python3 -c \"import time; time.sleep(5)\"",
                "yield_time_ms": 0,
                "timeout_ms": 10_000
            }),
        );
        assert_eq!(started["ok"], true, "{started}");
        let output_ref = started["output_refs"]["stdout"]
            .as_str()
            .unwrap_or_else(|| panic!("没有 output_ref：{started}"))
            .to_string();
        let session_id = started["session_id"]
            .as_str()
            .expect("session id")
            .to_string();
        let before = fixture
            .hub
            .contexts
            .lock()
            .expect("contexts")
            .get(&fixture.api.id)
            .map(|cached| Arc::as_ptr(&cached.context))
            .expect("api 的上下文");

        // 指纹里有全局 AI 说明，改它就会让下一次调用重建上下文。
        update_fixed(&fixture.hub, |_, settings| {
            settings.global_ai_instructions = "改了一行说明".into();
        });
        let after_change = call(
            &fixture.hub,
            "read_output",
            json!({ "workspace": "api", "output_ref": output_ref }),
        );
        assert_eq!(
            after_change["ok"], true,
            "重建上下文把正在跑的命令连输出一起弄没了：{after_change}"
        );
        let after = fixture
            .hub
            .contexts
            .lock()
            .expect("contexts")
            .get(&fixture.api.id)
            .map(|cached| Arc::as_ptr(&cached.context))
            .expect("api 的上下文");
        assert_ne!(
            before, after,
            "上下文根本没重建，这条测试没测到它该测的东西"
        );

        let killed = call(
            &fixture.hub,
            "kill_session",
            json!({ "workspace": "api", "session_id": session_id }),
        );
        assert_eq!(killed["ok"], true, "{killed}");
    }

    /// hub 的工具集是 compact（能写），成员 web 自己是 read-only：经 hub 也写不了。
    #[test]
    fn the_hub_never_widens_a_member_tool_profile() {
        let fixture = fixture();
        let web_id = fixture.web.id.clone();
        update_fixed(&fixture.hub, |profiles, _| {
            let web = profiles.iter_mut().find(|p| p.id == web_id).expect("web");
            web.runtime.tool_profile = "read-only".into();
        });

        let blocked = call(
            &fixture.hub,
            "exec_command",
            json!({ "workspace": "web", "cmd": "git --version" }),
        );
        assert_eq!(
            blocked["error"]["code"], "TOOL_NOT_ALLOWED_IN_WORKSPACE",
            "{blocked}"
        );

        let allowed = call(
            &fixture.hub,
            "exec_command",
            json!({ "workspace": "api", "cmd": "git --version" }),
        );
        assert_eq!(allowed["ok"], true, "{allowed}");
    }

    #[test]
    fn planning_mode_only_gates_its_own_workspace() {
        let fixture = fixture();
        PlanningService::new(std::path::Path::new(&fixture.api.path))
            .set_mode(PlanningMode::Plan)
            .expect("plan mode");
        let patch =
            |file: &str| format!("*** Begin Patch\n*** Add File: {file}\n+hello\n*** End Patch\n");

        let in_api = call(
            &fixture.hub,
            "apply_patch",
            json!({ "workspace": "api", "patch": patch("new-in-api.txt") }),
        );
        assert_eq!(in_api["error"]["code"], "PLAN_MODE_READ_ONLY", "{in_api}");

        let in_web = call(
            &fixture.hub,
            "apply_patch",
            json!({ "workspace": "web", "patch": patch("new-in-web.txt") }),
        );
        assert_eq!(in_web["ok"], true, "{in_web}");
        assert!(std::path::Path::new(&fixture.web.path)
            .join("new-in-web.txt")
            .exists());
        assert!(!std::path::Path::new(&fixture.api.path)
            .join("new-in-web.txt")
            .exists());
    }

    #[test]
    fn workspace_context_carries_only_that_workspace_instructions() {
        let fixture = fixture();
        let (api_id, web_id) = (fixture.api.id.clone(), fixture.web.id.clone());
        update_fixed(&fixture.hub, |profiles, _| {
            for profile in profiles.iter_mut() {
                if profile.id == api_id {
                    profile.runtime.ai_instructions = "rule-for-api".into();
                } else if profile.id == web_id {
                    profile.runtime.ai_instructions = "rule-for-web".into();
                }
            }
        });

        let api = call(
            &fixture.hub,
            WORKSPACE_CONTEXT,
            json!({ "workspace": "api" }),
        );

        let instructions = api["instructions"].as_str().expect("instructions");
        assert!(instructions.contains("rule-for-api"), "{api}");
        assert!(!api.to_string().contains("rule-for-web"), "{api}");

        let (initialized, _) = fixture.hub.handle_request(
            &caller(),
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize" }),
        );
        let text = initialized["result"]["instructions"]
            .as_str()
            .expect("instructions");
        assert!(
            !text.contains("rule-for-api") && !text.contains("rule-for-web"),
            "{text}"
        );
        assert!(text.contains("api") && text.contains("web"), "{text}");
    }

    /// 收紧成员配置必须下一次调用就生效；没变就复用，否则每次调用都丢 exec 会话。
    #[test]
    fn member_config_changes_rebuild_its_context_and_nothing_else() {
        let fixture = fixture();
        let (members, settings) = fixture.hub.snapshot().expect("snapshot");
        let local = |index: usize| match &members[index] {
            Member::Local(profile) => profile,
            Member::Remote(_) | Member::Native(_) => unreachable!("这个 fixture 里都是本地成员"),
        };
        let api = local(0);
        let web = local(1);
        let api_before = fixture.hub.context_for(api, &settings).expect("api");
        let web_before = fixture.hub.context_for(web, &settings).expect("web");
        assert!(Arc::ptr_eq(
            &api_before,
            &fixture.hub.context_for(api, &settings).expect("api again")
        ));

        let mut tightened = api.clone();
        tightened.runtime.allowed_commands = "only:git".into();
        let api_after = fixture
            .hub
            .context_for(&tightened, &settings)
            .expect("api after");
        assert!(!Arc::ptr_eq(&api_before, &api_after), "改了白名单却没重建");
        assert!(Arc::ptr_eq(
            &web_before,
            &fixture.hub.context_for(web, &settings).expect("web again")
        ));

        let mut global = settings.clone();
        global.global_ai_instructions = "new global rule".into();
        let web_after = fixture.hub.context_for(web, &global).expect("web after");
        assert!(
            !Arc::ptr_eq(&web_before, &web_after),
            "改了全局说明却没重建"
        );
    }

    #[test]
    fn removing_a_member_cuts_access_on_the_next_call() {
        let fixture = fixture();
        let before = call(
            &fixture.hub,
            "read_file",
            json!({ "workspace": "web", "path": "only-web.txt" }),
        );
        assert_eq!(before["ok"], true, "{before}");

        let web_id = fixture.web.id.clone();
        update_fixed(&fixture.hub, |_, settings| {
            settings.hub.members.retain(|id| id != &web_id);
        });

        let after = call(
            &fixture.hub,
            "read_file",
            json!({ "workspace": "web", "path": "only-web.txt" }),
        );
        assert_eq!(after["error"]["code"], "WORKSPACE_NOT_IN_HUB", "{after}");
        assert!(!fixture
            .hub
            .contexts
            .lock()
            .expect("contexts")
            .contains_key(&fixture.web.id));
    }

    // ---- 远端成员 ----

    /// 合成的远端 ccnm：握手照答，工具调用把收到的东西原样记下来。
    ///
    /// 整套远端测试都不起子进程、不碰 SSH——验收项 H1 要的就是「用合成 stdio
    /// peer 验证」。
    #[derive(Clone)]
    struct RemoteSpy {
        /// 每次 `tools/call` 收到的 params，用来验参数白名单真的生效了。
        calls: Arc<Mutex<Vec<Value>>>,
        opens: Arc<Mutex<usize>>,
        coding_opens: Arc<Mutex<usize>>,
        closes: Arc<Mutex<usize>>,
        /// 让远端工具自己说「这次没成」，验 `isError` 不被外层吞掉。
        tool_fails: bool,
        /// 连 bridge 都起不来，验错误分类。
        cannot_start: bool,
        /// 工具调用一律不回，验"断在半路"。
        black_hole: bool,
        /// 最多允许开几条 coding 连接，之后一律报远端写锁被占着。
        /// `usize::MAX` = 不限制。
        coding_opens_allowed: usize,
        /// 每次工具调用先睡这么久，用来制造"上一个还在跑"。
        call_delay_ms: u64,
        /// 这个远端报自己有哪些工具（gld 握手后问一次）。默认是和白名单
        /// 同代的那份；装老版本 ccnm 时把它删几项。
        offers: Arc<Mutex<Vec<Value>>>,
        /// 工具调用的结果。默认是一段文本；验图片透传时换成带 image 块的。
        tool_result: Arc<Mutex<Option<Value>>>,
    }

    impl RemoteSpy {
        fn new() -> Self {
            RemoteSpy {
                calls: Arc::new(Mutex::new(Vec::new())),
                opens: Arc::new(Mutex::new(0)),
                coding_opens: Arc::new(Mutex::new(0)),
                closes: Arc::new(Mutex::new(0)),
                tool_fails: false,
                cannot_start: false,
                black_hole: false,
                coding_opens_allowed: usize::MAX,
                call_delay_ms: 0,
                offers: Arc::new(Mutex::new(crate::bridge::tools::offered_by_current_ccnm())),
                tool_result: Arc::new(Mutex::new(None)),
            }
        }

        /// 装一个老版本的远端：这些工具它没有。
        fn without_tools(self, missing: &[&str]) -> Self {
            {
                let mut offers = self.offers.lock().expect("offers");
                offers.retain(|tool| !missing.contains(&tool["name"].as_str().unwrap_or_default()));
            }
            self
        }

        /// 装一个老版本的远端：这个工具它不收这个参数。
        fn without_argument(self, tool: &str, argument: &str) -> Self {
            {
                let mut offers = self.offers.lock().expect("offers");
                for offered in offers.iter_mut() {
                    if offered["name"] == json!(tool) {
                        offered["inputSchema"]["properties"]
                            .as_object_mut()
                            .expect("properties")
                            .remove(argument);
                    }
                }
            }
            self
        }

        /// 远端这次回什么（验结果原样透传）。
        fn answering(self, result: Value) -> Self {
            *self.tool_result.lock().expect("tool result") = Some(result);
            self
        }
        fn calls(&self) -> Vec<Value> {
            self.calls.lock().expect("calls").clone()
        }
        fn opens(&self) -> usize {
            *self.opens.lock().expect("opens")
        }
        fn closes(&self) -> usize {
            *self.closes.lock().expect("closes")
        }
    }

    /// 冒充一条起不来的 bridge：进程退了，stderr 上留下 ccnm 的诊断。
    ///
    /// 这正是真 ccnm 抢不到写锁时的样子——失败发生在 MCP 握手之前，所以它
    /// 是启动失败，不是工具结果（协议第 7 节）。
    struct RefusedTransport {
        stderr: &'static str,
    }

    impl crate::bridge::peer::Transport for RefusedTransport {
        fn send_line(&mut self, _line: &str) -> std::io::Result<()> {
            Ok(())
        }
        fn recv_line(
            &mut self,
            _timeout: std::time::Duration,
        ) -> Result<Option<String>, std::sync::mpsc::RecvTimeoutError> {
            Ok(None) // 管道关了
        }
        fn stderr_tail(&self) -> String {
            self.stderr.to_string()
        }
    }

    struct SpyTransport {
        spy: RemoteSpy,
        pending: Option<String>,
    }

    /// 合成通道等回复的最长睡眠。比调用预算短，测试不会真的等 60 秒。
    const SPY_WAIT: std::time::Duration = std::time::Duration::from_millis(20);

    impl crate::bridge::peer::Transport for SpyTransport {
        fn send_line(&mut self, line: &str) -> std::io::Result<()> {
            let request: Value = serde_json::from_str(line).expect("请求是 JSON");
            let Some(id) = request.get("id").cloned() else {
                return Ok(());
            };
            let result = match request["method"].as_str().unwrap_or("") {
                "initialize" => json!({
                    "protocolVersion": crate::bridge::peer::PROTOCOL_VERSION,
                    "serverInfo": { "name": "ccnm", "version": "0.7.0" }
                }),
                // 握手之后 gld 问一次远端有哪些工具。**不记进 calls**：
                // 那里数的是工具调用。
                "tools/list" => json!({ "tools": self.spy.offers.lock().expect("offers").clone() }),
                _ => {
                    self.spy
                        .calls
                        .lock()
                        .expect("calls")
                        .push(request["params"].clone());
                    if self.spy.call_delay_ms > 0 {
                        std::thread::sleep(std::time::Duration::from_millis(
                            self.spy.call_delay_ms,
                        ));
                    }
                    if self.spy.black_hole {
                        return Ok(()); // 什么都不回，让调用方超时
                    }
                    if let Some(answer) = self.spy.tool_result.lock().expect("tool result").clone()
                    {
                        answer
                    } else if self.spy.tool_fails {
                        json!({
                            "content": [{ "type": "text", "text": "CCNM_E_PATH_OUTSIDE_ROOT" }],
                            "isError": true
                        })
                    } else {
                        json!({
                            "content": [{ "type": "text", "text": "line 1 of the remote file" }],
                            "structuredContent": { "ok": true, "lines": 1 },
                            "isError": false
                        })
                    }
                }
            };
            self.pending =
                Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string());
            Ok(())
        }

        fn recv_line(
            &mut self,
            timeout: std::time::Duration,
        ) -> Result<Option<String>, std::sync::mpsc::RecvTimeoutError> {
            match self.pending.take() {
                Some(line) => Ok(Some(line)),
                None => {
                    std::thread::sleep(timeout.min(SPY_WAIT));
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                }
            }
        }

        fn shutdown(&mut self, _grace: std::time::Duration) {
            *self.spy.closes.lock().expect("closes") += 1;
        }
    }

    impl Open for RemoteSpy {
        fn open(
            &self,
            _member: &CcnmMember,
            _mode: Mode,
        ) -> Result<Box<dyn crate::bridge::peer::Transport>, PeerError> {
            if self.cannot_start {
                return Err(PeerError::Spawn {
                    program: "ccnm".into(),
                    source: std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        "no such file or directory",
                    ),
                });
            }
            if _mode == Mode::Coding {
                let mut opened = self.coding_opens.lock().expect("coding opens");
                if *opened >= self.coding_opens_allowed {
                    // 写锁被别人占着：进程起得来，但握手之前就退了。
                    return Ok(Box::new(RefusedTransport {
                        stderr: FIXTURE_GUARD_BUSY,
                    }));
                }
                *opened += 1;
            }
            *self.opens.lock().expect("opens") += 1;
            Ok(Box::new(SpyTransport {
                spy: self.clone(),
                pending: None,
            }))
        }
    }

    struct RemoteFixture {
        _dirs: Vec<tempfile::TempDir>,
        hub: Hub,
        api: WorkspaceProfile,
        remote: CcnmMember,
        spy: RemoteSpy,
    }

    /// 一个本地成员 api，一个远端成员 prod（只读）。
    fn remote_fixture(spy: RemoteSpy) -> RemoteFixture {
        remote_fixture_with_mode(spy, Mode::Read)
    }

    /// 远端成员上限设成 coding。
    fn coding_fixture(spy: RemoteSpy) -> RemoteFixture {
        remote_fixture_with_mode(spy, Mode::Coding)
    }

    fn remote_fixture_with_mode(spy: RemoteSpy, max_mode: Mode) -> RemoteFixture {
        crate::home::isolate_for_tests();
        let (api_dir, api) = workspace("api", &[("only-api.txt", "api secret\n")]);
        let remote = CcnmMember {
            id: "remote-prod".into(),
            name: "prod".into(),
            ccnm_bin: "ccnm".into(),
            node: "work".into(),
            workspace: "server".into(),
            max_mode,
        };
        let mut settings = AppSettings::default();
        settings.hub.members = vec![api.id.clone(), remote.id.clone()];
        let config = settings.hub.clone();
        let hub = Hub::fixed_with_opener(
            &config,
            Fixed {
                profiles: vec![api.clone()],
                remotes: vec![remote.clone()],
                settings,
            },
            Box::new(spy.clone()),
        );
        RemoteFixture {
            _dirs: vec![api_dir],
            hub,
            api,
            remote,
            spy,
        }
    }

    /// 远端工具只在 hub 真有远端成员时才列出来。
    #[test]
    fn the_remote_tools_show_up_only_when_a_remote_member_is_configured() {
        let names = |hub: &Hub| -> Vec<String> {
            hub.list_tools()
                .iter()
                .filter_map(|tool| tool["name"].as_str().map(str::to_string))
                .collect()
        };

        let only_local = fixture();
        assert!(
            !names(&only_local.hub)
                .iter()
                .any(|name| name.starts_with("remote_")),
            "没有远端成员却列了远端工具：{:?}",
            names(&only_local.hub)
        );

        let with_remote = remote_fixture(RemoteSpy::new());
        let listed = names(&with_remote.hub);
        for expected in remote_tool_names(false) {
            assert!(listed.contains(&expected.to_string()), "{listed:?}");
        }
        // 本地工具一个没少。
        assert!(listed.contains(&"read_file".to_string()), "{listed:?}");
    }

    /// 远端成员的调用经 bridge 转发，结果**原样**回来。
    #[test]
    fn a_remote_call_goes_through_the_bridge_and_comes_back_unchanged() {
        let fixture = remote_fixture(RemoteSpy::new());
        let result = raw_call(
            &fixture.hub,
            "remote_read_file",
            json!({ "workspace": "prod", "path": "src/main.rs", "max_lines": 20 }),
        );

        assert_eq!(fixture.spy.opens(), 1, "该开一条 bridge");
        let calls = fixture.spy.calls();
        assert_eq!(calls.len(), 1, "{calls:?}");
        // 转发的是 ccnm 的工具名，不是 hub 对外那个带前缀的。
        assert_eq!(calls[0]["name"], json!("read_file"));
        assert_eq!(
            calls[0]["arguments"],
            json!({ "path": "src/main.rs", "max_lines": 20 }),
            "路由字段 workspace 不该跟着出去"
        );

        // 远端说什么就是什么：content 和 structuredContent 一个字不改。
        assert_eq!(
            result["content"][0]["text"],
            json!("line 1 of the remote file")
        );
        assert_eq!(
            result["structuredContent"],
            json!({ "ok": true, "lines": 1 })
        );
        assert_eq!(result["isError"], json!(false));
        // 是谁答的放在 _meta，不塞进 ccnm 的结构化结果里。
        assert_eq!(result["_meta"]["gld/workspace"]["id"], json!("remote-prod"));
        assert_eq!(result["_meta"]["gld/mode"], json!("read"));
    }

    /// 远端工具自己报的错是工具的话，不是连接出问题，外层不能改写成成功，
    /// 也不能翻译成 hub 自己的错误码。
    #[test]
    fn an_error_from_the_remote_tool_itself_is_passed_through() {
        let mut spy = RemoteSpy::new();
        spy.tool_fails = true;
        let fixture = remote_fixture(spy);

        let result = raw_call(
            &fixture.hub,
            "remote_read_file",
            json!({ "workspace": "prod", "path": "../../etc/passwd" }),
        );
        assert_eq!(result["isError"], json!(true), "{result}");
        assert_eq!(
            result["content"][0]["text"],
            json!("CCNM_E_PATH_OUTSIDE_ROOT"),
            "远端的诊断被改写了：{result}"
        );
    }

    /// 本地工具用在远端成员上：明确拒绝，**不在本机执行**。
    ///
    /// gld 本机也有 `search_text`、`list_files`，跟 ccnm 的同名工具不是一个
    /// 契约——悄悄在本机跑一遍，模型拿到的是另一台机器的答案。
    #[test]
    fn a_local_tool_aimed_at_a_remote_member_is_refused_and_runs_nowhere() {
        let fixture = remote_fixture(RemoteSpy::new());
        for tool in ["read_file", "search_text", "list_files", "exec_command"] {
            let refused = call(
                &fixture.hub,
                tool,
                json!({ "workspace": "prod", "path": "only-api.txt", "query": "x", "cmd": "id" }),
            );
            assert_eq!(
                refused["error"]["code"], "TOOL_IS_LOCAL_ONLY",
                "{tool}: {refused}"
            );
            // 报错要告诉模型该用哪个。
            assert!(
                refused["error"]["details"]["remote_tools"]
                    .to_string()
                    .contains("remote_read_file"),
                "{refused}"
            );
        }
        assert_eq!(fixture.spy.opens(), 0, "既没本地跑，也不该往远端转");
        assert!(
            !fixture
                .hub
                .contexts
                .lock()
                .expect("contexts")
                .contains_key(&fixture.remote.id),
            "远端成员不该有本机工具上下文"
        );
    }

    /// 远端工具用在本地成员上：一样拒绝，不往任何 bridge 转。
    #[test]
    fn a_remote_tool_aimed_at_a_local_member_is_refused_and_not_forwarded() {
        let fixture = remote_fixture(RemoteSpy::new());
        let refused = call(
            &fixture.hub,
            "remote_read_file",
            json!({ "workspace": "api", "path": "only-api.txt" }),
        );
        assert_eq!(
            refused["error"]["code"], "TOOL_IS_FOR_REMOTE_WORKSPACES",
            "{refused}"
        );
        assert_eq!(fixture.spy.opens(), 0, "本地成员不该开 bridge");
        assert!(
            !refused.to_string().contains("api secret"),
            "不该读到文件内容：{refused}"
        );
    }

    /// 远端成员不产生任何本机工作区状态：没有 ToolContext，也没有 exec 会话表。
    /// 这是验收项 H01 的后半句。
    #[test]
    fn a_remote_member_leaves_no_local_workspace_state() {
        let fixture = remote_fixture(RemoteSpy::new());
        let (response, routed) = fixture.hub.handle_request(
            &caller(),
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "remote_workspace_info",
                    "arguments": { "workspace": "prod" }
                }
            }),
        );
        assert_eq!(response["result"]["isError"], json!(false), "{response}");
        let routed = routed.expect("该记下落到了哪个成员");
        assert_eq!(routed.workspace_id, "remote-prod");
        assert!(routed.context.is_none(), "远端不该带本机工具上下文");
        assert!(fixture.hub.contexts.lock().expect("contexts").is_empty());
    }

    /// 少了必填参数在 hub 这边就拦下，不白开一条 bridge。
    #[test]
    fn a_remote_call_missing_a_required_argument_never_reaches_the_bridge() {
        let fixture = remote_fixture(RemoteSpy::new());
        let refused = call(
            &fixture.hub,
            "remote_read_file",
            json!({ "workspace": "prod" }),
        );
        assert_eq!(refused["error"]["code"], "MISSING_ARGUMENT", "{refused}");
        assert!(refused["error"]["details"]["missing"]
            .to_string()
            .contains("path"));
        assert_eq!(fixture.spy.opens(), 0);
    }

    /// bridge 起不来要说清是哪一种失败：ccnm 没装和网络抖了一下，
    /// 操作员要去看的地方完全不同。
    #[test]
    fn a_bridge_that_cannot_start_is_reported_as_such() {
        let mut spy = RemoteSpy::new();
        spy.cannot_start = true;
        let fixture = remote_fixture(spy);

        let failed = call(
            &fixture.hub,
            "remote_read_file",
            json!({ "workspace": "prod", "path": "a.rs" }),
        );
        assert_eq!(
            failed["error"]["code"], "REMOTE_BRIDGE_NOT_STARTED",
            "{failed}"
        );
        assert_eq!(failed["error"]["retryable"], json!(false), "{failed}");
        assert!(
            failed["summary"].as_str().unwrap_or("").contains("ccnm"),
            "得说出是哪个程序没起来：{failed}"
        );
    }

    /// list_workspaces 要分清哪些在别的机器上，**不给远端编一个本机路径**。
    #[test]
    fn list_workspaces_marks_the_remote_ones_and_invents_no_path() {
        let fixture = remote_fixture(RemoteSpy::new());
        let listed = call(&fixture.hub, LIST_WORKSPACES, json!({}));
        let workspaces = listed["workspaces"].as_array().expect("workspaces");
        assert_eq!(workspaces.len(), 2, "{listed}");

        let local = &workspaces[0];
        assert_eq!(local["kind"], json!("local"));
        assert_eq!(local["path"], json!(fixture.api.path));

        let remote = &workspaces[1];
        assert_eq!(remote["kind"], json!("remote"));
        assert_eq!(remote["mode"], json!("read"));
        assert!(remote.get("path").is_none(), "远端不该有 path：{remote}");
        assert!(
            remote["tools"].to_string().contains("remote_read_file"),
            "{remote}"
        );
        // 对面机器上的节点名和 workspace 名不外报，模型路由只需要 id。
        assert!(!listed.to_string().contains("server"), "{listed}");
    }

    #[test]
    fn list_workspaces_reports_the_authenticated_grant_across_its_lifecycle() {
        let fixture = fixture();
        let home = tempfile::tempdir().unwrap();
        let store = AccessStore::open_in(home.path()).unwrap();
        let create = || {
            store
                .create_grant(
                    GrantCreation {
                        name: "Private client name".into(),
                        scope: ProjectScope::AllProjects,
                        permissions: GrantPermissions::default(),
                        kind: CredentialKind::Token,
                        ttl: None,
                        allowed_origins: Vec::new(),
                    },
                    100,
                )
                .unwrap()
        };
        let list = |issued: &IssuedAccess| {
            let credential_id = &issued.record.credential.id;
            let auth = store
                .reader()
                .authenticate_token(HUB_SCOPE, credential_id, issued.secret.as_str(), 100)
                .unwrap();
            assert!(auth.read_only());
            let listed = call_as(&fixture.hub, &auth, LIST_WORKSPACES, json!({}));
            let response = listed.to_string();
            assert!(!response.contains(credential_id));
            assert!(!response.contains(issued.secret.as_str()));
            assert_eq!(
                listed["caller"],
                json!({"kind": "mcp", "grant_id": issued.record.grant.id, "credential": "token"})
            );
            listed["caller"]["grant_id"].clone()
        };

        let first = create();
        let first_id = list(&first);
        let rotated = store
            .rotate_grant(&first.record.grant.id, None, 100)
            .unwrap();
        assert_eq!(list(&rotated), first_id);
        store.revoke(&first.record.grant.id).unwrap();
        assert_ne!(list(&create()), first_id);
    }

    #[test]
    fn list_workspaces_projects_only_the_caller_kind_and_grant_id() {
        let fixture = fixture();
        let listed = operator_call(&fixture.hub, LIST_WORKSPACES, json!({}));
        for (subject, credential) in [
            (
                McpSubject::OAuth {
                    client_id: "private-client-id".into(),
                },
                "oauth",
            ),
            (McpSubject::Url, "url"),
            (
                McpSubject::Tunnel {
                    binding_id: "private-binding-id".into(),
                },
                "tunnel",
            ),
        ] {
            let kind = match &subject {
                McpSubject::OAuth { .. } => CredentialKind::OAuth,
                McpSubject::Url => CredentialKind::Url,
                _ => CredentialKind::Token,
            };
            let auth = AuthContext::verified_mcp(
                HUB_SCOPE,
                bearer_grant("own-grant", &[]).grant().unwrap().clone(),
                kind,
                subject,
            )
            .unwrap();
            let listed = call_as(&fixture.hub, &auth, LIST_WORKSPACES, json!({}));
            assert_eq!(
                listed["caller"],
                json!({"kind": "mcp", "grant_id": auth.id().grant_id().unwrap(), "credential": credential})
            );
            assert!(!listed.to_string().contains("private-"));
        }
        assert_eq!(listed["caller"], json!({"kind": "local_operator"}));
    }

    /// 一条 bridge 属于某个主体，不属于某个工作区名字（RFC-0002 5.3）。
    /// 换个 OAuth 客户端来调同一个远端成员，拿到的是另一条连接。
    #[test]
    fn two_principals_do_not_share_one_bridge() {
        let fixture = remote_fixture(RemoteSpy::new());
        let as_client = |client: &str| {
            let auth = oauth_client(client);
            let (response, _) = fixture.hub.handle_request(
                &auth,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "tools/call",
                    "params": {
                        "name": "remote_workspace_info",
                        "arguments": { "workspace": "prod" }
                    }
                }),
            );
            assert_eq!(response["result"]["isError"], json!(false), "{response}");
        };

        as_client("chatgpt");
        assert_eq!(fixture.spy.opens(), 1);
        as_client("chatgpt");
        assert_eq!(fixture.spy.opens(), 1, "同一个客户端该复用");
        as_client("claude");
        assert_eq!(fixture.spy.opens(), 2, "另一个客户端复用了别人的 bridge");
    }

    /// 成员被移出 hub：下一次请求就断掉它的 bridge，不等空闲到期。
    #[test]
    fn removing_a_remote_member_closes_its_bridge() {
        let fixture = remote_fixture(RemoteSpy::new());
        let ok = raw_call(
            &fixture.hub,
            "remote_workspace_info",
            json!({ "workspace": "prod" }),
        );
        assert_eq!(ok["isError"], json!(false), "{ok}");
        assert_eq!(fixture.spy.opens(), 1);

        let remote_id = fixture.remote.id.clone();
        update_fixed(&fixture.hub, |_, settings| {
            settings.hub.members.retain(|id| id != &remote_id);
        });

        let after = call(
            &fixture.hub,
            "remote_workspace_info",
            json!({ "workspace": "prod" }),
        );
        assert_eq!(after["error"]["code"], "WORKSPACE_NOT_IN_HUB", "{after}");
        assert_eq!(fixture.spy.closes(), 1, "摘掉了成员却没断连接");
    }

    // ---- 远端 coding ----

    /// 开一个 coding 会话，返回句柄。
    fn begin(fixture: &RemoteFixture) -> String {
        let out = operator_call(
            &fixture.hub,
            "remote_coding_begin",
            json!({ "workspace": "prod" }),
        );
        assert_eq!(out["ok"], true, "{out}");
        out["coding_handle"].as_str().expect("句柄").to_string()
    }

    #[test]
    fn repeating_begin_returns_the_same_live_writer() {
        let fixture = coding_fixture(RemoteSpy::new());
        let first = begin(&fixture);
        assert_eq!(begin(&fixture), first, "重复 begin 不能发第二把钥匙");
        assert_eq!(fixture.spy.opens(), 1);
    }

    #[test]
    fn generation_revokes_all_ccnm_clients_of_one_grant_and_no_other_owner() {
        use crate::generation::{child::test_dispatch_with_hub, wire::Op};

        let fixture = coding_fixture(RemoteSpy::new());
        let hub = Arc::new(fixture.hub);
        let dispatch = test_dispatch_with_hub(hub.clone());
        let grant_id = "ccnm-revocation-fixture";
        let oauth = |client: &str| {
            AuthContext::verified_mcp(
                HUB_SCOPE,
                bearer_grant(grant_id, &[]).grant().unwrap().clone(),
                CredentialKind::OAuth,
                McpSubject::OAuth {
                    client_id: client.into(),
                },
            )
            .unwrap()
        };
        let first = oauth("first");
        let second = oauth("second");
        let survivor = bearer_grant(&format!("{grant_id}-other"), &[]);
        let operator = AuthContext::local_operator();
        let open = |id: &str, auth: &AuthContext| {
            let member = CcnmMember {
                id: id.into(),
                ..fixture.remote.clone()
            };
            let handle = hub.connections.begin_coding(auth.id(), &member).unwrap();
            (member, handle)
        };
        let revoked = [(&first, open("a", &first)), (&second, open("b", &second))];
        let kept = [
            (&survivor, open("c", &survivor)),
            (&operator, open("d", &operator)),
        ];

        let revoke = || {
            let reply = dispatch(Op::RevokeGrant {
                grant_id: grant_id.into(),
            })
            .unwrap();
            assert_eq!(
                reply,
                json!({"stopped_commands":0, "stopped_agent_tasks":0})
            );
        };
        revoke();
        for (auth, (member, handle)) in revoked {
            assert!(matches!(
                hub.connections
                    .call_coding(auth.id(), &member, &handle, "read_output", json!({})),
                Err(CodingError::NoSuchSession)
            ));
        }
        // 延迟复查按原 GrantId，而不是按上一次清理过的成员列表。
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while hub.holds_connection("a") {
            assert!(std::time::Instant::now() < deadline, "原写槽未释放");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let replacement = (&survivor, open("a", &survivor));
        revoke();
        for (auth, (member, handle)) in kept.into_iter().chain([replacement]) {
            assert_eq!(
                hub.connections.begin_coding(auth.id(), &member).unwrap(),
                handle
            );
            hub.connections
                .call_coding(auth.id(), &member, &handle, "read_output", json!({}))
                .unwrap();
        }
        assert_eq!(fixture.spy.opens(), 5);
    }

    #[test]
    fn lowering_a_members_mode_retires_its_lease_even_if_coding_is_later_restored() {
        let fixture = coding_fixture(RemoteSpy::new());
        let first = begin(&fixture);
        let Members::Fixed(members) = &fixture.hub.members else {
            unreachable!()
        };
        members.lock().unwrap().remotes[0].max_mode = Mode::Read;
        let refused = operator_call(
            &fixture.hub,
            remote_tools::CODING_BEGIN,
            json!({"workspace": "prod"}),
        );
        assert_eq!(refused["error"]["code"], "REMOTE_IS_READ_ONLY");
        assert!(!fixture.hub.holds_connection(&fixture.remote.id));
        members.lock().unwrap().remotes[0].max_mode = Mode::Coding;
        let next = begin(&fixture);
        assert_ne!(first, next);
        let stale = operator_call(
            &fixture.hub,
            "remote_read_output",
            json!({"workspace":"prod", "coding_handle":first, "output_ref":"old"}),
        );
        assert_eq!(stale["error"]["code"], "REMOTE_CODING_HANDLE_UNKNOWN");
        assert_eq!(fixture.spy.opens(), 2);
        assert!(fixture.spy.calls().is_empty());
    }

    /// 远端那台机器上的 ccnm 比这份名单老：**在 gld 这边就拒**，说清楚是
    /// 版本的事，而且调用一个字节都没发出去。
    #[test]
    fn a_remote_ccnm_that_is_too_old_is_named_not_guessed_at() {
        let fixture = coding_fixture(RemoteSpy::new().without_tools(&["stop_command"]));
        let handle = begin(&fixture);
        let refused = operator_raw_call(
            &fixture.hub,
            "remote_stop_command",
            json!({ "workspace": "prod", "coding_handle": handle, "output_ref": "r-0000" }),
        );
        let text = refused["content"][0]["text"].as_str().unwrap_or_default();
        assert_eq!(
            refused["structuredContent"]["error"]["code"], "REMOTE_TOOL_UNSUPPORTED",
            "{refused}"
        );
        assert_eq!(
            refused["structuredContent"]["error"]["retryable"],
            json!(false),
            "重试也没用，要升级远端的 ccnm：{refused}"
        );
        assert!(text.contains("Upgrade ccnm"), "{text}");
        assert!(
            fixture.spy.calls().is_empty(),
            "不该发出去：{:?}",
            fixture.spy.calls()
        );

        // 会话还在：被拒的那次调用没碰传输层，句柄不该跟着作废。
        let ok = operator_raw_call(
            &fixture.hub,
            "remote_exec_command",
            json!({ "workspace": "prod", "coding_handle": handle, "cmd": ["true"] }),
        );
        assert_eq!(ok["isError"], json!(false), "{ok}");
    }

    /// 老版本 ccnm 会**悄悄忽略**不认识的参数（它的参数结构体不拒绝未知字段），
    /// 于是 `run_in_background` 等于没写、命令在前台跑满 timeout，而模型以为
    /// 自己起了一个后台命令。所以这种参数也在这边拒，并且不能报成
    /// `REMOTE_OUTCOME_UNKNOWN`——远端什么都没做，没有半截状态要人去核对。
    #[test]
    fn an_argument_an_older_remote_would_ignore_is_refused_here() {
        let fixture =
            coding_fixture(RemoteSpy::new().without_argument("exec_command", "run_in_background"));
        let handle = begin(&fixture);
        let refused = operator_raw_call(
            &fixture.hub,
            "remote_exec_command",
            json!({ "workspace": "prod", "coding_handle": handle,
                    "cmd": ["npm", "run", "dev"], "run_in_background": true }),
        );
        assert_eq!(
            refused["structuredContent"]["error"]["code"], "REMOTE_TOOL_UNSUPPORTED",
            "{refused}"
        );
        assert_ne!(
            refused["structuredContent"]["error"]["code"], "REMOTE_OUTCOME_UNKNOWN",
            "没发出去就不是'做没做不知道'"
        );
        assert!(fixture.spy.calls().is_empty());
    }

    /// `wait_ms` 超过 hub 自己的调用预算：在这边拒，不替它改小。
    ///
    /// 改小的话调用方会以为自己等满了；而真发出去的话，这次调用会在 60 秒
    /// 被当成传输层出问题，连接一丢，远端 ccnm 会把这个会话起的后台命令
    /// 一起停掉——模型等于自己把要等的那个命令弄没了。
    #[test]
    fn a_wait_longer_than_the_call_budget_is_refused_before_it_is_sent() {
        let fixture = coding_fixture(RemoteSpy::new());
        let handle = begin(&fixture);
        let refused = operator_raw_call(
            &fixture.hub,
            "remote_read_output",
            json!({ "workspace": "prod", "coding_handle": handle,
                    "output_ref": "r-0000", "wait_ms": 600_000 }),
        );
        assert_eq!(
            refused["structuredContent"]["error"]["code"], "ARGUMENT_OUT_OF_RANGE",
            "{refused}"
        );
        assert_eq!(
            refused["structuredContent"]["error"]["details"]["max"],
            json!(crate::bridge::tools::MAX_WAIT_MS)
        );
        assert!(fixture.spy.calls().is_empty(), "不该发出去");

        // 预算之内的照常发，参数原样带过去。
        let ok = operator_raw_call(
            &fixture.hub,
            "remote_read_output",
            json!({ "workspace": "prod", "coding_handle": handle,
                    "output_ref": "r-0000", "wait_ms": 5_000 }),
        );
        assert_eq!(ok["isError"], json!(false), "{ok}");
        let calls = fixture.spy.calls();
        assert_eq!(calls[0]["arguments"]["wait_ms"], json!(5_000), "{calls:?}");
    }

    /// 前台 `exec_command` 不给期限时，hub 替它填一个自己撑得住的。
    ///
    /// **这是唯一一处替调用方改参数**，因为不改必踩：ccnm 那边不给 `timeout_ms`
    /// 就是 120 秒，比 hub 的 60 秒调用预算长一倍。真让它跑满，这次调用会在
    /// 60 秒被当成传输层出问题，连接一丢，远端把这个会话起的**所有后台命令**
    /// 一起停掉——出事的是前台这条，陪葬的是后台那些，而模型只看到一句超时。
    #[test]
    fn a_foreground_command_gets_a_deadline_the_hub_can_wait_out() {
        let fixture = coding_fixture(RemoteSpy::new());
        let handle = begin(&fixture);

        let ok = operator_raw_call(
            &fixture.hub,
            "remote_exec_command",
            json!({ "workspace": "prod", "coding_handle": handle, "cmd": ["cargo", "test"] }),
        );
        assert_eq!(ok["isError"], json!(false), "{ok}");
        assert_eq!(
            fixture.spy.calls()[0]["arguments"]["timeout_ms"],
            json!(crate::bridge::tools::MAX_FOREGROUND_TIMEOUT_MS),
            "前台没给期限就该填上 hub 撑得住的那个"
        );

        // 自己给的、撑得住的期限原样带过去，一个字不改。
        let ok = operator_raw_call(
            &fixture.hub,
            "remote_exec_command",
            json!({ "workspace": "prod", "coding_handle": handle,
                    "cmd": ["cargo", "test"], "timeout_ms": 3_000 }),
        );
        assert_eq!(ok["isError"], json!(false), "{ok}");
        assert_eq!(
            fixture.spy.calls()[1]["arguments"]["timeout_ms"],
            json!(3_000)
        );

        // 后台命令不管：调用立刻返回，期限是那条命令自己的事。
        let ok = operator_raw_call(
            &fixture.hub,
            "remote_exec_command",
            json!({ "workspace": "prod", "coding_handle": handle,
                    "cmd": ["npm", "run", "dev"], "run_in_background": true }),
        );
        assert_eq!(ok["isError"], json!(false), "{ok}");
        assert_eq!(
            fixture.spy.calls()[2]["arguments"].get("timeout_ms"),
            None,
            "后台调用不该被塞一个期限进去"
        );
    }

    /// 前台要一个比 hub 调用预算还长的期限：在这边拒，并指路 `run_in_background`。
    ///
    /// 不替它改小——那和 `wait_ms` 一样，改小它会以为自己拿到了那么久。
    #[test]
    fn a_foreground_deadline_past_the_call_budget_is_refused_and_says_what_to_do() {
        let fixture = coding_fixture(RemoteSpy::new());
        let handle = begin(&fixture);
        let refused = operator_raw_call(
            &fixture.hub,
            "remote_exec_command",
            json!({ "workspace": "prod", "coding_handle": handle,
                    "cmd": ["cargo", "build", "--release"], "timeout_ms": 600_000 }),
        );
        assert_eq!(
            refused["structuredContent"]["error"]["code"], "ARGUMENT_OUT_OF_RANGE",
            "{refused}"
        );
        assert_eq!(
            refused["structuredContent"]["error"]["details"]["max"],
            json!(crate::bridge::tools::MAX_FOREGROUND_TIMEOUT_MS)
        );
        let text = refused["structuredContent"]["error"]["message"]
            .as_str()
            .unwrap_or_default();
        assert!(text.contains("run_in_background"), "{text}");
        assert!(fixture.spy.calls().is_empty(), "不该发出去");

        // 同样长的期限，后台要就给：那条调用立刻返回，撞不上 hub 的预算。
        let ok = operator_raw_call(
            &fixture.hub,
            "remote_exec_command",
            json!({ "workspace": "prod", "coding_handle": handle,
                    "cmd": ["cargo", "build", "--release"],
                    "timeout_ms": 600_000, "run_in_background": true }),
        );
        assert_eq!(ok["isError"], json!(false), "{ok}");
        assert_eq!(
            fixture.spy.calls()[0]["arguments"]["timeout_ms"],
            json!(600_000)
        );
    }

    /// 远端返回的图片块原样回来：`remote_view_image` 和 `remote_read_notebook`
    /// 靠它，而 H04 要的就是 content 一个字不改。
    #[test]
    fn an_image_from_the_remote_comes_back_as_an_image() {
        let picture = json!({
            "content": [
                { "type": "text", "text": "shots/red.png: PNG, 73 bytes" },
                { "type": "image", "data": "iVBORw0KGgo=", "mimeType": "image/png" }
            ],
            "isError": false
        });
        let fixture = remote_fixture(RemoteSpy::new().answering(picture.clone()));
        let result = operator_raw_call(
            &fixture.hub,
            "remote_view_image",
            json!({ "workspace": "prod", "path": "shots/red.png" }),
        );
        assert_eq!(result["content"], picture["content"], "{result}");
        assert_eq!(fixture.spy.calls()[0]["name"], json!("view_image"));
    }

    /// 只读成员不该看到任何 coding 工具——列出来只会引着模型去试。
    #[test]
    fn a_read_only_remote_member_is_shown_no_coding_tool() {
        let names = |f: &RemoteFixture| -> Vec<String> {
            f.hub
                .list_tools()
                .iter()
                .filter_map(|t| t["name"].as_str().map(str::to_string))
                .collect()
        };

        let read_only = names(&remote_fixture(RemoteSpy::new()));
        assert!(
            read_only.contains(&"remote_read_file".into()),
            "{read_only:?}"
        );
        for forbidden in [
            "remote_coding_begin",
            "remote_apply_patch",
            "remote_exec_command",
        ] {
            assert!(
                !read_only.contains(&forbidden.into()),
                "{forbidden} 不该列出来"
            );
        }

        let coding = names(&coding_fixture(RemoteSpy::new()));
        for expected in [
            "remote_coding_begin",
            "remote_coding_end",
            "remote_apply_patch",
            "remote_exec_command",
            "remote_read_output",
            "remote_stop_command",
        ] {
            assert!(coding.contains(&expected.into()), "少了 {expected}");
        }
    }

    /// 只读成员上硬调 begin：拒绝，并告诉操作员怎么放开。
    #[test]
    fn a_read_only_member_refuses_to_open_a_writing_session() {
        let fixture = remote_fixture(RemoteSpy::new());
        let out = operator_call(
            &fixture.hub,
            "remote_coding_begin",
            json!({ "workspace": "prod" }),
        );
        assert_eq!(out["error"]["code"], "REMOTE_IS_READ_ONLY", "{out}");
        let summary = out["summary"].as_str().unwrap_or("");
        assert!(
            summary.contains("gld remote add") && summary.contains("--mode read"),
            "得说清楚操作员怎么放开：{out}"
        );
        assert_eq!(fixture.spy.opens(), 0, "连都不该连");

        // 拿不到句柄，写工具也就无从调起——句柄只能由 begin 发，而 begin
        // 在只读成员上过不去。这是"只收紧不放宽"在远端这一侧的样子。
        let forged = operator_call(
            &fixture.hub,
            "remote_apply_patch",
            json!({ "workspace": "prod", "coding_handle": "rc-whatever",
                    "files": [{ "op": "delete", "path": "a.rs", "version": "1" }] }),
        );
        assert_eq!(forged["error"]["code"], "REMOTE_IS_READ_ONLY", "{forged}");
        assert_eq!(fixture.spy.opens(), 0, "还是一条都不该开");
    }

    /// 只读 grant 可以读已授权成员，但硬发 begin 不会打开写连接。
    #[test]
    fn a_read_only_grant_cannot_open_a_remote_writer() {
        let fixture = coding_fixture(RemoteSpy::new());
        let reader = granted(McpSubject::Token, &[&fixture.remote.id], true);
        let ask = |tool: &str, args: Value| -> Value {
            let (response, _) = fixture.hub.handle_request(
                &reader,
                &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                         "params": { "name": tool, "arguments": args } }),
            );
            response["result"]["structuredContent"].clone()
        };

        let refused = ask("remote_coding_begin", json!({ "workspace": "prod" }));
        assert_eq!(
            refused["error"]["code"], "GRANT_CANNOT_WRITE_REMOTE",
            "{refused}"
        );
        assert_eq!(fixture.spy.opens(), 0);

        // 范围内的只读仍可用，且不会创建写连接。
        let (response, _) = fixture.hub.handle_request(
            &reader,
            &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                     "params": { "name": "remote_read_file",
                                 "arguments": { "workspace": "prod", "path": "a.rs" } } }),
        );
        assert_eq!(response["result"]["isError"], json!(false), "{response}");
    }

    /// 一轮完整的写：begin → patch → exec → 读输出 → end。
    #[test]
    fn a_writing_session_carries_the_handle_through_every_call() {
        let fixture = coding_fixture(RemoteSpy::new());
        let handle = begin(&fixture);
        assert!(handle.starts_with("rc-"), "{handle}");

        for (tool, args) in [
            (
                "remote_apply_patch",
                json!({ "files": [{ "op": "add", "path": "new.rs", "content": "x" }] }),
            ),
            ("remote_exec_command", json!({ "cmd": ["cargo", "test"] })),
            ("remote_read_output", json!({ "output_ref": "out-1" })),
        ] {
            let mut full = args.clone();
            full["workspace"] = json!("prod");
            full["coding_handle"] = json!(handle);
            let out = operator_raw_call(&fixture.hub, tool, full);
            assert_eq!(out["isError"], json!(false), "{tool}: {out}");
            assert_eq!(out["_meta"]["gld/mode"], json!("coding"), "{tool}");
        }

        // 转发的是 ccnm 的名字，句柄和 workspace 都没跟着出去。
        let calls = fixture.spy.calls();
        let names: Vec<&str> = calls.iter().filter_map(|c| c["name"].as_str()).collect();
        assert_eq!(
            names,
            vec!["apply_patch", "exec_command", "read_output"],
            "{names:?}"
        );
        for c in &calls {
            let args = &c["arguments"];
            assert!(args.get("coding_handle").is_none(), "句柄不该转发：{args}");
            assert!(args.get("workspace").is_none(), "路由字段不该转发：{args}");
        }
        // cmd 原样是数组，不会被拍成 shell 字符串。
        assert_eq!(calls[1]["arguments"]["cmd"], json!(["cargo", "test"]));

        let closed = operator_call(
            &fixture.hub,
            "remote_coding_end",
            json!({ "workspace": "prod", "coding_handle": handle }),
        );
        assert_eq!(closed["ok"], true, "{closed}");
        assert_eq!(fixture.spy.closes(), 1, "关了会话就该断连接，把写锁还回去");
    }

    /// 不带句柄、或者带一个编的句柄：都拒，而且不往远端发。
    #[test]
    fn a_write_without_a_valid_handle_never_reaches_the_remote() {
        let fixture = coding_fixture(RemoteSpy::new());
        let patch = json!({ "files": [{ "op": "delete", "path": "a.rs", "version": "1" }] });

        let mut no_handle = patch.clone();
        no_handle["workspace"] = json!("prod");
        let out = operator_call(&fixture.hub, "remote_apply_patch", no_handle);
        assert_eq!(out["error"]["code"], "MISSING_ARGUMENT", "{out}");
        assert!(
            out["summary"]
                .as_str()
                .unwrap_or("")
                .contains("remote_coding_begin"),
            "得告诉它先去哪儿拿句柄：{out}"
        );

        let mut made_up = patch;
        made_up["workspace"] = json!("prod");
        made_up["coding_handle"] = json!("rc-0000000000000000");
        let out = operator_call(&fixture.hub, "remote_apply_patch", made_up);
        assert_eq!(
            out["error"]["code"], "REMOTE_CODING_HANDLE_UNKNOWN",
            "{out}"
        );

        assert_eq!(fixture.spy.opens(), 0, "一条 bridge 都不该开");
        assert!(fixture.spy.calls().is_empty(), "什么都不该发出去");
    }

    /// 写到一半断了：报 outcome unknown，**不标可重试**。
    ///
    /// 重发一次 apply_patch 或 exec_command 可能是第二次执行（验收项 H07）。
    #[test]
    fn a_write_that_loses_the_connection_reports_an_unknown_outcome() {
        let mut spy = RemoteSpy::new();
        spy.black_hole = true;
        let fixture = coding_fixture(spy);
        let handle = begin(&fixture);

        let out = operator_call(
            &fixture.hub,
            "remote_exec_command",
            json!({ "workspace": "prod", "coding_handle": handle, "cmd": ["rm", "-rf", "build"] }),
        );
        assert_eq!(out["error"]["code"], "REMOTE_OUTCOME_UNKNOWN", "{out}");
        assert_eq!(
            out["error"]["retryable"],
            json!(false),
            "绝不能标可重试：{out}"
        );
        assert_eq!(out["error"]["details"]["outcome"], json!("unknown"));
        assert!(
            out["summary"]
                .as_str()
                .unwrap_or("")
                .contains("do not just resend"),
            "{out}"
        );
    }

    // ---- 写入互斥（验收项 H06）----

    /// ccnm 冻结协议的 `docs/protocol/fixtures-mcp/start-refused-busy.json`，
    /// 2026-09-16 逐字抄来。工作树被另一个会话占着时，bridge 在 MCP 握手之前
    /// 就退出，这段是它 stderr 上留下的全部内容。
    ///
    /// **后面那几行是给人的排查指引**，fixture 的 `$note` 写明措辞会变。
    /// 抄全了才测得出「只看消息第一行」这件事。
    const FIXTURE_GUARD_BUSY: &str = "CCNM_E_POLICY:\n\
         workspace write guard is busy; another session still owns this working tree\n\
         who holds it, on the Runtime Node: the `held <session> <workspace>` file in\n\
         ${XDG_STATE_HOME:-~/.local/state}/ccnm/write-guards/\n\
         `ccnm status` alone does not prove nobody is using it: a --print run holds\n\
         this guard and never appears there";

    /// 同上，`start-refused-guard-unknown.json`。
    const FIXTURE_GUARD_UNKNOWN: &str =
        "CCNM_E_POLICY:\nworkspace write guard state is unknown; refusing to transfer write authority";

    /// ccnm `write_guard.rs` 里第三种：上一个持有者被打断，留下了 `held` 标记。
    /// 它那句话的措辞被 ccnm 自己的 p12 dogfood 测试锁住，恢复步骤是追加在后面的。
    const FIXTURE_GUARD_LEFT_HELD: &str = "CCNM_E_POLICY:\n\
         workspace write guard was left held by an interrupted process; old children may still exist, so authority is not transferred automatically\n\
         recover on the Runtime Node, in this order:\n\
         1. prove the old ones are gone: `ccnm status <workspace>` AND a process list\n\
         never clear it just because time passed";

    /// 远端写锁被别人占着 vs 状态说不清，是两个错，给的指示相反。
    #[test]
    fn a_busy_lock_and_an_unknown_lock_are_not_the_same_error() {
        let busy = classify_startup_failure(FIXTURE_GUARD_BUSY);
        assert_eq!(busy.0, "REMOTE_WRITE_LOCK_BUSY");
        assert!(busy.2, "别人占着，等一会儿可以再试");

        for text in [FIXTURE_GUARD_UNKNOWN, FIXTURE_GUARD_LEFT_HELD] {
            let unknown = classify_startup_failure(text);
            assert_eq!(unknown.0, "REMOTE_WRITE_LOCK_UNKNOWN", "{text}");
            assert!(
                !unknown.2,
                "状态说不清绝不能标可重试：重试到它「好了」的另一种可能，是两个 Agent 同时改一棵树。{text}"
            );
        }

        // 认不出来就按老样子走，宁可少标一个 unknown。
        assert_eq!(
            classify_startup_failure("connection reset by peer").0,
            "REMOTE_BRIDGE_CLOSED"
        );
    }

    /// **只看消息的第一行**，不在整段 stderr 上做包含匹配。
    ///
    /// busy 那条的排查指引里带着 `held <session>`、`this guard` 这些词。
    /// 在整段上匹配的话，ccnm 哪天把指引改成带 "state is unknown" 的一句，
    /// 一个本来可以重试的 busy 就会被读成"要人工介入"。
    #[test]
    fn only_the_first_message_line_decides_which_failure_it_is() {
        assert!(
            FIXTURE_GUARD_BUSY.contains("held <session>"),
            "fixture 抄得不全，这条测试就没意义了"
        );
        assert_eq!(
            classify_startup_failure(FIXTURE_GUARD_BUSY).0,
            "REMOTE_WRITE_LOCK_BUSY"
        );

        // 指引里出现 unknown 的字样也不该改变判断。
        let noisy =
            format!("{FIXTURE_GUARD_BUSY}\nif the guard state is unknown, see docs/operations.md");
        assert_eq!(
            classify_startup_failure(&noisy).0,
            "REMOTE_WRITE_LOCK_BUSY",
            "被排查指引带偏了"
        );
    }

    /// 受限客户端在本机操作员持有写会话时被拒，原会话继续有效。
    #[test]
    fn a_client_cannot_replace_the_local_operators_remote_writer() {
        let fixture = coding_fixture(RemoteSpy::new());
        let handle = begin(&fixture);
        let refused = call_as(
            &fixture.hub,
            &oauth_client("another-client"),
            "remote_coding_begin",
            json!({ "workspace":"prod" }),
        );
        assert_eq!(
            refused["error"]["code"], "REMOTE_WRITE_LOCK_BUSY",
            "{refused}"
        );
        assert_eq!(refused["error"]["retryable"], true, "{refused}");
        assert_eq!(fixture.spy.opens(), 1);
        let result = operator_raw_call(
            &fixture.hub,
            "remote_apply_patch",
            json!({"workspace":"prod","coding_handle":handle,"files":[]}),
        );
        assert_eq!(result["isError"], false, "{result}");
    }

    /// 写锁被占着的时候，**只读照常**——ccnm 的 read 模式不碰这把锁（协议 4.4）。
    #[test]
    fn a_busy_writer_does_not_block_reading() {
        let mut spy = RemoteSpy::new();
        spy.coding_opens_allowed = 0; // coding 一律 busy
        let fixture = coding_fixture(spy);

        let refused = operator_call(
            &fixture.hub,
            "remote_coding_begin",
            json!({ "workspace": "prod" }),
        );
        assert_eq!(
            refused["error"]["code"], "REMOTE_WRITE_LOCK_BUSY",
            "{refused}"
        );

        let read = operator_raw_call(
            &fixture.hub,
            "remote_read_file",
            json!({ "workspace": "prod", "path": "src/main.rs" }),
        );
        assert_eq!(read["isError"], json!(false), "只读不该被写锁挡住：{read}");
    }

    /// 同一个会话上的两个调用串行，第二个拿到的是"忙"。
    ///
    /// **并发本身在 session 层测**（那儿能把等待宽限调短，不用真等两秒）：
    /// `bridge::session::a_second_call_on_one_session_waits_briefly_then_says_busy`。
    /// 这里只钉住它到了 hub 这一层长什么样——尤其是**可重试**：等前一个完事
    /// 就行，跟"远端做没做不知道"是两回事，后者绝不能标可重试。
    #[test]
    fn a_busy_session_is_retryable_unlike_an_unknown_outcome() {
        let member = CcnmMember {
            id: "m1".into(),
            name: "prod".into(),
            ccnm_bin: "ccnm".into(),
            node: "work".into(),
            workspace: "server".into(),
            max_mode: Mode::Coding,
        };
        let busy = coding_failure("remote_apply_patch", &member, CodingError::Busy);
        let writer = coding_failure(remote_tools::CODING_BEGIN, &member, CodingError::WriterBusy);
        assert_eq!(writer["error"]["code"], "REMOTE_WRITE_LOCK_BUSY");
        assert_eq!(writer["error"]["details"]["reason"], "writer_busy");
        assert_eq!(writer["error"]["retryable"], true);
        assert_eq!(busy["error"]["code"], "REMOTE_CODING_BUSY");
        assert_eq!(busy["error"]["retryable"], json!(true), "{busy}");
        assert!(
            busy["summary"]
                .as_str()
                .unwrap_or("")
                .contains("one call at a time"),
            "{busy}"
        );

        // 对照：断在半路的那个绝不可重试。
        let unknown = coding_failure(
            "remote_apply_patch",
            &member,
            CodingError::Peer(PeerError::Closed {
                method: "tools/call".into(),
                stderr: String::new(),
            }),
        );
        assert_eq!(unknown["error"]["code"], "REMOTE_OUTCOME_UNKNOWN");
        assert_eq!(unknown["error"]["retryable"], json!(false), "{unknown}");
        // 连接一丢，远端就把这个会话起的后台命令全停了（ccnm 协议第 6 节）。
        // 这件事是确定的，得说出来——不然模型只知道"这次调用结果未知"，会
        // 以为它起的那个构建还在跑。
        assert!(
            unknown["error"]["message"]
                .as_str()
                .unwrap_or("")
                .contains("running in the background"),
            "{unknown}"
        );
    }

    /// 前一个跑完之后，同一个句柄接着能用——"忙"是暂时的，不是会话作废了。
    #[test]
    fn the_session_still_works_after_the_busy_call_finishes() {
        let fixture = coding_fixture(RemoteSpy::new());
        let handle = begin(&fixture);

        for path in ["a.txt", "b.txt"] {
            let out = operator_raw_call(
                &fixture.hub,
                "remote_apply_patch",
                json!({ "workspace": "prod", "coding_handle": handle,
                        "files": [{ "op": "add", "path": path, "content": "1" }] }),
            );
            assert_eq!(out["isError"], json!(false), "串行跑完照样能用：{out}");
        }
    }

    #[test]
    fn duplicate_names_must_be_disambiguated_by_id() {
        let fixture = fixture();
        let web_id = fixture.web.id.clone();
        update_fixed(&fixture.hub, |profiles, _| {
            profiles
                .iter_mut()
                .find(|p| p.id == web_id)
                .expect("web")
                .name = "api".into();
        });

        let ambiguous = operator_call(
            &fixture.hub,
            "read_file",
            json!({ "workspace": "api", "path": "only-api.txt" }),
        );
        assert_eq!(
            ambiguous["error"]["code"], "WORKSPACE_AMBIGUOUS",
            "{ambiguous}"
        );

        let by_id = operator_call(
            &fixture.hub,
            "read_file",
            json!({ "workspace": fixture.web.id, "path": "only-web.txt" }),
        );
        assert_eq!(by_id["ok"], true, "{by_id}");
    }

    /// 远端那台机器上的 MCP server（ccnm P49）：跟 exec 一样要 coding 句柄，
    /// 参数原样转，`arguments` 是对象、不会被拍平。
    #[test]
    fn a_remote_mcp_call_goes_through_the_coding_session() {
        let fixture = coding_fixture(RemoteSpy::new());
        let without = operator_raw_call(
            &fixture.hub,
            "remote_call_mcp_tool",
            json!({ "workspace": "prod", "server": "db" }),
        );
        assert_eq!(
            without["structuredContent"]["error"]["code"],
            json!("MISSING_ARGUMENT"),
            "没有句柄就不起远端的 server：{without}"
        );
        let handle = begin(&fixture);
        let out = operator_raw_call(
            &fixture.hub,
            "remote_call_mcp_tool",
            json!({
                "workspace": "prod", "coding_handle": handle,
                "server": "db", "tool": "query", "arguments": { "sql": "select 1" }
            }),
        );
        assert_eq!(out["isError"], json!(false), "{out}");
        let calls = fixture.spy.calls();
        assert_eq!(calls[0]["name"], json!("call_mcp_tool"));
        assert_eq!(
            calls[0]["arguments"],
            json!({ "server": "db", "tool": "query", "arguments": { "sql": "select 1" } })
        );
    }

    /// 远端只在有 server 可转时才列这个工具。没列的时候，要说的是"那边没东西
    /// 可转"，不是"去升级 ccnm"。
    #[test]
    fn a_remote_with_nothing_to_relay_is_not_blamed_on_its_version() {
        let fixture = coding_fixture(RemoteSpy::new().without_tools(&["call_mcp_tool"]));
        let handle = begin(&fixture);
        let refused = operator_raw_call(
            &fixture.hub,
            "remote_call_mcp_tool",
            json!({ "workspace": "prod", "coding_handle": handle }),
        );
        assert_eq!(
            refused["structuredContent"]["error"]["code"],
            json!("REMOTE_TOOL_UNSUPPORTED")
        );
        let text = refused["content"][0]["text"].as_str().unwrap_or_default();
        assert!(text.contains("offers no MCP server to relay"), "{text}");
        assert!(!text.contains("Upgrade ccnm"), "{text}");
        assert!(fixture.spy.calls().is_empty());
    }

    // ---- 本机装好的 MCP server（RFC-0006）----

    use std::sync::atomic::{AtomicUsize, Ordering};

    /// 每开一条连接记一次数，连上的是内存里的 server（两个工具，调用回显参数）。
    struct Counting(Arc<AtomicUsize>);

    impl toexec_mcp::Open for Counting {
        fn open(
            &self,
            _server: &toexec_mcp::Server,
        ) -> Result<Box<dyn toexec_mcp::Transport>, toexec_mcp::Error> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(toexec_mcp::scripted::plain_server("2025-06-18")))
        }

        fn me(&self) -> (&str, &str) {
            ("gld-test", "0")
        }
    }

    /// 装了 context7 和 desktop-commander，开了 `on` 里那几个。
    fn relay_hub(on: &[&str], profile: &str) -> (Hub, Arc<AtomicUsize>, tempfile::TempDir) {
        crate::home::isolate_for_tests();
        let (dir, api) = workspace("api", &[]);
        let mut settings = AppSettings::default();
        settings.hub.members = vec![api.id.clone()];
        settings.hub.tool_profile = profile.into();
        settings.relayed_mcp_servers = on.iter().map(|name| name.to_string()).collect();
        let opened = Arc::new(AtomicUsize::new(0));
        let installed = Installed {
            servers: vec![
                crate::machine_mcp::relay::tests::server("context7", "npx"),
                crate::machine_mcp::relay::tests::server("desktop-commander", "npx"),
            ],
            ..Installed::default()
        };
        let hub = Hub::fixed(
            &settings.hub.clone(),
            Fixed {
                profiles: vec![api],
                remotes: Vec::new(),
                settings,
            },
        )
        .with_relay(Box::new(Counting(opened.clone())), installed);
        (hub, opened, dir)
    }

    fn relay_call(hub: &Hub, auth: &AuthContext, tool: &str, arguments: Value) -> Value {
        let (response, _) = hub.handle_request(
            auth,
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": tool, "arguments": arguments }
            }),
        );
        response["result"].clone()
    }

    fn listed(hub: &Hub) -> Vec<Value> {
        hub.list_tools()
    }

    fn named<'a>(tools: &'a [Value], name: &str) -> Option<&'a Value> {
        tools.iter().find(|tool| tool["name"] == json!(name))
    }

    #[test]
    fn the_relay_tools_show_up_only_when_a_server_is_turned_on() {
        let (hub, _, _dir) = relay_hub(&[], "compact");
        assert!(
            named(&listed(&hub), "list_mcp_tools").is_none(),
            "一个都没开就不列"
        );

        let (hub, opened, _dir) = relay_hub(&["context7"], "compact");
        let tools = listed(&hub);
        for name in ["list_mcp_tools", "call_mcp_tool", "read_mcp_result"] {
            let tool = named(&tools, name).unwrap_or_else(|| panic!("{name} 该列出来"));
            let required = tool["inputSchema"]["required"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            assert!(
                !required.contains(&json!("workspace")),
                "{name} 不属于任何工作区"
            );
        }
        let description = named(&tools, "list_mcp_tools").unwrap()["description"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(
            description.contains("context7 (local process)"),
            "{description}"
        );
        assert!(!description.contains("desktop-commander"), "没开的不能出现");
        let (init, _) = hub.handle_request(
            &caller(),
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
        );
        assert!(init["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("list_mcp_tools"));
        assert_eq!(opened.load(Ordering::SeqCst), 0, "列工具不起 server");
    }

    #[test]
    fn a_read_only_service_relays_nothing() {
        let (hub, opened, _dir) = relay_hub(&["context7"], "read-only");
        assert!(named(&listed(&hub), "call_mcp_tool").is_none());
        let refused = relay_call(
            &hub,
            &caller(),
            "call_mcp_tool",
            json!({ "server": "context7", "tool": "echo" }),
        );
        assert_eq!(
            refused["structuredContent"]["error"]["code"],
            json!("TOOL_NOT_ALLOWED")
        );
        assert_eq!(opened.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_relayed_call_needs_no_workspace_and_each_client_gets_its_own_server() {
        let (hub, opened, _dir) = relay_hub(&["context7"], "compact");
        let args = json!({ "server": "context7", "tool": "echo", "arguments": { "q": 1 } });
        let result = relay_call(&hub, &caller(), "call_mcp_tool", args.clone());
        assert_eq!(result["isError"], json!(false), "{result}");
        assert_eq!(result["content"][0]["text"], json!("{\"q\":1}"));
        relay_call(&hub, &caller(), "call_mcp_tool", args.clone());
        assert_eq!(opened.load(Ordering::SeqCst), 1, "同一个调用方复用一条");
        relay_call(&hub, &oauth_client("other"), "call_mcp_tool", args.clone());
        assert_eq!(opened.load(Ordering::SeqCst), 2, "另一个客户端另起一个");

        let off = relay_call(
            &hub,
            &caller(),
            "call_mcp_tool",
            json!({ "server": "desktop-commander", "tool": "start_process" }),
        );
        assert_eq!(
            off["structuredContent"]["error"]["code"],
            json!("MCP_SERVER_UNKNOWN"),
            "装了但没开的，和没装的一样"
        );

        update_fixed(&hub, |_, settings| settings.relayed_mcp_servers.clear());
        assert!(hub.relay.has_connection("context7", &caller().tag()));
        // 随便调一个别的工具，被关掉的 server 就跟着收了。
        call(&hub, LIST_WORKSPACES, json!({}));
        assert!(!hub.relay.has_connection("context7", &caller().tag()));
        let gone = relay_call(&hub, &caller(), "call_mcp_tool", args);
        assert_eq!(
            gone["structuredContent"]["error"]["code"],
            json!("MCP_SERVER_UNKNOWN"),
            "关掉之后下一次调用就不给了"
        );
        assert_eq!(opened.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn machine_mcp_discovery_and_execution_use_separate_capability_checks() {
        let (hub, opened, _dir) = relay_hub(&["context7"], "compact");
        let mut grant = caller().grant().unwrap().clone();
        grant.permissions.write = false;
        let reader =
            AuthContext::verified_mcp(HUB_SCOPE, grant, CredentialKind::Token, McpSubject::Token)
                .unwrap();
        let names = tool_names(&hub, &reader);
        assert!(names.iter().any(|name| name == machine_mcp::relay::LIST));
        assert!(!names.iter().any(|name| name == machine_mcp::relay::CALL));
        assert!(!names.iter().any(|name| name == work_sessions::TOOL));
        let (_, settings) = hub.snapshot().unwrap();
        let denied = hub.call_relay(
            &reader,
            machine_mcp::relay::CALL,
            &json!({"server":"context7","tool":"echo"}),
            &settings,
        );
        assert_eq!(
            denied["structuredContent"]["error"]["code"],
            "TOOL_NOT_ALLOWED"
        );
        assert_eq!(opened.load(Ordering::SeqCst), 0);

        // Actions 没有 grant，也不能因此继承服务权限。
        let actions = AuthContext::actions(
            "actions",
            "project",
            gld_policy::ActionsSubject::ApiKey,
            true,
        )
        .unwrap();
        assert!(actions.grant().is_none());
        assert!(!tool_names(&hub, &actions)
            .iter()
            .any(|name| machine_mcp::is_tool(name)));
        let denied = rpc(
            &hub,
            &actions,
            "tools/call",
            json!({"name":machine_mcp::relay::LIST,"arguments":{}}),
        );
        assert_eq!(denied["error"]["data"]["reason"], "unknown_tool");
        assert_eq!(opened.load(Ordering::SeqCst), 0);
    }

    // ---- grant：一把凭据只开几个项目（RFC-0007） ----

    fn granted(subject: McpSubject, ids: &[&str], read_only: bool) -> AuthContext {
        let kind = if matches!(&subject, McpSubject::OAuth { .. }) {
            CredentialKind::OAuth
        } else {
            CredentialKind::Token
        };
        AuthContext::verified_mcp(
            HUB_SCOPE,
            Grant {
                id: format!("g-{}", ids.join("-")),
                name: "alice".into(),
                scope: ProjectScope::Selected(ids.iter().map(|id| id.to_string()).collect()),
                permissions: GrantPermissions {
                    write: !read_only,
                    ..Default::default()
                },
                status: GrantStatus::Active,
            },
            kind,
            subject,
        )
        .unwrap()
    }

    fn bearer_grant(id: &str, ids: &[&str]) -> AuthContext {
        AuthContext::verified_mcp(
            HUB_SCOPE,
            Grant {
                id: id.into(),
                name: id.into(),
                scope: if ids.is_empty() {
                    ProjectScope::AllProjects
                } else {
                    ProjectScope::Selected(ids.iter().map(|id| id.to_string()).collect())
                },
                permissions: GrantPermissions {
                    write: true,
                    ..Default::default()
                },
                status: GrantStatus::Active,
            },
            CredentialKind::Token,
            McpSubject::Token,
        )
        .unwrap()
    }

    fn rpc(hub: &Hub, auth: &AuthContext, method: &str, params: Value) -> Value {
        hub.handle_request(
            auth,
            &json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }),
        )
        .0
    }

    fn tool_names(hub: &Hub, auth: &AuthContext) -> Vec<String> {
        rpc(hub, auth, "tools/list", json!({}))["result"]["tools"]
            .as_array()
            .expect("tools")
            .iter()
            .map(|tool| tool["name"].as_str().unwrap_or_default().to_string())
            .collect()
    }

    /// 范围外的项目当成不存在：不列、说明里没有、按名字或 id 调报的和不存在的一样，
    /// 候选里也没有它；AllProjects 明确授权的客户端看到全部。
    #[test]
    fn a_grant_sees_only_its_workspaces() {
        let fixture = fixture();
        let alice = granted(
            McpSubject::OAuth {
                client_id: "dcr-a".into(),
            },
            &[&fixture.api.id],
            false,
        );

        let listed = call_as(&fixture.hub, &alice, LIST_WORKSPACES, json!({}));
        assert_eq!(listed["count"], 1, "{listed}");
        assert!(!listed.to_string().contains("\"web\""), "{listed}");

        for selector in [fixture.web.id.as_str(), "web"] {
            let refused = call_as(
                &fixture.hub,
                &alice,
                "read_file",
                json!({ "workspace": selector, "path": "only-web.txt" }),
            );
            assert_eq!(
                refused["error"]["code"], "WORKSPACE_NOT_IN_HUB",
                "{refused}"
            );
            assert_eq!(
                refused["error"]["details"]["available"],
                json!([{ "id": fixture.api.id, "name": "api" }]),
                "候选里漏出了范围外的项目：{refused}"
            );
            assert!(!refused.to_string().contains("web page"), "{refused}");
        }
        let missing = call_as(&fixture.hub, &alice, "list_dir", json!({ "path": "." }));
        assert_eq!(missing["error"]["code"], "WORKSPACE_REQUIRED");
        assert!(!missing.to_string().contains(&fixture.web.id), "{missing}");

        let read = call_as(
            &fixture.hub,
            &alice,
            "read_file",
            json!({ "workspace": "api", "path": "only-api.txt" }),
        );
        assert_eq!(read["ok"], true, "{read}");

        let instructions = rpc(&fixture.hub, &alice, "initialize", json!({}))["result"]
            ["instructions"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(instructions.contains("api"), "{instructions}");
        assert!(!instructions.contains(&fixture.web.id), "{instructions}");

        let owner = call(&fixture.hub, LIST_WORKSPACES, json!({}));
        assert_eq!(owner["count"], 2, "服务凭据还是全部：{owner}");
    }

    /// 只读 grant：工具表里没有写和执行的，硬发也是 Unknown tool；读照常。
    #[test]
    fn a_read_only_grant_can_read_but_not_write_or_run() {
        let fixture = fixture();
        let viewer = granted(McpSubject::Token, &[&fixture.api.id], true);
        let names = tool_names(&fixture.hub, &viewer);
        for writer in ["exec_command", "apply_patch", "write_stdin", "kill_session"] {
            assert!(
                !names.iter().any(|name| name == writer),
                "{writer} 还在：{names:?}"
            );
        }
        assert!(names.iter().any(|name| name == "read_file"), "{names:?}");
        assert!(
            tool_names(&fixture.hub, &caller())
                .iter()
                .any(|name| name == "exec_command"),
            "服务凭据的工具表不受影响"
        );

        for (tool, args) in [
            ("exec_command", json!({ "workspace": "api", "cmd": "pwd" })),
            (
                "apply_patch",
                json!({ "workspace": "api", "patch": "*** Begin Patch\n*** Add File: x.txt\n+x\n*** End Patch" }),
            ),
        ] {
            let refused = rpc(
                &fixture.hub,
                &viewer,
                "tools/call",
                json!({ "name": tool, "arguments": args }),
            );
            assert_eq!(
                refused["error"]["data"]["reason"], "unknown_tool",
                "{refused}"
            );
        }
        assert!(!fixture.api.path.is_empty());
        assert!(
            !std::path::Path::new(&fixture.api.path)
                .join("x.txt")
                .exists(),
            "只读 grant 写进了文件"
        );

        let read = call_as(
            &fixture.hub,
            &viewer,
            "read_file",
            json!({ "workspace": "api", "path": "only-api.txt" }),
        );
        assert_eq!(read["ok"], true, "{read}");
        let context = call_as(
            &fixture.hub,
            &viewer,
            WORKSPACE_CONTEXT,
            json!({ "workspace": "api" }),
        );
        assert!(
            !context["tools"].to_string().contains("exec_command"),
            "workspace_context 报了调不了的工具：{context}"
        );
    }

    /// 未授予 machine_mcp 服务能力的 grant 不列中继工具，硬发也不会启动 server。
    #[test]
    fn a_grant_gets_no_machine_mcp_relay() {
        let (hub, opened, _dir) = relay_hub(&["context7"], "compact");
        let alice = bearer_grant("g1", &[]);
        let names = tool_names(&hub, &alice);
        assert!(
            !names.iter().any(|name| name == "call_mcp_tool"),
            "{names:?}"
        );
        let refused = rpc(
            &hub,
            &alice,
            "tools/call",
            json!({ "name": "call_mcp_tool", "arguments": { "server": "context7", "tool": "echo" } }),
        );
        assert_eq!(
            refused["error"]["data"]["reason"], "unknown_tool",
            "{refused}"
        );
        assert_eq!(opened.load(Ordering::SeqCst), 0);
        let instructions =
            rpc(&hub, &alice, "initialize", json!({}))["result"]["instructions"].to_string();
        assert!(!instructions.contains("call_mcp_tool"), "{instructions}");
        assert!(
            named(&listed(&hub), "call_mcp_tool").is_some(),
            "服务凭据照旧有"
        );
    }

    /// 按 grant 过滤成员之后不能拿过滤后的名单去判"谁离开了"：那会把范围外成员当成
    /// 移走了、停掉服务凭据在它上面起的命令。
    #[test]
    fn a_grant_call_does_not_stop_commands_in_other_workspaces() {
        let fixture = fixture();
        let started = call(
            &fixture.hub,
            "exec_command",
            json!({
                "workspace": "web",
                "cmd": "python3 -c \"import time; time.sleep(5)\"",
                "yield_time_ms": 0,
                "timeout_ms": 10_000
            }),
        );
        assert_eq!(started["ok"], true, "{started}");
        let session_id = started["session_id"].as_str().expect("session").to_string();
        let output_ref = started["output_refs"]["stdout"]
            .as_str()
            .expect("ref")
            .to_string();

        let alice = bearer_grant("g1", &[&fixture.api.id]);
        call_as(&fixture.hub, &alice, LIST_WORKSPACES, json!({}));
        call_as(
            &fixture.hub,
            &alice,
            "read_file",
            json!({ "workspace": "api", "path": "only-api.txt" }),
        );

        let still = call(
            &fixture.hub,
            "read_output",
            json!({ "workspace": "web", "output_ref": output_ref }),
        );
        assert_eq!(still["ok"], true, "{still}");
        assert_ne!(still["status"], "killed", "{still}");
        call(
            &fixture.hub,
            "kill_session",
            json!({ "workspace": "web", "session_id": session_id }),
        );
    }

    /// 两把 grant 都开了 api、都是 bearer：它们是两个主体，命令会话互相看不见。
    #[test]
    fn two_grants_on_one_workspace_do_not_share_command_sessions() {
        let fixture = fixture();
        let (alpha, beta) = (
            bearer_grant("g-alpha", &[&fixture.api.id]),
            bearer_grant("g-beta", &[&fixture.api.id]),
        );
        let started = call_as(
            &fixture.hub,
            &alpha,
            "exec_command",
            json!({
                "workspace": "api",
                "cmd": "python3 -c \"import time; time.sleep(5)\"",
                "yield_time_ms": 0,
                "timeout_ms": 10_000
            }),
        );
        let session_id = started["session_id"].as_str().expect("session").to_string();
        let output_ref = started["output_refs"]["stdout"]
            .as_str()
            .expect("ref")
            .to_string();
        let stolen = call_as(
            &fixture.hub,
            &beta,
            "read_output",
            json!({ "workspace": "api", "output_ref": output_ref }),
        );
        assert_eq!(stolen["error"]["code"], "SESSION_NOT_FOUND", "{stolen}");
        let owner = call(
            &fixture.hub,
            "read_output",
            json!({ "workspace": "api", "output_ref": output_ref }),
        );
        assert_eq!(
            owner["error"]["code"], "SESSION_NOT_FOUND",
            "服务凭据也不是同一个主体：{owner}"
        );
        call_as(
            &fixture.hub,
            &alpha,
            "kill_session",
            json!({ "workspace": "api", "session_id": session_id }),
        );
    }

    #[test]
    fn selected_and_all_grants_get_the_same_scoped_ccnm_writer() {
        let fixture = coding_fixture(RemoteSpy::new());
        let selected = bearer_grant("selected", &[&fixture.remote.id]);
        let all = bearer_grant("all", &[]);
        for holder in [&selected, &all] {
            assert!(tool_names(&fixture.hub, holder)
                .iter()
                .any(|name| name == remote_tools::CODING_BEGIN));
            let call = |name, args| call_as(&fixture.hub, holder, name, args);
            let opened = call(remote_tools::CODING_BEGIN, json!({"workspace":"prod"}));
            let handle = opened["coding_handle"].as_str().expect("有效写句柄");
            let closed = call(
                remote_tools::CODING_END,
                json!({"workspace":"prod","coding_handle": handle}),
            );
            assert_eq!(closed["closed"], true);
        }
        assert_eq!(fixture.spy.opens(), 2);
    }

    /// 项目关闭 confine-reads 时拒绝 MCP grant，本机操作员仍可使用。
    #[test]
    fn a_grant_cannot_use_a_workspace_that_reads_outside_itself() {
        let fixture = fixture();
        update_fixed(&fixture.hub, |profiles, _| {
            for profile in profiles.iter_mut().filter(|profile| profile.name == "api") {
                profile.runtime.confine_reads = false;
            }
        });
        let alice = granted(McpSubject::Token, &[&fixture.api.id], true);
        let refused = call_as(
            &fixture.hub,
            &alice,
            "read_file",
            json!({ "workspace": "api", "path": "only-api.txt" }),
        );
        assert_eq!(
            refused["error"]["code"], "GRANT_NEEDS_CONFINED_READS",
            "{refused}"
        );
        let owner = operator_call(
            &fixture.hub,
            "read_file",
            json!({ "workspace": "api", "path": "only-api.txt" }),
        );
        assert_eq!(owner["ok"], true, "{owner}");
    }

    /// 只读 grant 调 server_info，报的工具里不能有它调不了的（模型会照着去试）。
    #[test]
    fn server_info_reports_only_what_a_read_only_grant_can_call() {
        let fixture = fixture();
        let viewer = granted(McpSubject::Token, &[&fixture.api.id], true);
        let info = call_as(
            &fixture.hub,
            &viewer,
            "server_info",
            json!({ "workspace": "api" }),
        );
        let tools = info["tools"].as_array().unwrap_or_else(|| panic!("{info}"));
        assert!(!tools.iter().any(|name| name == "exec_command"), "{info}");
        assert_eq!(info["tool_count"], json!(tools.len()));
        let owner = call(&fixture.hub, "server_info", json!({ "workspace": "api" }));
        assert!(
            owner["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|name| name == "exec_command"),
            "{owner}"
        );
    }

    #[test]
    fn list_workspaces_marks_local_workspaces_whose_directory_is_missing() {
        let fixture = fixture();
        std::fs::remove_dir_all(&fixture.web.path).expect("remove web dir");
        let listed = call(&fixture.hub, LIST_WORKSPACES, json!({}));
        let workspaces = listed["workspaces"].as_array().expect("workspaces");
        let api = workspaces
            .iter()
            .find(|item| item["name"] == "api")
            .expect("api");
        let web = workspaces
            .iter()
            .find(|item| item["name"] == "web")
            .expect("web");
        assert!(
            api.get("available").is_none(),
            "正常目录不额外报 available：{api}"
        );
        assert_eq!(
            web["available"],
            json!(false),
            "缺失目录应标记 available=false：{web}"
        );
    }
}
