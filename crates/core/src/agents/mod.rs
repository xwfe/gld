//! 委派：把一段活交给本机的编码 Agent（Codex、Claude Code……）用命令行跑，做完交回审核。
//!
//! 应用侧负责授权后的提议、审批、互斥、结果呈现与审核；底层档案、记录和进程生命周期归 gld-agent。
//!
//! - 档案表（[`profile`]）：每种 Agent 怎么调，内置 codex、claude，`agents.toml` 可改可加；
//! - 任务记录（[`store`]）：`GLD_HOME/agents/<项目 id>/<任务 id>/`；
//! - 运行器（[`run`]）：起进程、两道超时、停整组、收尾时比 git 快照算改动。
//!
//! Agent 一律全权跑（用户定的：不限制在沙箱，做完交回审核）。所以把关在起之前（项目开关、
//! ask 档本机点头、调用方权限，见 `tools::agent`）和做完之后（`awaiting_review`
//! → `review`，验收仍只认 gld 自己跑的命令）。

mod results;

pub use gld_agent::{profile, run, store, DEFAULT_TIMEOUT_MINUTES};
pub use results::{
    detail, diff_page, output_tail, report, DiffPage, OutputTail, TaskDetail, DIFF_MAX_BYTES,
    OUTPUT_TAIL_BYTES, RUNNING_TAIL_BYTES,
};

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use fs2::FileExt;
use sha2::{Digest, Sha256};

use profile::AgentProfile;
use store::{AgentTask, Review, State};

pub use run::{interrupt_all, live_count, running_in};

/// 提示最长多少字节。再长的放 `brief` 里。
pub const PROMPT_MAX_BYTES: usize = 64 * 1024;
/// 交接报告最多回多少字节。
pub const REPORT_MAX_BYTES: usize = 64 * 1024;
/// ask 档等多久没人放行就作废。
pub const APPROVAL_TTL: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentError {
    pub code: &'static str,
    pub message: String,
}

impl AgentError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for AgentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

/// 项目开关 `agent-delegation` 的三档。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Approval {
    /// 每次要用户在本机 `gld agent approve`。
    Ask,
    /// 直接起。
    Auto,
}

pub struct StartRequest<'a> {
    pub data_home: &'a Path,
    pub workspace_root: &'a Path,
    pub workspace_name: &'a str,
    pub caller: &'a str,
    /// 用 `--write` grant 发起的是哪一把；服务自己的凭据是 None。
    pub grant: Option<store::TaskGrant>,
    pub agent: &'a str,
    pub prompt: &'a str,
    pub brief: Option<&'a str>,
    pub client_request_id: Option<&'a str>,
    pub approval: Approval,
    /// 项目的 `agent-approval`：all | self。
    pub agent_approval: &'a str,
    /// AI 提议的模型、推理强度；不给就用档案默认。
    pub model: Option<&'a str>,
    pub effort: Option<&'a str>,
    pub timeout_minutes: Option<u64>,
    /// 项目与全局 `executable_paths` 拼上系统 `PATH` 的合成搜索路径；`None` 时按 `data_home` 下的配置补齐。
    pub search_path: Option<OsString>,
}

/// 从指定 `data_home` 的 `data/profiles.json` 读取项目与全局 `executable_paths`，拼上当前进程 `PATH`。
///
/// 供 `gld agent approve` 等没有 `ToolContext` 的入口复用与 `exec_command` 完全一致的可执行文件搜索口径，
/// 且不读取进程级 `GLD_HOME` 环境变量，避免并行测试串目录。
pub fn executable_search_path(data_home: &Path, workspace_root: &Path) -> Option<OsString> {
    let canonical = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let target = canonical(workspace_root);
    let data = fs::read_to_string(data_home.join("data").join("profiles.json"))
        .ok()
        .and_then(|raw| serde_json::from_str::<crate::data::AppData>(&raw).ok());
    let (workspace_paths, global_paths) = match data.as_ref() {
        Some(data) => {
            let workspace_paths = data
                .profiles
                .iter()
                .find(|profile| {
                    !profile.path.trim().is_empty() && canonical(Path::new(&profile.path)) == target
                })
                .map(|profile| profile.runtime.executable_paths.as_str())
                .unwrap_or("");
            (workspace_paths, data.global_executable_paths.as_str())
        }
        None => ("", ""),
    };
    let mut paths = crate::tools::context::merge_executable_paths(workspace_paths, global_paths);
    if let Some(system_path) = std::env::var_os("PATH") {
        for entry in std::env::split_paths(&system_path) {
            if !paths.iter().any(|existing| existing == &entry) {
                paths.push(entry);
            }
        }
    }
    std::env::join_paths(paths).ok()
}

