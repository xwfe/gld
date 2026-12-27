//! `gld-core`：Workspace-first 的 MCP / GPT Actions 运行时内核。
//!
//! 这一层不知道命令行、守护进程或任何 UI 的存在。它只提供：
//!
//! - [`tools`]：统一工具内核（文件 / Patch / 命令 / Git / History / Planning）；
//! - [`mcp`]：MCP 应用消息分发，HTTP 入口由宿主绑定；
//! - [`auth`]：主体模型、持久凭据、客户端注册表；OAuth HTTP 会话由宿主处理；
//! - [`tunnel`]：FRP / Cloudflare 等隧道工具与配置接入；
//! - [`runtime`]：应用侧监听配置/状态接口和启停协调；真实监听资源由宿主持有；
//! - [`app`]：面向调用方的应用服务层（工作区、密钥、设置、启停），
//!   命令行与守护进程都只通过它操作状态。
//!
//! 所有持久化数据都放在 [`home::data_home`] 返回的目录下（默认 `~/.config/gld`，
//! 可用环境变量 `GLD_HOME` 覆盖）。

/// 构建那一刻 HEAD 指着的提交（`build.rs` 嵌进来的，12 位）。从 tarball 编译、`.git` 不在、
/// 机器上没装 git，就是 `None`：**说不知道，不拿版本号顶替**。`gld --version` 和
/// `server_info` 的 `build_commit` 都读它。
pub const BUILD_COMMIT: Option<&str> = option_env!("GLD_BUILD_COMMIT");

pub mod agent_context;
pub mod agents;
#[cfg(feature = "app-facade")]
pub mod app;
pub mod async_rt;
pub mod auth;
pub mod bridge;
pub mod capabilities;
#[cfg(feature = "machine-mcp")]
pub mod computer;
pub mod data;
pub mod diagnosis;
pub mod error;
pub mod generation;
pub mod harness;
#[cfg(feature = "app-facade")]
pub mod health;
pub mod home;
pub mod hub;
pub mod local_network;
pub mod logs;
#[cfg(feature = "machine-mcp")]
pub mod machine_mcp;
pub(crate) mod managed_workspaces;
pub mod mcp;
pub mod nodes;
pub mod planning;
pub mod platform;
mod private_file;
#[cfg(feature = "app-facade")]
pub mod runtime;
pub mod secret;
pub mod settings;
pub mod tools;
#[cfg(feature = "tunnels")]
pub mod tunnel;
pub mod usage;
pub mod workspace;

pub use error::{AppError, AppResult};
pub use gld_runtime::path_clean::display_plain_path;

/// 当前 crate 版本；MCP `serverInfo.version` 与命令行 `--version` 共用。
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// id 的短形式，给人看的：像 git 的短 commit hash，取前 8 位。
///
/// 工作区和 FRP 配置的 id 都是 32 位十六进制，整串打出来会把同一行里真正
/// 有用的信息（名称、路径、状态）挤到看不见。短 id 能直接当参数用——
/// `-w`、`gld destroy`、`mcp.frp-profile=` 都支持 ≥4 位的 id 前缀。
///
/// 只用于显示。`--json` 里始终给完整 id：脚本要拿它做精确匹配。
pub fn short_id(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}
