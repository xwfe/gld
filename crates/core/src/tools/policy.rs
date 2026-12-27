use std::collections::HashSet;
use std::path::{Component, Path};

use serde_json::Value;

use crate::tools::command_spec::CommandSpec;
use crate::tools::workspace::Workspace;
use crate::workspace::ActionsConfig;

use super::registry::is_allowed_tool;

static NETWORK_COMMAND_PATTERN: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
static DANGEROUS_COMMAND_PATTERN: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
static INTERPRETER_MUTATION_PATTERN: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();

const BASIC_READ_ONLY_COMMANDS: &[&str] = &[
    "pwd", "ls", "dir", "cat", "head", "tail", "grep", "find", "which", "echo",
];

const DEFAULT_ALLOWED_COMMANDS: &[&str] = &[
    "pytest",
    "python",
    "python3",
    "npm",
    "npx",
    "node",
    "pnpm",
    "yarn",
    "make",
    "mvn",
    "mvnw",
    "gradle",
    "gradlew",
    "cargo",
    // cargo 本来就能编译、运行任意代码，rustc 不多开一类风险；缺了它，接手 Rust 项目时
    // 连 `rustc --version` 都被拒（2026-10-07 ChatGPT 实测，审查 §14）。
    "rustc",
    "go",
    "ruff",
    "mypy",
    "eslint",
    "tsc",
    "msbuild",
    "dotnet",
    "deno",
    "bun",
    "ruby",
    "java",
    "javac",
    "cmake",
    "clang",
    "gcc",
    "g++",
    "git",
    "cmd",
    "powershell",
    "pwsh",
];

/// `command-policy=all` 的项目，AI 每次连上、每次进这个项目都会读到这一句。ChatGPT、Grok、Gemini 这些网页
/// 自己不会弹警告，风险只能靠 AI 转告用户（审查 §60）。
pub const ALLOW_ALL_NOTICE: &str = "The user set this workspace to allow all commands (command-policy=all): exec_command skips the command allowlist and the confirm=true checks for installs and dangerous commands, and runs with the user's own account and permissions. When you start working here, tell the user this is on; before anything destructive, irreversible, installing or reaching outside the workspace, say what you will run.";

/// 放行模式下，一条命令要是按默认关卡会被拦，回包里附这一句。
pub const ALLOW_ALL_BYPASS_NOTE: &str = "This ran only because the user set this workspace to allow all commands (command-policy=all); the default policy would have stopped it (see code and message). Tell the user what you ran, especially if it installed or deleted something or touched files outside the workspace.";

const ACTIONS_CONFIG_SOURCE: &str = "actions config (allowed_commands)";

#[derive(Debug, Clone)]
pub struct PolicySettings {
    pub allowed_commands: HashSet<String>,
    pub workspace_local_entries: bool,
    pub workspace_script_extensions: HashSet<String>,
    pub max_patch_bytes: usize,
    pub permission_mode: String,
    /// 读工具是否只许读 Workspace 内。默认 true，见 `Workspace::confine_reads`。
    pub confine_reads: bool,
    /// 白名单是怎么来的：`defaults`（没配）、`defaults_plus_configured`
    /// （配了、是追加）、`only`（配了 `only:`，只允许这些）。
    ///
    /// 合并之后光看 `allowed_commands` 是分不出这三种的，而它们对"我该不该
    /// 请用户改配置"的答案完全不同，预检要把这件事说出来（审查 C02）。
    pub allowlist_mode: &'static str,
    /// 这份策略是从哪儿来的。
    pub config_source: &'static str,
    /// 项目的 `command-policy`：`guarded`（默认）或 `all`。all 时 [`validate_command_for_workspace`] 只留技术上的约束
    /// 和删 `.git` 的保护，白名单、`confirm=true` 这些限制类关卡都不拦。
    pub command_policy: &'static str,
}

impl Default for PolicySettings {
    fn default() -> Self {
        Self {
            allowed_commands: default_allowed_command_set(),
            workspace_local_entries: true,
            workspace_script_extensions: default_workspace_script_extension_set(),
            max_patch_bytes: 200_000,
            permission_mode: "trusted".into(),
            confine_reads: true,
            allowlist_mode: "defaults",
            config_source: "built-in defaults",
            command_policy: "guarded",
        }
    }
}

/// 配置字符串对应哪种白名单模式。见 [`merge_default_allowed_commands`]。
fn allowlist_mode(configured: &str) -> &'static str {
    let trimmed = configured.trim();
    if trimmed.starts_with(ONLY_PREFIX) {
        "only"
    } else if trimmed.is_empty() {
        "defaults"
    } else {
        "defaults_plus_configured"
    }
}

impl PolicySettings {
    pub fn from_runtime(runtime: &crate::workspace::RuntimeConfig) -> Self {
        Self {
            allowed_commands: merge_default_allowed_commands(&runtime.allowed_commands),
            workspace_local_entries: runtime.workspace_local_entries,
            workspace_script_extensions: parse_workspace_script_extensions(
                &runtime.workspace_script_extensions,
            ),
            max_patch_bytes: 200_000,
            permission_mode: runtime.permission_mode.clone(),
            confine_reads: runtime.confine_reads,
            allowlist_mode: allowlist_mode(&runtime.allowed_commands),
            config_source: "workspace config (mcp.allowed-commands)",
            command_policy: if runtime.command_policy == "all" {
                "all"
            } else {
                "guarded"
            },
        }
    }

    pub fn from_actions_config(actions: &ActionsConfig) -> Self {
        Self {
            allowed_commands: merge_default_allowed_commands(&actions.allowed_commands),
            workspace_local_entries: true,
            workspace_script_extensions: default_workspace_script_extension_set(),
            max_patch_bytes: actions.max_patch_bytes as usize,
            permission_mode: actions.permission_mode.clone(),
            confine_reads: actions.confine_reads,
            allowlist_mode: allowlist_mode(&actions.allowed_commands),
            config_source: ACTIONS_CONFIG_SOURCE,
            command_policy: if actions.command_policy == "all" {
                "all"
            } else {
                "guarded"
            },
        }
    }

    pub fn network_allowed(&self) -> bool {
        self.permission_mode == "trusted" || self.permission_mode == "dangerous"
    }

    /// 用户把这个项目设成了"命令一律放行"。
    pub fn allows_all_commands(&self) -> bool {
        self.command_policy == "all"
    }

    /// 同一份策略按默认关卡判：放行模式下拿它看"要是没放开，这条会不会被拦"，好告诉 AI 它绕过了什么。
    pub fn guarded(&self) -> Self {
        Self {
            command_policy: "guarded",
            ..self.clone()
        }
    }
}