pub fn agents_toml(data_home: &Path) -> PathBuf {
    data_home.join("agents.toml")
}

pub fn profiles(
    data_home: &Path,
) -> Result<std::collections::BTreeMap<String, AgentProfile>, AgentError> {
    profile::load(&agents_toml(data_home))
        .map_err(|message| AgentError::new("AGENT_PROFILES_INVALID", message))
}

fn find_profile(data_home: &Path, agent: &str) -> Result<AgentProfile, AgentError> {
    let mut profiles = profiles(data_home)?;
    profiles.remove(agent).ok_or_else(|| {
        AgentError::new(
            "AGENT_UNKNOWN",
            format!(
                "没有叫「{agent}」的 Agent 档案。有：{}（在 {} 里可以加）",
                profiles.keys().cloned().collect::<Vec<_>>().join("、"),
                agents_toml(data_home).display()
            ),
        )
    })
}

fn lock_requests(project_dir: &Path) -> std::io::Result<fs::File> {
    gld_runtime::runs::create_private_dir(project_dir)?;
    let mut options = fs::OpenOptions::new();
    options.create(true).truncate(false).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(project_dir.join(store::REQUESTS_LOCK))?;
    FileExt::lock_exclusive(&file)?;
    Ok(file)
}

fn request_digest(request: &StartRequest<'_>, prompt: &str, agent_approval: &str) -> String {
    let canonical = serde_json::json!({
        "agent": request.agent,
        "agent_approval": agent_approval,
        "approval": match request.approval {
            Approval::Ask => "ask",
            Approval::Auto => "auto",
        },
        "brief": request.brief,
        "effort": request.effort,
        "model": request.model,
        "prompt": prompt,
        "timeout_minutes": request.timeout_minutes,
    });
    format!("{:x}", Sha256::digest(canonical.to_string()))
}

