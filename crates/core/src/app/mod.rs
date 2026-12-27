//! 应用服务层：所有“对状态做点什么”的入口。
//!
//! 工作区、密钥和设置由 [`App`] 的应用用例维护；监听资源与执行位置由宿主显式装配。
//! 直连模式调用本地入口，守护进程将执行请求送到对应执行代，不在失败时回退本地。
//!
//! 每个子模块对应一组用例：
//!
//! | 模块 | 用例 |
//! | --- | --- |
//! | [`workspace`] | 工作区增删改查、按 id / 名称 / 路径 / 当前目录定位 |
//! | [`runtime`] | 启动 / 停止 / 重启 MCP 与 Actions，恢复上次运行状态 |
//! | [`tunnel`] | 隧道启停、测试、frpc 配置片段 |
//! | [`gateway`] | 全局共享公网入口 |
//! | [`hub`] | 聚合入口：一条 MCP 连接访问多个工作区 |
//! | [`secrets`] | 工作区 / 共享密钥，变更后自动重启相关服务 |
//! | [`settings`] | 代理、下载镜像、FRP 服务器配置、全局运行时设置 |
//! | [`logs`] | 读取工作区日志尾部 |
//! | [`planning`] | Goal / Plan / 模式切换与人工验收 |
//! | [`inspect`] | 健康检查、历史会话、Token 用量、Agent 上下文扫描 |
//! | [`software`] | frpc / cloudflared 的安装与卸载 |
//! | [`tools`] | 直接调用工具内核（命令行验证 AI 侧行为） |
//! | [`doctor`] | 配置体检：把“哪里配错了”变成一条条可执行的修复建议 |
//! | [`agents`] | 委派任务：本机看、放行、拒绝、停（RFC-0009） |

mod agents;
mod desktop;
mod doctor;
mod gateway;
mod grant;
mod hub;
mod inspect;
mod logs;
mod mcp;
mod planning;
mod prune;
mod runtime;
mod secrets;
mod settings;
mod state;
mod tools;
mod tunnel;
mod workspace;
mod workspace_fields;

pub use desktop::{
    allows_screen_capture, capture_check, desktop_status, DesktopStatus, DESKTOP_SCOPE,
    GRAPHICAL_SESSION,
};
pub use doctor::{
    config_checks, port_check, service_checks, service_port_check, software_check, tunnel_check,
    Diagnosis, DoctorCheck, DoctorLevel, PortOccupant, SecretLookup, SERVICE_SCOPE,
};
pub use grant::{
    CreateGrantSpec, GrantCreate, GrantCredentialDto, GrantDto, GrantIssued, GrantRemoved,
    GrantViaDto, TunnelBindingDto, TunnelUnboundDto, DEFAULT_SUPERASSISTANT_ORIGIN,
};
pub use hub::{CcnmMemberSpec, HubMemberDto, HubMembershipChange, HubStatusDto};
pub use logs::LogChunk;
pub use mcp::{McpServerDto, McpServersDto, McpTestDto};
pub use planning::PlanStepUpdate;
pub use prune::{directory_is_gone, Leftover, MissingProject, PruneFailure, PruneReport};
pub use runtime::{RunningService, ServiceOverview};
pub use secrets::{reads_from_shared_pool, SHARED_SECRET_KEYS, WORKSPACE_SECRET_KEYS};
pub use settings::{FrpProfileDto, GlobalRuntimeSettingsDto};
pub use state::App;
pub use tunnel::TunnelTestResult;
pub use workspace::{
    EnsuredWorkspace, RestartFailure, WorkspaceCreateOptions, WorkspaceTarget, WorkspaceUpdate,
};
pub use workspace_fields::{actions_field_suffixes, workspace_field_catalog, WorkspaceFieldDoc};