/// 策略为什么不让这一步过。
///
/// 拆成枚举，而不是让调用方去错误消息里找关键词：消息是写给人看的，改一个
/// 字就能让 `message.contains("allowlisted")` 这种判断悄悄失效，而它背后是
/// "这次到底是哪条规则拒的"——预检和真实执行必须给出同一个答案（审查 F、C02）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyReason {
    MissingCommand,
    /// `cmd` 和 `argv` 同时给了。不猜哪个算数。
    ConflictingCommandForms,
    CommandTooLong,
    ExternalExecution,
    WorkdirOutsideWorkspace,
    ShellSyntaxRejected,
    ProtectedRepositoryAsset,
    WorkspacePathProtected,
    ConfirmationRequired,
    NetworkBlocked,
    InvalidSyntax,
    CommandNotAllowlisted,
    /// `ssh` / `scp` 这类直连远端的命令。
    RemoteShellNotAllowed,
    /// `gh` 的这个子命令在 guarded 模式下不允许（凭据读取、不可逆删除、任意 `gh api` 或未收录子命令）。
    GithubCommandNotAllowed,
    EnvironmentNotAllowed,
    TimeoutTooLong,
    PatchMissing,
    PatchTooLarge,
    ToolNotExposed,
}

impl PolicyReason {
    /// 报给客户端的错误码。
    pub fn code(self) -> &'static str {
        match self {
            Self::ExternalExecution => "EXTERNAL_EXECUTION_NOT_ALLOWED",
            Self::ProtectedRepositoryAsset => "PROTECTED_REPOSITORY_ASSET",
            Self::WorkspacePathProtected => "WORKSPACE_PATH_PROTECTED",
            Self::ConfirmationRequired => "DANGEROUS_OPERATION_REQUIRES_CONFIRMATION",
            _ => "POLICY_REJECTED",
        }
    }

    /// 机器可读的原因，放在 `details.reason` 和预检结果的 `rule` 里。
    pub fn slug(self) -> &'static str {
        match self {
            Self::MissingCommand => "missing_command",
            Self::ConflictingCommandForms => "conflicting_command_forms",
            Self::CommandTooLong => "command_too_long",
            Self::ExternalExecution => "external_execution",
            Self::WorkdirOutsideWorkspace => "workdir_outside_workspace",
            Self::ShellSyntaxRejected => "shell_syntax_rejected",
            Self::ProtectedRepositoryAsset => "protected_repository_asset",
            Self::WorkspacePathProtected => "workspace_path_protected",
            Self::ConfirmationRequired => "confirmation_required",
            Self::NetworkBlocked => "network_blocked",
            Self::InvalidSyntax => "invalid_command_syntax",
            Self::CommandNotAllowlisted => "command_not_allowlisted",
            Self::RemoteShellNotAllowed => "remote_shell_not_allowed",
            Self::GithubCommandNotAllowed => "github_command_not_allowed",
            Self::EnvironmentNotAllowed => "environment_not_allowed",
            Self::TimeoutTooLong => "timeout_too_long",
            Self::PatchMissing => "patch_missing",
            Self::PatchTooLarge => "patch_too_large",
            Self::ToolNotExposed => "tool_not_exposed",
        }
    }

    /// 下一步该做什么。不建议"换个解释器再试"这种绕过办法。
    pub fn suggestion(self) -> &'static str {
        match self {
            Self::MissingCommand => "给 cmd（一行命令）或 argv（程序 + 参数逐格给），二选一",
            Self::ConflictingCommandForms => {
                "cmd 和 argv 只给一个：一行命令用 cmd，参数里带引号、换行或 | 的用 argv"
            }
            Self::CommandTooLong => "命令行最长 4000 字节：脚本先用 apply_patch 存成工作区里的文件再跑，大段数据用 exec_command 的 stdin 传",
            Self::ExternalExecution => "把 filesystem_scope 设为 workspace，在当前 Workspace 内执行",
            Self::WorkdirOutsideWorkspace => "workdir 只能是 Workspace 内的相对路径",
            Self::ShellSyntaxRejected => {
                "移除未加引号的 shell 操作符；引号内的程序参数可以保留。需要管道或重定向时，写成工作区里的脚本再执行"
            }
            Self::ProtectedRepositoryAsset => {
                "不要经命令删除或写入 .git/.github：仓库状态用 git 命令改，.github 下的文件用 apply_patch；会让 git 跑别的程序的配置只有用户自己在终端里能配"
            }
            Self::WorkspacePathProtected => "子进程只能写 Workspace 内的路径",
            Self::ConfirmationRequired => "让用户确认这次危险操作，再带 confirm=true 重试",
            Self::NetworkBlocked => {
                "safe 模式不放行联网命令，confirm=true 解不开；需要联网请用户改配置：gld set <项目> permission-mode=trusted"
            }
            Self::InvalidSyntax => "命令的引号没有配对，按 shell 词法修好再发",
            Self::CommandNotAllowlisted => {
                "改用已获准的命令或对应的只读工具；确需放开时 confirm=true 解不开，只能请用户改配置，check_command 回包的 config_command 是现成命令"
            }
            Self::RemoteShellNotAllowed => {
                "远端机器上的事走已登记的 hub / ccnm 远端成员；确实要从这台机器直连，得由用户把它加进白名单，那等于放开任意远端 shell，gld 不限制目标"
            }
            Self::GithubCommandNotAllowed => {
                "guarded 模式下 gh 放行只读诊断，日常写操作（如 repo create、pr create、issue create、run rerun/cancel、release create）需用户确认后带 confirm=true（或配 allowed-commands+=gh:write 免确认）；凭据、删除和 gh api 等高危操作请用户自己在终端做"
            }
            Self::EnvironmentNotAllowed => "环境变量只能由服务端配置，不能随调用传入",
            Self::TimeoutTooLong => "timeout_ms 普通命令最多 10 分钟；dev server 这类要一直开着的，带上 service_port 最多 1 小时",
            Self::PatchMissing => "patch 必须是非空字符串",
            Self::PatchTooLarge => "补丁超过上限，拆成几批提交",
            Self::ToolNotExposed => "这个工具在当前 profile 里没有暴露",
        }
    }

    /// 是不是"等用户点头就能过"，而不是"这条路走不通"。
    pub fn needs_approval(self) -> bool {
        matches!(self, Self::ConfirmationRequired)
    }
}

#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct PolicyError {
    pub reason: PolicyReason,
    pub message: String,
}

impl PolicyError {
    pub fn new(reason: PolicyReason, message: impl Into<String>) -> Self {
        Self {
            reason,
            message: message.into(),
        }
    }
}

impl From<crate::tools::command_spec::CommandSpecError> for PolicyError {
    fn from(error: crate::tools::command_spec::CommandSpecError) -> Self {
        use crate::tools::command_spec::CommandSpecReason;

        let reason = match error.reason {
            CommandSpecReason::MissingCommand => PolicyReason::MissingCommand,
            CommandSpecReason::ConflictingCommandForms => PolicyReason::ConflictingCommandForms,
            CommandSpecReason::InvalidSyntax => PolicyReason::InvalidSyntax,
            CommandSpecReason::CommandTooLong => PolicyReason::CommandTooLong,
        };
        Self::new(reason, error.message)
    }
}

/// 配成"只允许这些"的前缀。见 [`merge_default_allowed_commands`]。
pub const ONLY_PREFIX: &str = "only:";