/// 发起一个委派。auto 档直接起；ask 档存下来等本机放行。
pub fn start(request: StartRequest<'_>) -> Result<AgentTask, AgentError> {
    let prompt = request.prompt.trim();
    if prompt.is_empty() {
        return Err(AgentError::new("INVALID_ARGUMENT", "prompt 不能是空的"));
    }
    if prompt.len() > PROMPT_MAX_BYTES {
        return Err(AgentError::new(
            "INVALID_ARGUMENT",
            format!("prompt 超过 {PROMPT_MAX_BYTES} 字节；背景材料放进 brief"),
        ));
    }
    let agent_approval = if request.agent_approval == "self" {
        "self"
    } else {
        "all"
    };
    let root = request
        .workspace_root
        .canonicalize()
        .unwrap_or_else(|_| request.workspace_root.to_path_buf());
    let project_id = crate::tools::runs::project_id(&root);
    let agents_root = store::root(request.data_home);

    let (requests_lock, request_digest) = if let Some(wanted) = request.client_request_id {
        let lock = lock_requests(&agents_root.join(&project_id)).map_err(|error| {
            AgentError::new(
                "AGENT_STATE_UNAVAILABLE",
                format!("拿不到项目的委派请求锁：{error}"),
            )
        })?;
        let digest = request_digest(&request, prompt, agent_approval);
        let same = store::list(&agents_root, Some(&project_id))
            .into_iter()
            .find(|(_, task)| {
                task.caller == request.caller && task.client_request_id.as_deref() == Some(wanted)
            });
        if let Some((dir, task)) = same {
            if task
                .request_digest
                .as_ref()
                .is_some_and(|seen| seen != &digest)
            {
                return Err(AgentError::new(
                    "AGENT_REQUEST_CONFLICT",
                    format!(
                        "请求 ID 已用于内容不同的任务 {}；要发起新委派，请换一个请求 ID",
                        task.task_id
                    ),
                ));
            }
            return Ok(settle(&agents_root, &dir, task));
        }
        (Some(lock), Some(digest))
    } else {
        (None, None)
    };
    let timeout_minutes = crate::tools::args::bounded(
        &serde_json::json!({ "timeout_minutes": request.timeout_minutes }),
        "agent_manage",
        "timeout_minutes",
    );
    let profile = find_profile(request.data_home, request.agent)?;
    check_approval(request.data_home, &profile, agent_approval)?;
    let (model, effort) = profile
        .resolve(request.model, request.effort)
        .map_err(|message| AgentError::new("INVALID_ARGUMENT", message))?;
    check_unknown_outcome(&agents_root, &project_id)?;
    if let Some(other) = running_in(&root) {
        return Err(busy(&other));
    }

    let task_id = uuid::Uuid::new_v4().to_string();
    let handoff = prepare_handoff(&root, &task_id, request.brief)
        .map_err(|error| AgentError::new("AGENT_HANDOFF_UNAVAILABLE", error))?;
    let full_prompt = compose_prompt(prompt, &task_id, &handoff, request.brief.is_some());
    let mut preview: String = prompt.chars().take(2048).collect();
    crate::tools::history::redact_text(&mut preview);
    let task = AgentTask {
        task_id: task_id.clone(),
        project_id: project_id.clone(),
        workspace_root: root.display().to_string(),
        workspace_name: request.workspace_name.to_string(),
        agent: request.agent.to_string(),
        caller: request.caller.to_string(),
        grant: request.grant,
        client_request_id: request.client_request_id.map(str::to_string),
        request_digest,
        prompt_preview: preview,
        agent_approval: agent_approval.to_string(),
        model,
        effort,
        approval_changes: Vec::new(),
        state: State::WaitingLocalApproval,
        created_at_ms: run::now_ms(),
        timeout_minutes,
        dispatched_at_ms: None,
        started_at_ms: None,
        finished_at_ms: None,
        pid: None,
        owner: None,
        owner_pid: None,
        exit_code: None,
        agent_version: None,
        version_unverified: false,
        recap: None,
        failure: None,
        changed_files: Vec::new(),
        file_stats: Vec::new(),
        changed_files_truncated: false,
        changes_unknown: false,
        diff_bytes: None,
        before_tree: None,
        after_tree: None,
        head_moved: false,
        review: None,
    };
    let dir = store::task_dir(&agents_root, &project_id, &task_id);
    store::write(&dir, &task)
        .and_then(|()| store::write_private(&dir.join(store::PROMPT_FILE), &full_prompt))
        .map_err(|error| {
            AgentError::new(
                "AGENT_STATE_UNAVAILABLE",
                format!("任务记录写不进去：{error}"),
            )
        })?;
    drop(requests_lock);
    match request.approval {
        Approval::Ask => Ok(task),
        Approval::Auto => {
            let search_path = request
                .search_path
                .or_else(|| executable_search_path(request.data_home, &root));
            launch(
                request.data_home,
                dir,
                task,
                profile,
                full_prompt,
                search_path,
            )
        }
    }
}

/// 放行时用户在本机改的：换 Agent、模型、推理强度。都不给就照 AI 的提议跑。
#[derive(Debug, Clone, Copy, Default)]
pub struct ApprovalChange<'a> {
    pub agent: Option<&'a str>,
    pub model: Option<&'a str>,
    pub effort: Option<&'a str>,
}

/// ask 档放行：照 AI 的提议起它。
pub fn approve(data_home: &Path, task_id: &str) -> Result<AgentTask, AgentError> {
    approve_with(data_home, task_id, ApprovalChange::default())
}

