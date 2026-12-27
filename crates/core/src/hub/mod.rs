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
mod inventory;
mod local;
mod native;
#[cfg(test)]
mod node_transport_tests;
mod remote;
#[cfg(feature = "tunnels")]
pub mod runtime;
mod schema;
#[cfg(test)]
mod tests;
mod work_sessions;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use gld_policy::{CallerIdentity, McpSubject};
use serde_json::{json, Value};

use crate::agent_context::render_skill_catalog_for_profile;
use crate::auth::AuthContext;
use crate::bridge::member::CcnmMember;
#[cfg(any(test, feature = "ccnm-bridge"))]
use crate::bridge::member::Mode;
#[cfg(feature = "ccnm-bridge")]
use crate::bridge::peer::PeerError;
#[cfg(feature = "ccnm-bridge")]
use crate::bridge::session::CodingError;
#[cfg(all(test, feature = "ccnm-bridge"))]
use crate::bridge::session::Open;
#[cfg(feature = "ccnm-bridge")]
use crate::bridge::tools::{self as remote_tools, RemoteTool};
use crate::data::DataStore;
#[cfg(feature = "machine-mcp")]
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
        #[cfg(feature = "tunnels")]
        "frp" => return crate::tunnel::standalone::frp_public_base(&frp_spec(hub), settings),
        #[cfg(not(feature = "tunnels"))]
        "frp" => return String::new(),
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
#[cfg(feature = "tunnels")]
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

pub use inventory::known_owner_keys;
pub(crate) use local::context_fingerprint;
use {inventory::*, remote::*, schema::*};

#[cfg(feature = "machine-mcp")]
type HubRelay = Relay;

#[cfg(not(feature = "machine-mcp"))]
struct HubRelay;

#[cfg(not(feature = "machine-mcp"))]
impl HubRelay {
    fn new() -> Self {
        Self
    }

    fn holds_state(&self) -> bool {
        false
    }

    fn retain(&self, _on: &[String]) {}

    fn close_all(&self) {}
}

fn is_machine_mcp_tool(name: &str) -> bool {
    #[cfg(feature = "machine-mcp")]
    {
        machine_mcp::is_tool(name)
    }
    #[cfg(not(feature = "machine-mcp"))]
    {
        let _ = name;
        false
    }
}

fn is_machine_mcp_call_tool(name: &str) -> bool {
    #[cfg(feature = "machine-mcp")]
    {
        name == machine_mcp::relay::CALL
    }
    #[cfg(not(feature = "machine-mcp"))]
    {
        let _ = name;
        false
    }
}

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

/// 节点服务未运行、登记表不可读或宿主管道在发送前就已不可用：请求确定未发出，可稍后重试。
pub fn node_registry_unavailable(message: &str) -> Value {
    plain_result(tool_err(WorkspaceError::Tool {
        code: "NODE_REGISTRY_UNAVAILABLE",
        message: format!("The native node service is unavailable; nothing was sent: {message}"),
        category: "runtime",
        retryable: true,
    }))
}

/// 调用方身份缺失节点转发授权或授权不再有效：请求未发出，重试无益。
pub fn node_auth_required(message: &str) -> Value {
    plain_result(tool_err(WorkspaceError::Tool {
        code: "NODE_AUTH_REQUIRED",
        message: format!(
            "No grant authority for this project operation; nothing was sent: {message}"
        ),
        category: "runtime",
        retryable: false,
    }))
}

/// 请求已进入宿主转发或节点等待阶段但未拿到有效回复：调用可能已在节点执行，不自动重发。
pub fn node_outcome_unknown(message: &str) -> Value {
    plain_result(tool_err(WorkspaceError::Tool {
        code: "NODE_OUTCOME_UNKNOWN",
        message: format!(
            "The connection failed before a valid reply arrived. The outcome is unknown; the request was not replayed: {message}"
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
    relay: HubRelay,
    /// 测试用：不读这台机器的 `~/.claude.json`，用给定的一份；也不真起进程。
    #[cfg(all(test, feature = "machine-mcp"))]
    installed: Option<Installed>,
    #[cfg(all(test, feature = "machine-mcp"))]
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
    #[cfg(all(test, feature = "ccnm-bridge"))]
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
            relay: HubRelay::new(),
            #[cfg(all(test, feature = "machine-mcp"))]
            installed: None,
            #[cfg(all(test, feature = "machine-mcp"))]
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
            None => node_registry_unavailable("服务没在跑"),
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
        if is_machine_mcp_tool(canonical) {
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
    #[cfg(all(test, feature = "machine-mcp"))]
    fn with_relay(mut self, opener: Box<dyn toexec_mcp::Open>, installed: Installed) -> Self {
        self.opener = Some(opener);
        self.installed = Some(installed);
        self
    }

    #[cfg(not(feature = "machine-mcp"))]
    fn call_relay(
        &self,
        _auth: &AuthContext,
        tool: &str,
        _args: &Value,
        _settings: &AppSettings,
    ) -> Value {
        plain_result(tool_err(WorkspaceError::Tool {
            code: "CAPABILITY_UNAVAILABLE",
            message: format!("{tool} is disabled in this build (feature `machine-mcp` is off)."),
            category: "capability",
            retryable: false,
        }))
    }

    #[cfg(feature = "machine-mcp")]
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
        if is_machine_mcp_tool(canonical) {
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
        if is_remote_session_tool(canonical) {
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
        match (find_remote_tool(canonical), member) {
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
}

fn plain_result(structured: Value) -> Value {
    wrap_mcp_tool_result("", &json!({}), structured)
}