pub fn parse_allowed_commands(configured: &str) -> HashSet<String> {
    let trimmed = configured.trim();
    let only = trimmed.starts_with(ONLY_PREFIX);
    let listed = trimmed.strip_prefix(ONLY_PREFIX).unwrap_or(trimmed).trim();
    // 什么都没配 = 没表态，用默认白名单。写了 `only:` 而列表是空的 = 表了态
    // 「只允许我列的这些」，那就一个都不加——**不能**因为列表空了就回到默认
    // 全集，那是把一个想收紧权限的配置放到最大（审查 C03）。基础诊断命令
    // 两种写法下都保留，所以"收紧到极限"也还能看清楚工作区长什么样。
    if listed.is_empty() && !only {
        return default_allowed_command_set();
    }
    let mut commands: HashSet<String> = listed
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    // 基础诊断命令是工作区可用性的最低保障，不应因 Actions 配置遗漏而失效。
    commands.extend(BASIC_READ_ONLY_COMMANDS.iter().map(|s| s.to_string()));
    commands
}

pub fn parse_workspace_script_extensions(configured: &str) -> HashSet<String> {
    let mut extensions = configured
        .split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| {
            if value.starts_with('.') {
                value.to_ascii_lowercase()
            } else {
                format!(".{}", value.to_ascii_lowercase())
            }
        })
        .collect::<HashSet<_>>();
    if extensions.is_empty() {
        extensions = default_workspace_script_extension_set();
    }
    extensions
}

fn default_allowed_command_set() -> HashSet<String> {
    DEFAULT_ALLOWED_COMMANDS
        .iter()
        .map(|s| s.to_string())
        .chain(BASIC_READ_ONLY_COMMANDS.iter().map(|s| s.to_string()))
        .collect()
}

/// 把配置里的命令并进白名单。
///
/// 默认是**追加**：配 `cargo,git` 得到的是"默认白名单 + cargo + git"。
/// 这么设计是因为默认那批（pytest / npm / make …）是跑测试构建的最低配，
/// 每个工作区都重写一遍太啰嗦。
///
/// 但"追加"意味着这个字段**减不掉任何东西**——配成 `cargo,git` 之后
/// `python` `node` `ruby` 照样能跑，而 `python -c "..."` 等于任意代码执行。
/// 有人为了把服务挂公网而特意收窄白名单，结果一点没收窄，还以为收窄了。
///
/// 所以加了 `only:` 前缀表示"只允许这些"：
///
/// ```text
/// mcp.allowed-commands=cargo,git         默认白名单 + cargo + git
/// mcp.allowed-commands=only:cargo,git    只有 cargo、git（外加基础诊断命令）
/// ```
///
/// 基础诊断命令（pwd / ls / cat / grep …）两种写法下都保留：没有它们
/// 连"这个工作区是什么样"都问不出来，而它们本身不能改东西。
fn merge_default_allowed_commands(configured: &str) -> HashSet<String> {
    if configured.trim().starts_with(ONLY_PREFIX) {
        return parse_allowed_commands(configured);
    }
    let mut commands = default_allowed_command_set();
    commands.extend(parse_allowed_commands(configured));
    commands
}

fn default_workspace_script_extension_set() -> HashSet<String> {
    [".exe", ".bat", ".cmd", ".ps1"]
        .into_iter()
        .map(str::to_string)
        .collect()
}

pub fn validate_tool_arguments(
    tool_name: &str,
    arguments: &Value,
    policy: &PolicySettings,
) -> Result<(), PolicyError> {
    validate_tool_arguments_for_workspace(tool_name, arguments, policy, None)
}

pub fn validate_tool_arguments_for_workspace(
    tool_name: &str,
    arguments: &Value,
    policy: &PolicySettings,
    workspace: Option<&Workspace>,
) -> Result<(), PolicyError> {
    match tool_name {
        "exec_command" => validate_command_for_workspace(arguments, policy, workspace),
        "apply_patch" | "patch_check" => validate_patch(arguments, policy),
        _ => Ok(()),
    }
}

/// Actions OpenAPI 暴露层校验：仅限制「能否调用」，不参与执行逻辑。
pub fn validate_actions_exposure(tool_name: &str) -> Result<(), PolicyError> {
    if is_allowed_tool(tool_name) {
        Ok(())
    } else {
        Err(PolicyError::new(
            PolicyReason::ToolNotExposed,
            format!("Tool is not exposed: {tool_name}"),
        ))
    }
}

pub fn validate_command(arguments: &Value, policy: &PolicySettings) -> Result<(), PolicyError> {
    validate_command_for_workspace(arguments, policy, None)
}