/// ask 档放行，顺手改 Agent、模型、推理强度（用户要的"AI 提议，你拍板"，2026-10-24）。
///
/// 换了 Agent 就不沿用 AI 给原来那家提议的模型和强度，各取新那家的默认，除非这次一起改了。项目的 `agents` 名单管的是
/// AI 能选哪几家，用户在本机换谁都行。所有核对都在改任务记录之前：核对不过任务原样留着等放行。
pub fn approve_with(
    data_home: &Path,
    task_id: &str,
    change: ApprovalChange<'_>,
) -> Result<AgentTask, AgentError> {
    let (dir, mut task) = get(data_home, task_id)?;
    if task.state != State::WaitingLocalApproval {
        return Err(not_in_state(&task, "等本机放行"));
    }
    if let Some(task_grant) = &task.grant {
        let snapshot = crate::auth::AccessStore::read_snapshot_in(data_home).map_err(|error| {
            AgentError::new(
                "AGENT_STATE_UNAVAILABLE",
                format!("读不了当前授权快照：{error}"),
            )
        })?;
        if let Some(snapshot) = snapshot {
            let allowed = snapshot.by_grant_id(&task_grant.id).is_some_and(|record| {
                record.grant.status == crate::auth::GrantStatus::Active
                    && record.grant.permissions.write
            });
            if !allowed {
                task.state = State::Stopped;
                task.finished_at_ms = Some(run::now_ms());
                save(&dir, &task)?;
                return Err(AgentError::new(
                    "GRANT_REVOKED",
                    format!(
                        "发起该任务的 grant「{}」已撤销或不再具备写权限，任务已作废",
                        task_grant.name
                    ),
                ));
            }
        }
    }
    let agent = change
        .agent
        .map(str::trim)
        .filter(|agent| !agent.is_empty())
        .unwrap_or(&task.agent)
        .to_string();
    let switched = agent != task.agent;
    let profile = find_profile(data_home, &agent)?;
    let keep = |value: &str| (!switched && !value.is_empty()).then(|| value.to_string());
    let model = change
        .model
        .map(str::to_string)
        .or_else(|| keep(&task.model));
    let effort = change
        .effort
        .map(str::to_string)
        .or_else(|| keep(&task.effort));
    let (model, effort) = profile
        .resolve(model.as_deref(), effort.as_deref())
        .map_err(|message| AgentError::new("INVALID_ARGUMENT", message))?;
    check_approval(data_home, &profile, &task.agent_approval)?;
    let shown = |value: &str| {
        if value.is_empty() {
            "默认".to_string()
        } else {
            value.to_string()
        }
    };
    let mut changes = Vec::new();
    if switched {
        changes.push(format!("agent {} → {agent}", task.agent));
    }
    if model != task.model {
        changes.push(format!("model {} → {}", shown(&task.model), shown(&model)));
    }
    if effort != task.effort {
        changes.push(format!(
            "effort {} → {}",
            shown(&task.effort),
            shown(&effort)
        ));
    }
    task.agent = agent;
    task.model = model;
    task.effort = effort;
    task.approval_changes = changes;
    let prompt = fs::read_to_string(dir.join(store::PROMPT_FILE)).map_err(|error| {
        AgentError::new(
            "AGENT_STATE_UNAVAILABLE",
            format!("读不了存下的提示：{error}"),
        )
    })?;
    let search_path = executable_search_path(data_home, Path::new(&task.workspace_root));
    launch(data_home, dir, task, profile, prompt, search_path)
}

/// 要"自行判断"那一档，档案里就得有 `self_command`。没有就拒，**不退回全放开**：那等于背着用户把权放大。
/// 起之前查一次；ask 档放行时再查一次（这期间 `agents.toml` 可能改过）。
fn check_approval(
    data_home: &Path,
    profile: &AgentProfile,
    agent_approval: &str,
) -> Result<(), AgentError> {
    if agent_approval != "self" || profile.supports_self_approval() {
        return Ok(());
    }
    let supported: Vec<String> = profiles(data_home)?
        .into_values()
        .filter(AgentProfile::supports_self_approval)
        .map(|profile| profile.name)
        .collect();
    Err(AgentError::new(
        "AGENT_APPROVAL_UNSUPPORTED",
        format!(
            "{} 没有\"自行判断、自行批准\"那一档，而这个项目设的是 agent-approval=self。有这一档的：{}。\
             要用 {} 就换一个 Agent，或者请用户改成 agent-approval=all（一键批准所有操作）",
            profile.name,
            supported.join("、"),
            profile.name
        ),
    ))
}