pub fn validate_command_for_workspace(
    arguments: &Value,
    policy: &PolicySettings,
    workspace: Option<&Workspace>,
) -> Result<(), PolicyError> {
    let spec = CommandSpec::from_args(arguments)?;
    // 下面这些检查都看这一行文本。`argv` 形式的它是 `shell_words::join` 合成
    // 的——**只用来匹配，不拿回去执行**：join 会把带特殊字符的参数引起来，所以
    // `argv: ["rg", "a|b"]` 在这里长得像 `rg 'a|b'`，管道符落在引号里，而
    // `python -c "shutil.rmtree('.git')"` 该被拦的照样被拦。
    let command = spec.display.as_str();
    let filesystem_scope = arguments
        .get("filesystem_scope")
        .and_then(Value::as_str)
        .unwrap_or("workspace");
    if filesystem_scope != "workspace" {
        return Err(PolicyError::new(
            PolicyReason::ExternalExecution,
            "exec_command 只允许在 Workspace 内执行",
        ));
    }
    for key in ["workdir", "cwd"] {
        if let Some(workdir) = arguments.get(key).and_then(Value::as_str) {
            let path = Path::new(workdir);
            if path.is_absolute()
                || path.components().any(|part| {
                    matches!(
                        part,
                        Component::ParentDir | Component::RootDir | Component::Prefix(_)
                    )
                })
            {
                return Err(PolicyError::new(
                    PolicyReason::WorkdirOutsideWorkspace,
                    "workdir must stay inside the configured workspace",
                ));
            }
        }
    }
    // `argv` 形式不做这项检查：它的参数一格一格地交给内核，`|` 和换行不会被
    // 任何人解释成操作符。`cmd` 形式仍然拒——那个形式长得像 shell，而它不是，
    // 放行等于让调用方以为 `a | b` 真的接上了管道（审查 C04、方案 B）。
    if spec.needs_shell_syntax_check() && has_forbidden_shell_syntax(command) {
        return Err(PolicyError::new(
            PolicyReason::ShellSyntaxRejected,
            "Shell chaining, redirection and expansion are not allowed",
        ));
    }
    let looks_like_interpreter_write =
        interpreter_mutation_pattern().is_match(command) && !only_handles_text(command);
    if (dangerous_command_pattern().is_match(command)
        || looks_like_interpreter_write
        || delete_tool_pattern().is_match(command))
        && command_targets_protected_repository_asset(command)
    {
        return Err(PolicyError::new(
            PolicyReason::ProtectedRepositoryAsset,
            "禁止删除或递归清空 .git/.github",
        ));
    }
    // 用户把项目设成了 command-policy=all：下面的限制类关卡（经子进程写工作区外、危险命令和装东西要 confirm、
    // 白名单、gh 只读、远端 shell）都不拦。上面几条照旧：workdir 在工作区里、cmd 形式不当 shell 解释是工具本身的约定，
    // 删 .git 几乎从来不是想要的；后面的环境变量、超时也照旧。放行了什么由 dispatch 按默认策略再判一次、告诉 AI。
    let allow_all = policy.allows_all_commands();
    if !allow_all
        && (looks_like_interpreter_write || file_tool_pattern().is_match(command))
        && (crate::tools::command_paths::command_writes_repository_asset(command)
            || runs_inside_repository_asset(arguments))
    {
        return Err(PolicyError::new(
            PolicyReason::ProtectedRepositoryAsset,
            "禁止经命令写入 .git/.github",
        ));
    }
    if !allow_all && crate::tools::command_paths::git_config_runs_programs(command) {
        return Err(PolicyError::new(
            PolicyReason::ProtectedRepositoryAsset,
            "这个 Git 配置会让 git 运行别的程序，不能经命令设置",
        ));
    }
    if !allow_all
        && interpreter_mutation_pattern().is_match(command)
        && crate::tools::command_paths::command_contains_external_path(
            command,
            workspace.map(Workspace::root),
        )
    {
        return Err(PolicyError::new(
            PolicyReason::WorkspacePathProtected,
            "workspace scope 禁止通过子进程写入 Workspace 外部路径",
        ));
    }
    if !allow_all && dangerous_command_pattern().is_match(command) && !confirmed(arguments) {
        return Err(PolicyError::new(
            PolicyReason::ConfirmationRequired,
            "dangerous command requires confirm=true",
        ));
    }
    if !allow_all && network_command_pattern().is_match(command) && !policy.network_allowed() {
        return Err(PolicyError::new(
            PolicyReason::NetworkBlocked,
            "Network-looking commands are blocked in safe permission mode",
        ));
    }

    let parts = spec.resolved_parts()?;

    let executable = parts[0].trim_start_matches("./");
    let base_name = executable.rsplit(['/', '\\']).next().unwrap_or(executable);
    let stem = program_stem(executable);

    let workspace_entry_candidate = workspace_local_entry_exists(workspace, arguments, executable)
        || executable.contains(['/', '\\'])
        || policy
            .workspace_script_extensions
            .iter()
            .any(|extension| base_name.to_ascii_lowercase().ends_with(extension));
    let allowlisted = policy.allowed_commands.contains(stem)
        || (stem == "gh" && policy.allowed_commands.contains(GH_WRITE_CAPABILITY))
        || (policy.workspace_local_entries && workspace_entry_candidate);
    if !allow_all && !allowlisted {
        // 远端 shell 单独说一句。笼统的"不在白名单"会让模型去试 scp、试
        // `python -c paramiko`，而正确答案是根本不从这里出去：远端机器上的事
        // 走已登记的 hub / ccnm 成员（方案 B 的 SSH 一行）。
        if is_remote_shell(stem) {
            return Err(PolicyError::new(
                PolicyReason::RemoteShellNotAllowed,
                format!("{stem} 不从这里直连远端机器"),
            ));
        }
        return Err(PolicyError::new(
            PolicyReason::CommandNotAllowlisted,
            format!("Command is not allowlisted: {stem}"),
        ));
    }

    // `gh` 按三层分级（均为允许制，未收录的子命令一律硬拒）：
    // 1. 只读诊断：配了 `gh`（或 `gh:write`）直接放行；
    // 2. 日常写操作（repo/pr/issue/release create、run rerun/cancel 等）：
    //    默认走 `confirm=true`（见下方确认关卡），配了 `gh:write` 则免确认；
    // 3. 凭据与不可逆高危（auth token、secret、ssh-key、repo delete、gh api 等）：
    //    guarded 下即使用户传 `confirm=true` 或配了 `gh:write` 也仍硬拒。
    let gh_class = if stem == "gh" && !allow_all {
        let class = classify_github_cli(&parts)?;
        if github_clones_into_filesystem(&parts)
            && parts[1..]
                .iter()
                .any(|arg| github_clone_arg_is_external(arg, workspace.map(Workspace::root)))
        {
            return Err(PolicyError::new(
                PolicyReason::WorkspacePathProtected,
                "workspace scope 禁止把仓库克隆到 Workspace 外部路径",
            ));
        }
        Some(class)
    } else {
        None
    };

    if arguments.get("env").is_some() {
        return Err(PolicyError::new(
            PolicyReason::EnvironmentNotAllowed,
            "Environment variables cannot be supplied by GPT",
        ));
    }

    if let Some(timeout_ms) = arguments.get("timeout_ms").and_then(Value::as_u64) {
        // 带 service_port 的是要一直开着的服务（dev server），最多 1 小时；别的命令最多 10 分钟。
        let service = arguments
            .get("service_port")
            .is_some_and(|port| !port.is_null());
        if service && timeout_ms > crate::tools::service::MAX_TIMEOUT_MS {
            return Err(PolicyError::new(
                PolicyReason::TimeoutTooLong,
                "Service timeout exceeds 1 hour",
            ));
        }
        if !service && timeout_ms > crate::tools::service::PLAIN_MAX_TIMEOUT_MS {
            return Err(PolicyError::new(
                PolicyReason::TimeoutTooLong,
                "Command timeout exceeds 10 minutes; only a command with service_port may run up to 1 hour",
            ));
        }
    }

    // 装依赖、装工具与日常 `gh` 写操作默认都要用户点头后带 confirm=true。
    // 放在最后：被别的规则拒的命令，问了用户也跑不了，先报那个。
    if !allow_all && !confirmed(arguments) {
        if gh_class == Some(GithubCommandClass::ConfirmableWrite)
            && !policy.allowed_commands.contains(GH_WRITE_CAPABILITY)
        {
            let sub = github_subcommand_label(&parts);
            return Err(PolicyError::new(
                PolicyReason::ConfirmationRequired,
                format!(
                    "gh {sub} will modify GitHub state. Ask the user, then retry with confirm=true (or add gh:write to allowed-commands)"
                ),
            ));
        }
        let workdir = arguments
            .get("workdir")
            .or_else(|| arguments.get("cwd"))
            .and_then(Value::as_str)
            .unwrap_or(".");
        if let Some(why) = crate::tools::project_commands::installs_before_running(
            workspace,
            stem,
            workdir,
            &parts[1..],
        ) {
            return Err(PolicyError::new(
                PolicyReason::ConfirmationRequired,
                format!("{why}. Ask the user, then retry with confirm=true"),
            ));
        }
    }

    Ok(())
}

fn confirmed(arguments: &Value) -> bool {
    arguments
        .get("confirm")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// 白名单比对用的程序名：去掉目录和 Windows 可执行后缀。
fn program_stem(program: &str) -> &str {
    let executable = program.trim_start_matches("./");
    let base_name = executable.rsplit(['/', '\\']).next().unwrap_or(executable);
    base_name
        .strip_suffix(".exe")
        .or_else(|| base_name.strip_suffix(".cmd"))
        .or_else(|| base_name.strip_suffix(".bat"))
        .unwrap_or(base_name)
}

/// 这条策略拒绝靠什么解开：`confirm`、`config_change`（第二个值是确切命令）或 `other`。
///
/// 不按规则名猜，而是真的改完再判一次：`rm -rf` 带了 confirm 还会撞白名单，`gh repo delete` 加进
/// 白名单还会撞高危拦截。只看规则名，就又会让人点了头、改了配置还是被拒（审查 §108）。
/// 只判策略，程序装没装看同一份回包的 `program.found`。
pub fn denial_resolution(
    first: PolicyReason,
    arguments: &Value,
    policy: &PolicySettings,
    workspace: Option<&Workspace>,
    program: Option<&str>,
    project: &str,
) -> (&'static str, Option<String>) {
    let mut approved = arguments.clone();
    if let Some(object) = approved.as_object_mut() {
        object.insert("confirm".into(), Value::Bool(true));
    }
    let mut reason = first;
    if first.needs_approval() {
        match validate_command_for_workspace(&approved, policy, workspace) {
            Ok(()) => return ("confirm", None),
            Err(next) => reason = next.reason,
        }
    }

    let actions = policy.config_source == ACTIONS_CONFIG_SOURCE;
    let mut trial = policy.clone();
    let mut assignments = Vec::new();
    // 最多两轮：联网、白名单各能解一次。
    for _ in 0..2 {
        match reason {
            // Actions 那条线路没有可改 permission-mode 的 gld set 字段。
            PolicyReason::NetworkBlocked if !actions => {
                trial.permission_mode = "trusted".into();
                assignments.push("permission-mode=trusted".to_string());
            }
            PolicyReason::CommandNotAllowlisted => {
                let Some(stem) = program.map(program_stem).filter(|stem| shell_safe(stem)) else {
                    return ("other", None);
                };
                trial.allowed_commands.insert(stem.to_string());
                let key = if actions {
                    "actions.allowed-commands"
                } else {
                    "allowed-commands"
                };
                assignments.push(format!("{key}+={stem}"));
            }
            _ => return ("other", None),
        }
        match validate_command_for_workspace(&approved, &trial, workspace) {
            Ok(()) => {
                let project = if shell_safe(project) {
                    project
                } else {
                    "<项目>"
                };
                let fields = assignments.join(" ");
                return ("config_change", Some(format!("gld set {project} {fields}")));
            }
            Err(next) => reason = next.reason,
        }
    }
    ("other", None)
}

/// 能原样拼进给用户复制的命令。程序名是 AI 传进来的，不查就可能把 `$(...)` 递到用户终端里。
fn shell_safe(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('-')
        && value
            .chars()
            .all(|ch| ch.is_alphanumeric() || matches!(ch, '.' | '_' | '+' | '-'))
}

/// 从这台机器直接连出去的那几个。
fn is_remote_shell(stem: &str) -> bool {
    matches!(
        stem.to_ascii_lowercase().as_str(),
        "ssh" | "scp" | "sftp" | "rsync" | "telnet"
    )
}

/// 允许日常 `gh` 写操作免 `confirm=true` 的白名单能力项。
///
/// 仍受高危黑箱保护：凭据读取（`auth token`、`secret`）、不可逆删除（`repo delete`）、
/// 任意写接口（`gh api`）以及未收录子命令在 guarded 下依旧硬拒。
pub const GH_WRITE_CAPABILITY: &str = "gh:write";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GithubCommandClass {
    ReadOnly,
    ConfirmableWrite,
}

/// `gh` 的只读诊断子命令。
///
/// 只收**读**：列表、详情、日志、状态。
const GH_READ_ONLY: &[(&str, &str)] = &[
    ("run", "list"),
    ("run", "view"),
    ("run", "watch"),
    ("workflow", "list"),
    ("workflow", "view"),
    ("pr", "list"),
    ("pr", "view"),
    ("pr", "diff"),
    ("pr", "checks"),
    ("pr", "status"),
    ("issue", "list"),
    ("issue", "view"),
    ("issue", "status"),
    ("release", "list"),
    ("release", "view"),
    ("repo", "list"),
    ("repo", "view"),
    ("cache", "list"),
    ("label", "list"),
    ("auth", "status"),
];

/// 不带子命令也只读的那几个。
const GH_READ_ONLY_TOPLEVEL: &[&str] = &["version", "status"];

/// `gh` 的日常写操作子命令：配了 `gh` 时走 `confirm=true`，配了 `gh:write` 时免确认。
///
/// 明确排除凭据相关（`auth token|login|logout|refresh`、`secret`、`variable`、`ssh-key`、
/// `gpg-key`）、不可逆删除（`repo delete|archive`、`issue/release/run/label/gist delete`）、
/// 任意写接口（`gh api`）以及改变 CLI 行为的 `extension`/`alias`/`config`。
const GH_CONFIRMABLE_WRITE: &[(&str, &str)] = &[
    ("repo", "create"),
    ("repo", "clone"),
    ("repo", "fork"),
    ("repo", "edit"),
    ("repo", "sync"),
    ("repo", "rename"),
    ("pr", "create"),
    ("pr", "edit"),
    ("pr", "comment"),
    ("pr", "review"),
    ("pr", "ready"),
    ("pr", "close"),
    ("pr", "reopen"),
    ("pr", "checkout"),
    ("pr", "merge"),
    ("pr", "update-branch"),
    ("issue", "create"),
    ("issue", "edit"),
    ("issue", "comment"),
    ("issue", "close"),
    ("issue", "reopen"),
    ("issue", "develop"),
    ("issue", "pin"),
    ("issue", "unpin"),
    ("issue", "lock"),
    ("issue", "unlock"),
    ("run", "rerun"),
    ("run", "cancel"),
    ("workflow", "run"),
    ("workflow", "enable"),
    ("workflow", "disable"),
    ("release", "create"),
    ("release", "edit"),
    ("release", "upload"),
    ("label", "create"),
    ("label", "edit"),
    ("label", "clone"),
    ("gist", "create"),
    ("gist", "edit"),
    ("gist", "clone"),
];

fn github_subcommand_words(parts: &[String]) -> Vec<&str> {
    // flag 跳过就行：gh 要求子命令在最前，`gh run list --limit 5` 里第一个
    // 非 flag 的两个词就是 run 和 list。认不出来就拒——猜错的代价是放行一次
    // 高危操作。
    parts[1..]
        .iter()
        .map(String::as_str)
        .filter(|word| !word.starts_with('-'))
        .collect()
}

fn github_subcommand_label(parts: &[String]) -> String {
    match github_subcommand_words(parts).as_slice() {
        [] => String::new(),
        [single] => (*single).to_string(),
        [group, action, ..] => format!("{group} {action}"),
    }
}

fn github_clones_into_filesystem(parts: &[String]) -> bool {
    matches!(
        github_subcommand_words(parts).as_slice(),
        ["repo", "clone" | "fork", ..] | ["gist", "clone", ..]
    )
}

fn github_clone_arg_is_external(arg: &str, root: Option<&std::path::Path>) -> bool {
    if arg == ".." || arg.starts_with('~') || arg.contains('$') || arg.contains('`') {
        return true;
    }
    if std::path::Path::new(arg).is_absolute() {
        return !root
            .is_some_and(|root| crate::tools::command_paths::absolute_path_inside(arg, root));
    }
    crate::tools::command_paths::command_contains_external_path(arg, root)
}

fn flag_matches(arg: &str, name: &str) -> bool {
    arg == name || arg.starts_with(&format!("{name}="))
}

fn check_github_dangerous_flags(
    group: &str,
    action: &str,
    parts: &[String],
) -> Result<(), PolicyError> {
    let args = &parts[1..];
    match (group, action) {
        ("repo", "clone") | ("repo", "fork")
            if args.iter().any(|arg| {
                arg == "--"
                    || flag_matches(arg, "--config")
                    || flag_matches(arg, "-c")
                    || flag_matches(arg, "--upload-pack")
                    || flag_matches(arg, "-u")
            }) =>
        {
            return Err(PolicyError::new(
                PolicyReason::GithubCommandNotAllowed,
                format!(
                    "gh {group} {action}：guarded 模式下不允许通过 -- 或 git 选项透传参数（可能执行任意程序）"
                ),
            ));
        }
        ("pr", "merge") if args.iter().any(|arg| flag_matches(arg, "--admin")) => {
            return Err(PolicyError::new(
                PolicyReason::GithubCommandNotAllowed,
                "gh pr merge --admin：guarded 模式下不允许绕过分支保护合并",
            ));
        }
        ("repo", "edit") if args.iter().any(|arg| flag_matches(arg, "--visibility")) => {
            return Err(PolicyError::new(
                PolicyReason::GithubCommandNotAllowed,
                "gh repo edit --visibility：guarded 模式下不允许修改仓库可见性",
            ));
        }
        _ => {}
    }
    Ok(())
}

fn classify_github_cli(parts: &[String]) -> Result<GithubCommandClass, PolicyError> {
    let words = github_subcommand_words(parts);
    let denied = |detail: &str| {
        Err(PolicyError::new(
            PolicyReason::GithubCommandNotAllowed,
            format!("gh {detail}：guarded 模式下不允许该子命令"),
        ))
    };
    match words.as_slice() {
        [] => denied("需要一个子命令"),
        [single] => {
            if GH_READ_ONLY_TOPLEVEL.contains(single) {
                Ok(GithubCommandClass::ReadOnly)
            } else {
                denied(single)
            }
        }
        [group, action, ..] => {
            if GH_READ_ONLY.iter().any(|(allowed_group, allowed_action)| {
                allowed_group == group && allowed_action == action
            }) {
                Ok(GithubCommandClass::ReadOnly)
            } else if GH_CONFIRMABLE_WRITE
                .iter()
                .any(|(allowed_group, allowed_action)| {
                    allowed_group == group && allowed_action == action
                })
            {
                check_github_dangerous_flags(group, action, parts)?;
                Ok(GithubCommandClass::ConfirmableWrite)
            } else {
                denied(&format!("{group} {action}"))
            }
        }
    }
}

fn workspace_local_entry_exists(
    workspace: Option<&Workspace>,
    arguments: &Value,
    executable: &str,
) -> bool {
    let Some(workspace) = workspace else {
        return false;
    };
    let workdir = arguments
        .get("workdir")
        .or_else(|| arguments.get("cwd"))
        .and_then(Value::as_str)
        .unwrap_or(".");
    let Ok(base) = workspace.resolve_existing(workdir) else {
        return false;
    };
    let candidate = if Path::new(executable).is_absolute() {
        Path::new(executable).to_path_buf()
    } else {
        base.path.join(executable)
    };
    candidate
        .canonicalize()
        .map(|path| path.is_file() && path.starts_with(workspace.root()))
        .unwrap_or(false)
}

pub fn validate_patch(arguments: &Value, policy: &PolicySettings) -> Result<(), PolicyError> {
    // 只改 notebook 的 cell 时没有补丁正文，那不是"参数漏了"。
    let notebook_only = arguments
        .get("notebook_edits")
        .and_then(Value::as_array)
        .is_some_and(|edits| !edits.is_empty());
    let missing = || {
        PolicyError::new(
            PolicyReason::PatchMissing,
            "apply_patch requires a patch (or notebook_edits)",
        )
    };
    let patch = match arguments.get("patch").and_then(Value::as_str) {
        Some(patch) if !patch.trim().is_empty() => patch,
        _ if notebook_only => return Ok(()),
        _ => return Err(missing()),
    };

    if patch.len() > policy.max_patch_bytes {
        return Err(PolicyError::new(
            PolicyReason::PatchTooLarge,
            "Patch is too large",
        ));
    }

    Ok(())
}

fn has_forbidden_shell_syntax(command: &str) -> bool {
    if command.contains(['\r', '\n']) {
        return true;
    }

    let chars: Vec<char> = command.chars().collect();
    let mut quote = None;
    let mut escaped = false;
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }

        match quote {
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                }
            }
            Some('"') => {
                if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    quote = None;
                }
            }
            Some(_) => {}
            None => {
                if ch == '\\' {
                    escaped = true;
                } else if ch == '\'' || ch == '"' {
                    quote = Some(ch);
                } else if matches!(ch, ';' | '&' | '|' | '>' | '<' | '`')
                    || (ch == '$'
                        && chars
                            .get(index + 1)
                            .is_some_and(|next| *next == '(' || *next == '{'))
                {
                    return true;
                }
            }
        }
        index += 1;
    }
    false
}