fn launch(
    data_home: &Path,
    dir: PathBuf,
    mut task: AgentTask,
    profile: AgentProfile,
    prompt: String,
    search_path: Option<OsString>,
) -> Result<AgentTask, AgentError> {
    check_approval(data_home, &profile, &task.agent_approval)?;
    let agents_root = store::root(data_home);
    check_unknown_outcome(&agents_root, &task.project_id)?;
    let owner = crate::tools::runs::take_owner_lock(&agents_root, |_| {}).ok_or_else(|| {
        AgentError::new(
            "AGENT_STATE_UNAVAILABLE",
            format!("拿不到 {} 下的进程锁，委派没起", agents_root.display()),
        )
    })?;
    let root = PathBuf::from(&task.workspace_root);
    run::reserve(&task.task_id, &root).map_err(|other| busy(&other))?;
    task.state = State::Dispatching;
    task.owner = Some(owner);
    task.owner_pid = Some(std::process::id());
    task.dispatched_at_ms = Some(run::now_ms());
    task.failure = None;
    if let Err(error) = save(&dir, &task) {
        run::release(&task.task_id);
        return Err(error);
    }
    let total_timeout = Duration::from_secs(task.timeout_minutes * 60);
    run::launch(run::Launch {
        task,
        task_dir: dir,
        profile,
        prompt,
        total_timeout,
        remove_env: vec![crate::home::HOME_ENV.to_string()],
        set_env: vec![(
            crate::home::AI_SUBPROCESS_ENV.to_string(),
            crate::home::data_home_instance_token(data_home),
        )],
        search_path,
    })
    .map_err(|message| AgentError::new("AGENT_SPAWN_FAILED", message))
}

pub fn deny(data_home: &Path, task_id: &str) -> Result<AgentTask, AgentError> {
    let (dir, mut task) = get(data_home, task_id)?;
    if task.state != State::WaitingLocalApproval {
        return Err(not_in_state(&task, "等本机放行"));
    }
    task.state = State::Denied;
    task.finished_at_ms = Some(run::now_ms());
    save(&dir, &task)?;
    Ok(task)
}