fn network_command_pattern() -> &'static regex::Regex {
    NETWORK_COMMAND_PATTERN.get_or_init(|| {
        regex::Regex::new(
            r"(?i)(https?://|urllib\.request|requests\.|http\.client|\bcurl\b|\bwget\b|\bssh\b|\bscp\b|\bftp\b|\bgh\b)",
        )
        .expect("valid regex")
    })
}

fn dangerous_command_pattern() -> &'static regex::Regex {
    DANGEROUS_COMMAND_PATTERN.get_or_init(|| {
        regex::Regex::new(
            r"(?i)(git\s+reset\s+--hard|git\s+clean\s+-[^\r\n]*f|git\s+checkout\s+--\s+\.|(^|\s)rm\s+(-[^\r\n]*r[^\r\n]*f|-[^\r\n]*f[^\r\n]*r|--recursive)|remove-item\s+[^\r\n]*-recurse|(^|\s)(rmdir|del)\s+/s\b)",
        )
        .expect("valid regex")
    })
}

fn interpreter_mutation_pattern() -> &'static regex::Regex {
    INTERPRETER_MUTATION_PATTERN.get_or_init(|| {
        regex::Regex::new(
            r#"(?i)(shutil\.(rmtree|move|copy\w*)|os\.(remove|unlink|rmdir|removedirs|rename|renames|replace|makedirs|mkdir)|\bos\.(symlink|link)\(|\.(unlink|rename|touch|mkdir|rmdir|symlink_to|hardlink_to)\(|\b(?-i:Path)\([^()]*\)\.(replace|copy|copy_into|move|move_into)\(|write_text|write_bytes|\.(writefile|writefilesync|appendfile|appendfilesync|copyfile|copyfilesync|cpsync|symlinksync|linksync|renamesync|unlinksync|rmsync|mkdirsync|createwritestream)\(|\)\.(cp|rm|link|symlink)\(|fs\.(writefile|writefilesync|appendfile|appendfilesync|unlink|unlinksync|rm|rmsync|rename|renamesync|copyfile|copyfilesync|mkdir|mkdirsync|createwritestream)|\bfs\.(cp|cpsync|symlink|symlinksync|link|linksync)\(|set-content|out-file|new-item|files?\.(write|delete)|\bopen\([^;\n]*?['\"]([rwax][bt]?\+[bt]?|[wax][bt]?)['\"])"#,
        )
        .expect("valid regex")
    })
}

/// 这些命令的参数只是文字：`git commit -m '修 os.symlink 写 .git/hooks'`、
/// `grep --exclude-dir=.git os.makedirs .` 没写任何文件，文本像写文件也不算。
fn only_handles_text(command: &str) -> bool {
    static PATTERN: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    PATTERN
        .get_or_init(|| {
            regex::Regex::new(r"(?i)^\S*\b(?:git|gh|grep|egrep|fgrep|rg|ag|ack)(?:\.exe)?\s")
                .expect("valid regex")
        })
        .is_match(command)
}

/// `workdir=.git/hooks` 之后写 `pre-commit`，命令文本里就看不到 `.git` 了。
fn runs_inside_repository_asset(arguments: &Value) -> bool {
    ["workdir", "cwd"].iter().any(|key| {
        arguments
            .get(key)
            .and_then(Value::as_str)
            .is_some_and(|dir| {
                crate::tools::write_class::is_git_internal(dir)
                    || dir
                        .split(['/', '\\'])
                        .any(|part| part.trim_end_matches('.').eq_ignore_ascii_case(".github"))
            })
    })
}

/// 删文件的命令。`command-policy=all` 下也和它们一起挡删 `.git`，所以单列，不走白名单。
fn delete_tool_pattern() -> &'static regex::Regex {
    static PATTERN: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    PATTERN.get_or_init(|| {
        regex::Regex::new(
            r"(?i)^\S*\b(?:(?:rm|rmdir|unlink)(?:\.exe)?\s|find(?:\.exe)?\s(?:.*\s)?-delete(?:\s|$))",
        )
        .expect("valid regex")
    })
}

/// 默认不在白名单、用户自己加进去的文件命令。只用来挡写 `.git`、`.github`，不算进上面那条：
/// 用户放行了 `cp`，`cp /etc/hosts a` 这种从外面拷进来不该跟着被拒。
fn file_tool_pattern() -> &'static regex::Regex {
    static PATTERN: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    PATTERN.get_or_init(|| {
        regex::Regex::new(
            r"(?i)^\S*\b(?:(?:cp|mv|ln|tee|install|touch|chmod|chown|rsync|dd|mkdir|truncate)(?:\.exe)?\s|sed(?:\.exe)?\s(?:.*\s)?(?:-\w*i|--in-place)(?:\s|=|$))",
        )
        .expect("valid regex")
    })
}