/// 本机确认不再等待结局；不尝试停止进程。
pub fn dismiss(
    data_home: &Path,
    task_id: &str,
    note: Option<&str>,
) -> Result<AgentTask, AgentError> {
    let (dir, mut task) = get(data_home, task_id)?;
    if task.state != State::Unknown {
        return Err(not_in_state(&task, "结局未知"));
    }
    let note = note.unwrap_or_default();
    let handoff = handoff_dir(Path::new(&task.workspace_root), &task.task_id);
    let write_review = match fs::metadata(&handoff) {
        Ok(metadata) if metadata.is_dir() => store::write_private(
            &handoff.join("review.md"),
            &format!("# 审核：dismiss\n\n{note}\n"),
        ),
        Ok(_) => Err(std::io::Error::from(std::io::ErrorKind::NotADirectory)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    };
    write_review.map_err(|error| {
        AgentError::new(
            "AGENT_HANDOFF_UNAVAILABLE",
            format!("审核意见写不进去：{error}"),
        )
    })?;
    task.state = State::Rejected;
    task.review = Some(Review {
        verdict: "dismiss".into(),
        note: note.into(),
        at_ms: run::now_ms(),
    });
    save(&dir, &task)?;
    Ok(task)
}

/// 叫停：在跑的停进程（异步收尾，状态稍后变成 stopped）；还在等放行的直接作废。
pub fn stop(data_home: &Path, task_id: &str) -> Result<AgentTask, AgentError> {
    let (dir, mut task) = get(data_home, task_id)?;
    match task.state {
        State::WaitingLocalApproval => {
            task.state = State::Stopped;
            task.finished_at_ms = Some(run::now_ms());
            save(&dir, &task)?;
            Ok(task)
        }
        State::Dispatching | State::Running if run::request_stop(&task.task_id) => Ok(task),
        State::Dispatching | State::Running => Err(AgentError::new(
            "AGENT_NOT_HERE",
            format!(
                "任务 {} 是 pid {} 的 gld 进程起的，不在这个进程里，停不了；在起它的那个进程里停（一般是守护进程：gld agent stop）",
                task.task_id,
                task.owner_pid.map_or("?".into(), |pid| pid.to_string())
            ),
        )),
        _ => Err(not_in_state(&task, "在跑或等放行")),
    }
}

/// `gld grant rm` 时收尾：这把 grant 起的任务，在跑的叫停、等放行的作废（RFC-0009 第 5 节）。
/// 返回动了几个。在跑的只有起它的进程停得了，`gld grant rm` 走守护进程，正是那个进程。
pub fn stop_for_grant(data_home: &Path, grant_id: &str) -> usize {
    list(data_home, None)
        .into_iter()
        .filter(|task| {
            task.grant
                .as_ref()
                .is_some_and(|grant| grant.id == grant_id)
                && !task.state.is_finished()
        })
        .filter(|task| stop(data_home, &task.task_id).is_ok())
        .count()
}

/// 启动或重启时对照持久授权快照，清理所有已撤销 grant 残留的未收尾委派任务（兜底崩溃或重启打断的延迟回收窗口）。
pub fn sweep_revoked_grants(data_home: &Path) -> usize {
    let Ok(Some(snapshot)) = crate::auth::AccessStore::read_snapshot_in(data_home) else {
        return 0;
    };
    snapshot
        .records()
        .iter()
        .filter(|record| record.grant.status == crate::auth::GrantStatus::Revoked)
        .map(|record| stop_for_grant(data_home, &record.grant.id))
        .sum()
}

/// 审核：Agent 跑完以后给结论，意见存进任务记录和交接目录的 `review.md`。
pub fn review(
    data_home: &Path,
    task_id: &str,
    verdict: &str,
    note: &str,
) -> Result<AgentTask, AgentError> {
    let (dir, mut task) = get(data_home, task_id)?;
    if task.is_unresolved_unknown() {
        return Err(unknown_outcome(&task));
    }
    let state = match verdict {
        "accept" => State::Accepted,
        "reject" => State::Rejected,
        other => {
            return Err(AgentError::new(
                "INVALID_ARGUMENT",
                format!("verdict 只能是 accept 或 reject，给的是「{other}」"),
            ))
        }
    };
    if !task.state.is_finished() || matches!(task.state, State::Denied | State::Expired) {
        return Err(not_in_state(&task, "已经跑完"));
    }
    task.state = state;
    task.review = Some(Review {
        verdict: verdict.to_string(),
        note: note.to_string(),
        at_ms: run::now_ms(),
    });
    let handoff = handoff_dir(Path::new(&task.workspace_root), &task.task_id);
    if handoff.is_dir() {
        let _ = fs::write(
            handoff.join("review.md"),
            format!("# 审核：{verdict}\n\n{note}\n"),
        );
    }
    save(&dir, &task)?;
    Ok(task)
}

/// 按任务 id 找。命令行敲完整的 uuid 太长：给前 4 位以上、只对得上一个就认。
pub fn get(data_home: &Path, task_id: &str) -> Result<(PathBuf, AgentTask), AgentError> {
    let agents_root = store::root(data_home);
    let task_id = resolve_id(&agents_root, task_id)?;
    let dir = store::find(&agents_root, &task_id)
        .ok_or_else(|| AgentError::new("AGENT_TASK_NOT_FOUND", format!("没有任务 {task_id}")))?;
    let task = store::read(&dir).ok_or_else(|| {
        AgentError::new(
            "AGENT_STATE_UNAVAILABLE",
            format!("{} 读不出来", dir.display()),
        )
    })?;
    let task = settle(&agents_root, &dir, task);
    Ok((dir, task))
}

fn resolve_id(agents_root: &Path, given: &str) -> Result<String, AgentError> {
    let given = given.trim();
    if store::valid_id(given) {
        return Ok(given.to_string());
    }
    let not_found = || AgentError::new("AGENT_TASK_NOT_FOUND", format!("没有任务 {given}"));
    if given.len() < 4 || !given.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
        return Err(not_found());
    }
    let matches: Vec<String> = store::list(agents_root, None)
        .into_iter()
        .map(|(_, task)| task.task_id)
        .filter(|id| id.starts_with(given))
        .collect();
    match matches.as_slice() {
        [one] => Ok(one.clone()),
        [] => Err(not_found()),
        many => Err(AgentError::new(
            "AGENT_TASK_AMBIGUOUS",
            format!(
                "{given} 对得上 {} 个任务，多给几位：{}",
                many.len(),
                many.join("、")
            ),
        )),
    }
}

/// 全部任务（给了项目 id 就只看这个项目），新的在前。
pub fn list(data_home: &Path, project_id: Option<&str>) -> Vec<AgentTask> {
    let agents_root = store::root(data_home);
    store::list(&agents_root, project_id)
        .into_iter()
        .map(|(dir, task)| settle(&agents_root, &dir, task))
        .collect()
}