fn command_targets_protected_repository_asset(command: &str) -> bool {
    if !crate::tools::command_paths::mentions_repository_asset(command) {
        return false;
    }
    let normalized_command = command.to_ascii_lowercase().replace('\\', "/");

    let mutating_operation = [
        "rm ",
        "remove-item",
        "rmdir",
        "del ",
        "unlink",
        "rmtree",
        "rmsync",
        ".rm(",
        "write_text",
        "writefile",
        "rename",
        "move",
        "checkout",
        "clean ",
    ]
    .iter()
    .any(|needle| normalized_command.contains(needle));
    if mutating_operation {
        return true;
    }

    command.split_whitespace().any(|part| {
        let token = part
            .trim_matches(|ch: char| matches!(ch, '\'' | '"' | '`' | ',' | ';'))
            .replace('\\', "/");
        let token = token.strip_prefix("./").unwrap_or(&token);
        token == ".git"
            || token.starts_with(".git/")
            || token == ".github"
            || token.starts_with(".github/")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 不带前缀是**追加**，默认那批仍然在。
    ///
    /// 这个测试以前叫 `..._override_defaults`，名字和断言正好相反——
    /// 它断言的是 pytest 仍然可用，也就是没有 override。
    #[test]
    fn workspace_allowed_commands_are_added_on_top_of_the_defaults() {
        let actions = ActionsConfig {
            allowed_commands: "cargo,go".into(),
            ..ActionsConfig::default()
        };
        let policy = PolicySettings::from_actions_config(&actions);
        assert!(policy.allowed_commands.contains("cargo"));
        assert!(policy.allowed_commands.contains("pytest"));
    }

    /// 接手 Rust 项目先要看工具链版本：允许 cargo 却拒 `rustc --version` 说不通。
    #[test]
    fn rustc_is_allowed_by_default_like_cargo() {
        let policy = PolicySettings::default();
        assert!(policy.allowed_commands.contains("rustc"));
        assert!(validate_command(&json!({"cmd": "rustc --version"}), &policy).is_ok());
    }

    /// `only:` 前缀才是真的收窄。
    ///
    /// 没有它的话这个字段减不掉任何东西：配成 cargo,git 之后 python 照样能跑，
    /// 而 `python -c "..."` 就是任意代码执行。为了把服务挂公网而特意收窄白名单
    /// 的人会以为自己收窄了，其实一点没收。
    #[test]
    fn the_only_prefix_actually_restricts() {
        let policy = PolicySettings::from_actions_config(&ActionsConfig {
            allowed_commands: "only:cargo,git".into(),
            ..ActionsConfig::default()
        });

        assert!(policy.allowed_commands.contains("cargo"));
        assert!(policy.allowed_commands.contains("git"));
        for removed in ["python", "python3", "node", "ruby", "powershell"] {
            assert!(
                !policy.allowed_commands.contains(removed),
                "only: 之后不该还有 {removed}"
            );
        }
        // 基础诊断命令保留：没有它们连工作区长什么样都问不出来。
        for kept in ["pwd", "ls", "cat", "grep"] {
            assert!(policy.allowed_commands.contains(kept), "{kept} 该保留");
        }

        // 真的落到执行校验上，不只是集合里少了几个名字。
        assert!(validate_command(&json!({ "cmd": "cargo test" }), &policy).is_ok());
        let denied = validate_command(&json!({ "cmd": "python3 -c \"print(1)\"" }), &policy)
            .expect_err("python 该被拒");
        assert_eq!(
            denied.reason,
            PolicyReason::CommandNotAllowlisted,
            "{denied}"
        );
    }

    /// `only:` 后面写空 = 只剩基础诊断命令，**不是**退回默认白名单。
    ///
    /// 原来是退回默认全集，理由写的是"别让一个手滑的 only: 把工作区变成
    /// 什么都不能跑"。但基础诊断命令（pwd / ls / cat / grep）本来就一直
    /// 保留，所以那个代价并不成立；而一个想收紧权限的配置反而把权限放到
    /// 最大，是权限开关最不该有的方向（审查 C03）。
    #[test]
    fn an_empty_only_list_keeps_only_the_basics() {
        let policy = PolicySettings::from_actions_config(&ActionsConfig {
            allowed_commands: "only:".into(),
            ..ActionsConfig::default()
        });

        for removed in ["cargo", "pytest", "python3", "node"] {
            assert!(
                !policy.allowed_commands.contains(removed),
                "only: 之后不该还有 {removed}"
            );
        }
        for kept in ["pwd", "ls", "cat", "grep"] {
            assert!(policy.allowed_commands.contains(kept), "{kept} 该保留");
        }
        let denied =
            validate_command(&json!({ "cmd": "cargo test" }), &policy).expect_err("cargo 该被拒");
        assert_eq!(
            denied.reason,
            PolicyReason::CommandNotAllowlisted,
            "{denied}"
        );
        assert!(validate_command(&json!({ "cmd": "pwd" }), &policy).is_ok());
    }

    /// 完全没配（空字符串）仍然是默认白名单：那是"没说"，不是"只允许这些"。
    #[test]
    fn no_configuration_at_all_still_means_the_defaults() {
        let policy = PolicySettings::from_actions_config(&ActionsConfig {
            allowed_commands: String::new(),
            ..ActionsConfig::default()
        });
        assert!(policy.allowed_commands.contains("cargo"));
        assert!(policy.allowed_commands.contains("pytest"));
    }

    #[test]
    fn trusted_mode_accepts_any_configured_workspace_script_extension() {
        let policy = PolicySettings {
            workspace_local_entries: true,
            workspace_script_extensions: parse_workspace_script_extensions(".cmd,.launcher"),
            ..PolicySettings::default()
        };
        assert!(
            validate_command(&serde_json::json!({ "cmd": "anything.launcher" }), &policy).is_ok()
        );
        assert!(validate_command(
            &serde_json::json!({ "cmd": "scripts/another-name.cmd" }),
            &policy
        )
        .is_ok());
    }

    #[test]
    fn trusted_mode_accepts_an_extensionless_workspace_entry() {
        let dir = tempfile::tempdir().expect("workspace");
        std::fs::write(dir.path().join("project-entry"), "#!/bin/sh\necho ok\n").expect("entry");
        let workspace = crate::tools::new_workspace(dir.path().to_path_buf()).expect("workspace");
        assert!(validate_command_for_workspace(
            &serde_json::json!({ "cmd": "project-entry", "workdir": "." }),
            &PolicySettings::default(),
            Some(&workspace),
        )
        .is_ok());
    }

    #[test]
    fn patch_size_uses_workspace_limit() {
        let actions = ActionsConfig {
            max_patch_bytes: 10,
            ..ActionsConfig::default()
        };
        let policy = PolicySettings::from_actions_config(&actions);
        let err = validate_patch(&json!({ "patch": "01234567890" }), &policy).unwrap_err();
        assert_eq!(err.reason, PolicyReason::PatchTooLarge);
    }

    #[test]
    fn basic_diagnostic_commands_are_allowed() {
        let policy = PolicySettings::default();
        for command in BASIC_READ_ONLY_COMMANDS {
            validate_command(&json!({"cmd": command}), &policy)
                .unwrap_or_else(|err| panic!("{command} should be allowed: {err}"));
        }
    }

    #[test]
    fn configured_commands_keep_basic_diagnostics() {
        let actions = ActionsConfig {
            allowed_commands: "cargo,go".into(),
            ..ActionsConfig::default()
        };
        let policy = PolicySettings::from_actions_config(&actions);
        assert!(validate_command(&json!({"cmd": "pwd"}), &policy).is_ok());
        assert!(validate_command(&json!({"cmd": "pytest"}), &policy).is_ok());
    }

    #[test]
    fn quoted_python_code_is_not_treated_as_shell_chaining() {
        let policy = PolicySettings::default();
        assert!(validate_command(
            &json!({"cmd": "python -c \"import os; print(os.getcwd())\""}),
            &policy
        )
        .is_ok());
        assert!(validate_command(
            &json!({"cmd": "python -c \"print(1)\" && echo nope"}),
            &policy
        )
        .is_err());
        assert!(validate_command(&json!({"cmd": "echo hello > output.txt"}), &policy).is_err());
    }

    /// `command-policy=all` 放开的是限制类关卡；工具本身的约定和删 `.git` 的保护照旧。
    /// 同一条命令拿 `guarded()` 判，就是默认关卡下的结论（dispatch 用它告诉 AI 绕过了什么）。
    #[test]
    fn allowing_all_commands_lifts_the_restrictions_but_keeps_the_rails() {
        let runtime = crate::workspace::RuntimeConfig {
            command_policy: "all".into(),
            ..crate::workspace::RuntimeConfig::default()
        };
        let all = PolicySettings::from_runtime(&runtime);
        assert!(all.allows_all_commands());
        let guarded = all.guarded();
        assert!(!guarded.allows_all_commands());

        let lifted = [
            json!({"argv": ["sh", "-c", "echo hi"]}),
            json!({"cmd": "rm -rf build"}),
            json!({"cmd": "pnpm install"}),
            json!({"cmd": "pip install requests"}),
            json!({"cmd": "gh pr merge 3"}),
            json!({"cmd": "ssh devbox uptime"}),
            json!({"cmd": "my-own-tool --flag"}),
        ];
        for args in &lifted {
            assert!(validate_command(args, &all).is_ok(), "放开后该能跑：{args}");
            assert!(
                validate_command(args, &guarded).is_err(),
                "默认关卡该拦：{args}"
            );
        }

        let kept = [
            json!({"argv": ["rm", "-rf", ".git"]}),
            json!({"cmd": "echo hello > output.txt"}),
            json!({"cmd": "pwd", "env": {"A": "1"}}),
            json!({"cmd": "pwd", "timeout_ms": 3_600_000}),
            json!({"cmd": "pwd", "workdir": "/etc"}),
            #[cfg(windows)]
            json!({"cmd": "pwd", "workdir": "\\Windows"}),
            #[cfg(windows)]
            json!({"cmd": "pwd", "workdir": "C:foo"}),
        ];
        for args in &kept {
            assert!(
                validate_command(args, &all).is_err(),
                "放开了也该拦：{args}"
            );
        }

        // GPT Actions 有自己的开关，默认仍然 guarded。
        assert!(
            !PolicySettings::from_actions_config(&ActionsConfig::default()).allows_all_commands()
        );
        let actions_all = ActionsConfig {
            command_policy: "all".into(),
            ..ActionsConfig::default()
        };
        assert!(PolicySettings::from_actions_config(&actions_all).allows_all_commands());
    }

    #[test]
    fn gh_clone_external_path_check_ignores_executable_path_and_blocks_parent_dir() {
        let runtime = crate::workspace::RuntimeConfig {
            allowed_commands: "gh:write".into(),
            ..crate::workspace::RuntimeConfig::default()
        };
        let policy = PolicySettings::from_runtime(&runtime);

        assert!(
            validate_command(
                &json!({"cmd": "/usr/bin/gh repo clone o/r subdir"}),
                &policy
            )
            .is_ok(),
            "policy 层的外部路径检查只应看克隆参数，不应把可执行文件路径本身判成外部克隆目标"
        );
        for external in [
            "/usr/bin/gh repo clone o/r /tmp/x",
            "gh repo clone o/r ..",
            "gh repo clone o/r ../outside",
            "gh repo clone o/r ~",
            "gh repo clone o/r ~other/x",
            "gh repo clone o/r $HOME/x",
            "gh repo clone o/r \"${HOME}\"",
            "gh repo clone o/r \"`echo /tmp`\"",
            "gh repo clone o/r \"$(echo /tmp)\"",
        ] {
            let err = validate_command(&json!({"cmd": external}), &policy)
                .expect_err("克隆到 Workspace 外部必须被拒绝");
            assert_eq!(
                err.reason,
                PolicyReason::WorkspacePathProtected,
                "{external}"
            );
        }
    }
}