/// 等它跑完，最多等 `max`。不在跑的立刻返回。
pub fn wait(
    data_home: &Path,
    task_id: &str,
    max: Duration,
) -> Result<(PathBuf, AgentTask), AgentError> {
    let deadline = Instant::now() + max;
    loop {
        let (dir, task) = get(data_home, task_id)?;
        if !task.state.is_active() || Instant::now() >= deadline {
            return Ok((dir, task));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// pid 为 `owner_pid` 的 gld 进程起的、还在跑的委派。`gld daemon restart` 动手前看这个。
pub fn running_under(data_home: &Path, owner_pid: u32) -> Vec<AgentTask> {
    list(data_home, None)
        .into_iter()
        .filter(|task| task.state.is_active() && task.owner_pid == Some(owner_pid))
        .collect()
}

/// 当前 `data_home` 下所有活着的委派 Agent 子进程 PID（跨项目、跨主体）。
pub fn active_pids(data_home: &Path) -> Vec<u32> {
    list(data_home, None)
        .into_iter()
        .filter(|task| task.state.is_active())
        .filter_map(|task| task.pid.or(task.owner_pid))
        .collect()
}

/// 项目里的交接目录。
pub fn handoff_dir(workspace_root: &Path, task_id: &str) -> PathBuf {
    workspace_root.join(".gld").join("handoff").join(task_id)
}

fn busy(other: &str) -> AgentError {
    AgentError::new(
        "AGENT_TASK_RUNNING",
        format!(
            "这个项目已经有委派在跑（任务 {other}），同一个项目同时只许一个；等它跑完或者先停掉"
        ),
    )
}

fn not_in_state(task: &AgentTask, wanted: &str) -> AgentError {
    AgentError::new(
        "AGENT_TASK_STATE",
        format!(
            "任务 {} 现在是 {}，要{wanted}才行",
            task.task_id,
            task.state.as_str()
        ),
    )
}

fn check_unknown_outcome(agents_root: &Path, project_id: &str) -> Result<(), AgentError> {
    if let Some(task) = store::list(agents_root, Some(project_id))
        .into_iter()
        .filter(|(_, task)| task.state.is_active() || task.state == State::Unknown)
        .map(|(dir, task)| settle(agents_root, &dir, task))
        .find(AgentTask::is_unresolved_unknown)
    {
        return Err(unknown_outcome(&task));
    }
    Ok(())
}

fn unknown_outcome(task: &AgentTask) -> AgentError {
    AgentError::new(
        "AGENT_TASK_UNKNOWN",
        format!(
            "委派任务 {id} 的结局未知，Agent 进程可能仍在跑。请在本机检查项目和进程，确认后运行 gld agent dismiss {id}；不要重起同一工作",
            id = task.task_id
        ),
    )
}

fn save(dir: &Path, task: &AgentTask) -> Result<(), AgentError> {
    store::write(dir, task).map_err(|error| {
        AgentError::new(
            "AGENT_STATE_UNAVAILABLE",
            format!("任务记录写不进去：{error}"),
        )
    })
}

/// 读到的状态要是已经不成立了，改过来并写回去（下一个读的人看到的是同一个结论）。
///
/// - `dispatching` / `running`：本进程起的却不在本进程的表里，或者起它的进程不在了 → `unknown`。不猜结局、不杀那个 pid。
/// - `waiting_local_approval` 超过 24 小时 → `expired`。
fn settle(agents_root: &Path, dir: &Path, mut task: AgentTask) -> AgentTask {
    let changed = match task.state {
        State::Dispatching | State::Running => {
            let lost = match task.owner.as_deref() {
                Some(owner) if owner == crate::tools::runs::instance_id() => {
                    if run::is_live(&task.task_id) {
                        false
                    } else {
                        // 手里这份可能是它收尾之前读的。收尾是写完记录才从表里拿掉（`run::finish`），
                        // 所以表里没有它的时候，盘上已经是结局了：以盘上的为准，别拿 `unknown` 盖掉。
                        if let Some(latest) = store::read(dir) {
                            if !latest.state.is_active() {
                                return latest;
                            }
                            task = latest;
                        }
                        true
                    }
                }
                Some(owner) => !crate::tools::runs::owner_alive(agents_root, owner),
                None => true,
            };
            if lost {
                let message = if task.state == State::Running {
                    "结果未知：gld 在 Agent 运行期间中断，进程可能仍在跑"
                } else {
                    "派发结果未知：gld 在起 Agent 前后中断，进程可能已经在跑"
                };
                task.state = State::Unknown;
                task.failure = Some(message.into());
            }
            lost
        }
        State::WaitingLocalApproval => {
            let expired =
                run::now_ms().saturating_sub(task.created_at_ms) >= APPROVAL_TTL.as_millis() as u64;
            if expired {
                task.state = State::Expired;
            }
            expired
        }
        _ => false,
    };
    if changed {
        task.finished_at_ms = Some(run::now_ms());
        let _ = store::write(dir, &task);
    }
    task
}

/// 建交接目录 `.gld/handoff/<任务 id>/`。`.gld/` 第一次建时放一个只写 `*` 的 `.gitignore`，
/// 整个目录不进 git status，也就不会被算成 Agent 的改动。
fn prepare_handoff(root: &Path, task_id: &str, brief: Option<&str>) -> Result<String, String> {
    let gld_dir = root.join(".gld");
    let handoff_root = gld_dir.join("handoff");
    let first_gld = !gld_dir.exists();
    let first_handoff = !handoff_root.exists();
    let dir = handoff_dir(root, task_id);
    fs::create_dir_all(&dir).map_err(|error| format!("建不了 {}：{error}", dir.display()))?;
    // `.gld/` 是 Planning 也在用的目录，规矩跟它（planning::store 的 ignore_self_in_git）：只在第一次建出来时
    // 放只写 `*` 的 `.gitignore`。用户删掉它是想让团队共享 Goal / Plan，不补回来。
    if first_gld {
        let _ = fs::write(
            gld_dir.join(".gitignore"),
            "# gld 在这个项目里的本地状态，默认不进版本库\n*\n",
        );
    }
    // 交接目录自己再放一个：哪怕用户共享了 `.gld/`，交接文件（Agent 写的报告、审核意见）也不进版本库，
    // 跑前跑后的 git 快照也就不会把它们算成 Agent 的改动。
    if first_handoff {
        let ignore = handoff_root.join(".gitignore");
        fs::write(&ignore, "*\n")
            .map_err(|error| format!("写不了 {}：{error}", ignore.display()))?;
    }
    if let Some(brief) = brief {
        fs::write(dir.join("brief.md"), brief)
            .map_err(|error| format!("写不了 brief.md：{error}"))?;
    }
    Ok(format!(".gld/handoff/{task_id}"))
}

/// 用户的提示后面加的固定尾巴：交接目录在哪、全权直接改、别提交、结尾写四段 recap。
fn compose_prompt(prompt: &str, task_id: &str, handoff: &str, has_brief: bool) -> String {
    let brief = if has_brief {
        "先读其中的 brief.md（背景、约束、验收标准）。"
    } else {
        ""
    };
    format!(
        "{prompt}\n\n---\n以下是 gld 加的说明（委派任务 {task_id}）：\n\
         - 交接目录：{handoff}/。{brief}\n\
         - 你有全部权限，直接在这个项目里动手改，改完自己跑相关的测试。\n\
         - 不要 git commit、不要推送：改动留在工作区，做完交回审核。\n\
         - 结束时最后一条消息写一段 recap，分四段：做了什么；改了哪些文件；跑了什么验证、结果如何；没做完的和下一步。\n\
         - 要交代的内容多，就把详细报告写到 {handoff}/report.md。\n"
    )
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) fn write_unknown_task(
    data_home: &Path,
    workspace: &Path,
    dispatched_at_ms: Option<u64>,
) -> AgentTask {
    let task: AgentTask = serde_json::from_value(serde_json::json!({
        "task_id": uuid::Uuid::new_v4().to_string(),
        "project_id": crate::tools::runs::project_id(workspace),
        "workspace_root": workspace,
        "workspace_name": "test",
        "agent": "fake",
        "caller": "local",
        "prompt_preview": "test",
        "state": "unknown",
        "created_at_ms": 1,
        "dispatched_at_ms": dispatched_at_ms
    }))
    .unwrap();
    let dir = store::task_dir(&store::root(data_home), &task.project_id, &task.task_id);
    store::write(&dir, &task).unwrap();
    task
}
