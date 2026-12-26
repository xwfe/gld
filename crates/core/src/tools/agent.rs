//! `agent_manage`：AI 把一段活委派给本机 Agent，做完交回审核（RFC-0009）。
//!
//! 把关都在这一层：
//!
//! - 项目开关 `agent-delegation` 是 off 就不让起（默认 off）；ask 档存下来等用户在本机 `gld agent approve`。
//! - 起、审、停：服务自己的凭据，和 `gld grant add --write` 发的 grant。只读 grant、浏览器地址的 grant 不行：
//!   Agent 是全权跑的，等于把全权借给了凭据的持有人（RFC-0009 第 5 节）。
//! - 只看得见、只动得了**这个项目**的任务；grant 进来的只看得见自己起的，别人的当作不存在（和命令会话按调用方分开同一个道理）。
//! - Plan 模式下起不了（`manage::action_is_mutating` 把 start 算成写，分发层统一拦）。

use std::path::Path;
use std::time::Duration;

use serde_json::{json, Value};

use crate::agents::{self, store::State, AgentError, Approval, StartRequest, TaskDetail};
use crate::auth::AuthContext;
use crate::tools::workspace::WorkspaceError;
use crate::tools::ToolContext;

/// `wait` 单次最多等多久、起跑的总时长上限，都在 `tools::args::BOUNDED` 里：wait 和
/// exec_command 一样最多 30 秒（经 OpenAI 隧道时官方上限 120 秒）。
pub const ACTIONS: &[&str] = &[
    "agents", "start", "status", "wait", "diff", "review", "stop", "list",
];

pub fn agent_manage(
    ctx: &ToolContext,
    caller: &AuthContext,
    args: &Value,
) -> Result<Value, WorkspaceError> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let data_home = crate::home::data_home().map_err(|error| {
        tool_error(
            "AGENT_STATE_UNAVAILABLE",
            format!("找不到数据目录：{error}"),
            "storage",
        )
    })?;
    match action {
        "agents" => agent_profiles(ctx, &data_home),
        "list" => Ok(list(ctx, caller, &data_home)),
        "start" => {
            may_delegate(caller, "start")?;
            start(ctx, caller, &data_home, args)
        }
        "status" => {
            let (dir, task) = this_project_task(ctx, caller, &data_home, args)?;
            Ok(present(agents::detail(&dir, task)))
        }
        "wait" => {
            let secs = crate::tools::args::bounded(args, "agent_manage", "wait_seconds");
            let (_, task) = this_project_task(ctx, caller, &data_home, args)?;
            let (dir, task) = agents::wait(&data_home, &task.task_id, Duration::from_secs(secs))
                .map_err(convert)?;
            Ok(present(agents::detail(&dir, task)))
        }
        "diff" => {
            let (dir, task) = this_project_task(ctx, caller, &data_home, args)?;
            let offset = args.get("offset").and_then(Value::as_u64);
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .filter(|path| !path.is_empty());
            let max = crate::tools::args::bounded(args, "agent_manage", "max_bytes") as usize;
            let page = agents::diff_page(&dir, &task, offset, path, max).map_err(convert)?;
            Ok(present_page(page))
        }
        "review" => {
            may_delegate(caller, "review")?;
            let (dir, task) = this_project_task(ctx, caller, &data_home, args)?;
            let verdict = string_arg(args, "verdict")?;
            let note = args.get("note").and_then(Value::as_str).unwrap_or_default();
            let task = agents::review(&data_home, &task.task_id, verdict, note).map_err(convert)?;
            let mut value = present(agents::detail(&dir, task));
            // 审核的人刚看完 diff，回包不再带一遍：审查 §50 那一轮光这一项就 143 KB。要再看用 status 或 action=diff。
            if let Some(object) = value.as_object_mut() {
                for key in ["diff", "diff_truncated", "diff_next_offset"] {
                    object.remove(key);
                }
            }
            Ok(value)
        }
        "stop" => {
            may_delegate(caller, "stop")?;
            let (dir, task) = this_project_task(ctx, caller, &data_home, args)?;
            let task = agents::stop(&data_home, &task.task_id).map_err(convert)?;
            Ok(present(agents::detail(&dir, task)))
        }
        other => Err(WorkspaceError::invalid_argument(format!(
            "agent_manage action「{other}」不认识。可用：{}",
            ACTIONS.join(", ")
        ))),
    }
}

fn start(
    ctx: &ToolContext,
    caller: &AuthContext,
    data_home: &Path,
    args: &Value,
) -> Result<Value, WorkspaceError> {
    let approval = match ctx.agent_delegation.as_str() {
        "ask" => Approval::Ask,
        "auto" => Approval::Auto,
        _ => {
            let name = if ctx.workspace_name.is_empty() {
                "<项目>"
            } else {
                ctx.workspace_name.as_str()
            };
            return Err(WorkspaceError::ToolDetails {
                code: "AGENT_DELEGATION_OFF",
                message: format!(
                    "这个项目没开委派。要开，请用户在本机运行 gld set {name} agent-delegation=ask（每次要他点头）或 =auto；Agent 会全权跑。"
                ),
                category: "permission",
                retryable: false,
                details: json!({ "setting": "agent-delegation", "current": ctx.agent_delegation }),
            });
        }
    };
    let agent = string_arg(args, "agent")?;
    if !allowed(ctx, agent) {
        return Err(WorkspaceError::ToolDetails {
            code: "AGENT_NOT_ALLOWED",
            message: format!(
                "这个项目只让委派给 {}（用户在本机用 agents=… 列的，填的是有订阅的几家）。换其中一个，或者请用户把 {agent} 加进名单",
                ctx.agents_allowed.join("、")
            ),
            category: "permission",
            retryable: false,
            details: json!({ "setting": "agents", "allowed": ctx.agents_allowed }),
        });
    }
    let task = agents::start(StartRequest {
        data_home,
        workspace_root: ctx.workspace.root(),
        workspace_name: &ctx.workspace_name,
        caller: caller.id().key(),
        grant: caller.grant().map(|grant| agents::store::TaskGrant {
            id: grant.id.clone(),
            name: grant.name.clone(),
        }),
        agent,
        prompt: string_arg(args, "prompt")?,
        brief: args.get("brief").and_then(Value::as_str),
        client_request_id: args.get("client_request_id").and_then(Value::as_str),
        approval,
        agent_approval: &ctx.agent_approval,
        model: args.get("model").and_then(Value::as_str),
        effort: args.get("effort").and_then(Value::as_str),
        timeout_minutes: args.get("timeout_minutes").and_then(Value::as_u64),
        search_path: ctx.executable_path_env(),
    })
    .map_err(convert)?;
    let (dir, task) = agents::get(data_home, &task.task_id).map_err(convert)?;
    Ok(present(agents::detail(&dir, task)))
}

/// 项目的 `agents` 名单里有没有它；名单是空的就是不限。
fn allowed(ctx: &ToolContext, agent: &str) -> bool {
    ctx.agents_allowed.is_empty() || ctx.agents_allowed.iter().any(|name| name == agent)
}

fn agent_profiles(ctx: &ToolContext, data_home: &Path) -> Result<Value, WorkspaceError> {
    let profiles = agents::profiles(data_home).map_err(convert)?;
    // 名单里写了却没有档案的：多半是名字写错，或者 agents.toml 里还没加，单独列出来。
    let missing: Vec<&String> = ctx
        .agents_allowed
        .iter()
        .filter(|name| !profiles.contains_key(name.as_str()))
        .collect();
    let search_path = ctx.executable_path_env();
    let rows: Vec<Value> = profiles
        .values()
        .filter(|profile| allowed(ctx, &profile.name))
        .map(|profile| {
            let program = profile.command.first().cloned().unwrap_or_default();
            let installed = gld_runtime::exec::resolve_system_program(
                &program,
                ctx.workspace.root(),
                search_path.as_deref(),
            )
            .is_some();
            json!({
                "name": profile.name,
                "program": program,
                "installed": installed,
                "result_from": profile.result.from,
                "self_approval": profile.supports_self_approval(),
                // 默认模型、推理强度（null 就是用这家自己配置里的），能不能在 start 时提议，强度能取哪些值。
                "model": (!profile.model.is_empty()).then_some(&profile.model),
                "effort": (!profile.effort.is_empty()).then_some(&profile.effort),
                "model_choice": !profile.model_args.is_empty(),
                "effort_choice": !profile.effort_args.is_empty(),
                "efforts": profile.efforts,
            })
        })
        .collect();
    Ok(json!({
        "delegation": ctx.agent_delegation,
        "approval": ctx.agent_approval,
        // 用户在本机列的名单（填的是有订阅、登过录的）。null 表示没列、所有档案都在下面。
        "allowed": (!ctx.agents_allowed.is_empty()).then_some(&ctx.agents_allowed),
        "listed_without_profile": missing,
        "agents": rows,
        "agents_toml": agents::agents_toml(data_home).display().to_string(),
        "note": if ctx.agent_approval == "self" {
            "approval=self: agents run non-interactively in their own auto-approval mode and decide for themselves what is safe; only agents with self_approval=true can start. The finished task comes back as awaiting_review."
        } else {
            "approval=all: agents run non-interactively with full permissions (every operation approved); the finished task comes back as awaiting_review."
        }
    }))
}

fn list(ctx: &ToolContext, caller: &AuthContext, data_home: &Path) -> Value {
    let project_id = crate::tools::runs::project_id(&canonical(ctx.workspace.root()));
    let tasks: Vec<Value> = agents::list(data_home, Some(&project_id))
        .into_iter()
        .filter(|task| visible_to(caller, task))
        .take(50)
        .map(|task| {
            json!({
                "task_id": task.task_id,
                "agent": task.agent,
                "state": task.state,
                "created_at_ms": task.created_at_ms,
                "prompt_preview": task.prompt_preview.chars().take(200).collect::<String>(),
            })
        })
        .collect();
    json!({ "tasks": tasks })
}

/// 本机操作员可管理项目任务；外部客户端只看自己的稳定身份所创建的任务。
fn visible_to(caller: &AuthContext, task: &agents::store::AgentTask) -> bool {
    caller.is_local_operator() || task.caller == caller.id().key()
}

/// 按 task_id 找，而且必须是这个项目的、这个调用方看得见的：别的项目的、别人用 grant 看不到的任务当作不存在。
fn this_project_task(
    ctx: &ToolContext,
    caller: &AuthContext,
    data_home: &Path,
    args: &Value,
) -> Result<(std::path::PathBuf, agents::store::AgentTask), WorkspaceError> {
    let given = string_arg(args, "task_id")?;
    let (dir, task) = agents::get(data_home, given).map_err(convert)?;
    let here = crate::tools::runs::project_id(&canonical(ctx.workspace.root()));
    if task.project_id != here || !visible_to(caller, &task) {
        return Err(convert(AgentError {
            code: "AGENT_TASK_NOT_FOUND",
            message: format!("这个项目没有任务 {given}"),
        }));
    }
    Ok((dir, task))
}

/// 回包：任务详情加一句"下一步做什么"。
///
/// diff 超过一页（64 KB）时不附第一页，只给 `file_stats` 让 AI 挑着读：按路径排序，第一页常常全是生成的数据，
/// 审查 §50、§54 两轮都是，一次回包 143 KB 对审代码没用。`diff` 为 null、`diff_next_offset` 为 0，从头读也接得上。
/// 本机 `gld agent show` 不走这里，照样打第一页和全文在哪。
fn present(mut detail: TaskDetail) -> Value {
    if detail.diff_truncated {
        detail.diff = None;
        detail.diff_next_offset = Some(0);
    }
    let short = detail.task.task_id.chars().take(8).collect::<String>();
    let id = detail.task.task_id.clone();
    let next = match detail.task.state {
        State::WaitingLocalApproval => format!(
            "Ask the user to approve it on this machine with `gld agent approve {short}` (or deny it), then call agent_manage action=wait task_id={id}."
        ),
        State::Dispatching | State::Running => format!(
            "Call agent_manage action=wait task_id={id} (up to 30 s per call) until the state changes. The project's apply_patch and exec_command are refused while it runs."
        ),
        State::Stopped | State::Interrupted
            if detail.task.dispatched_at_ms.is_some() && detail.task.started_at_ms.is_none() =>
        {
            "This delegation ended before the agent process started; there is no task diff to review."
                .to_string()
        }
        State::AwaitingReview | State::Failed | State::Timeout | State::Stopped | State::Interrupted => {
            let diff = if detail.diff_truncated {
                format!(
                    "This task's own diff (working tree before vs after the agent ran) is {} bytes, too big to include, so the diff field is null. file_stats lists every changed file with its added/deleted lines, diff_offset and diff_bytes: read the files you need with agent_manage action=diff task_id={id} path=<a path from file_stats> (add max_bytes=4096 to peek at a big data file), or page through all of it from offset=0.",
                    detail.task.diff_bytes.unwrap_or(0)
                )
            } else {
                "The diff field is this task's own change (working tree before vs after the agent ran).".to_string()
            };
            let committed = if detail.task.head_moved {
                " HEAD moved while it ran: the agent committed although told not to; the diff still covers those changes."
            } else {
                ""
            };
            format!(
                "Review it yourself. {diff} git_diff compares with HEAD and also shows any earlier uncommitted changes.{committed} Run the relevant tests with exec_command, then agent_manage action=review task_id={id} verdict=accept|reject note=\"what you checked\". The agent's own claims are not evidence."
            )
        }
        State::Unknown => format!(
            "The outcome is unknown and the agent may still be running. Ask the user to inspect the project and processes locally, then run `gld agent dismiss {id}`. Do not restart the same work."
        ),
        State::Rejected => "Rejected. To continue, start a new task whose prompt or brief includes the review note.".to_string(),
        _ => "Nothing to do for this task.".to_string(),
    };
    let mut value = serde_json::to_value(&detail).unwrap_or_else(|_| json!({}));
    if let Some(object) = value.as_object_mut() {
        object.insert("next_action".into(), Value::String(next));
        // 原样输出、提示全文只在本机看：给 AI 的是 recap、报告和最后一段输出。
        // 提示预览是 AI 自己写的，每次 status / wait / review 原样回去最多 2 KB、线上翻倍（审查 §57 量的：等审核那次回包里
        // 它最大）；发起人（含哪把 grant）、gld 进程和项目哈希是本机记账用的，AI 拿去也做不了什么。本机 `gld agent show` 照样都有。
        for key in [
            "caller",
            "grant",
            "prompt_preview",
            "owner",
            "owner_pid",
            "pid",
            "project_id",
        ] {
            object.remove(key);
        }
    }
    value
}

fn present_page(page: agents::DiffPage) -> Value {
    let path_arg = page
        .path
        .as_deref()
        .map(|path| format!(" path={path}"))
        .unwrap_or_default();
    let next = match (page.next_offset, page.path.as_deref()) {
        (Some(offset), _) => format!(
            "More follows: call agent_manage action=diff task_id={}{path_arg} offset={offset}.",
            page.task_id
        ),
        (None, Some(path)) => format!("That is the end of {path} in this task's diff."),
        (None, None) => "That is the end of this task's diff.".to_string(),
    };
    let mut value = serde_json::to_value(&page).unwrap_or_else(|_| json!({}));
    if let Some(object) = value.as_object_mut() {
        object.insert("next_action".into(), Value::String(next));
    }
    value
}

fn may_delegate(caller: &AuthContext, action: &str) -> Result<(), WorkspaceError> {
    if caller.may_delegate() {
        return Ok(());
    }
    Err(WorkspaceError::ToolDetails {
        code: "AGENT_DELEGATION_NOT_ALLOWED",
        message: format!(
            "这次授权不能 {action} 委派：需要项目写权限，并使用 OAuth 或 API token；URL 凭据不能委派 Agent。"
        ),
        category: "permission",
        retryable: false,
        details: json!({ "action": action }),
    })
}

fn string_arg<'a>(args: &'a Value, key: &str) -> Result<&'a str, WorkspaceError> {
    args.get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| WorkspaceError::invalid_argument(format!("agent_manage 这个动作要 {key}")))
}

fn convert(error: AgentError) -> WorkspaceError {
    let category = match error.code {
        "INVALID_ARGUMENT" | "AGENT_UNKNOWN" | "AGENT_APPROVAL_UNSUPPORTED" => "argument",
        "AGENT_TASK_RUNNING"
        | "AGENT_TASK_STATE"
        | "AGENT_REQUEST_CONFLICT"
        | "AGENT_TASK_UNKNOWN" => "conflict",
        "AGENT_TASK_NOT_FOUND" | "AGENT_TASK_AMBIGUOUS" | "AGENT_DIFF_UNAVAILABLE" => "not_found",
        _ => "runtime",
    };
    tool_error(error.code, error.message, category)
}

fn tool_error(code: &'static str, message: String, category: &'static str) -> WorkspaceError {
    WorkspaceError::ToolDetails {
        code,
        message,
        category,
        retryable: false,
        details: json!({}),
    }
}

fn canonical(path: &Path) -> std::path::PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_keyed_start_distinguishes_omitted_and_explicit_timeouts() {
        let home = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let ctx = ToolContext::for_test(workspace.path().into(), home.path().join("harness"))
            .unwrap()
            .with_agent_delegation("ask");
        let caller = AuthContext::local_operator();
        let mut args = json!({
            "agent": "codex",
            "prompt": "test",
            "client_request_id": "same-key",
        });
        let first = start(&ctx, &caller, home.path(), &args).unwrap();
        assert_eq!(first["timeout_minutes"], agents::DEFAULT_TIMEOUT_MINUTES);
        args["timeout_minutes"] = json!(agents::DEFAULT_TIMEOUT_MINUTES);
        let error = start(&ctx, &caller, home.path(), &args).unwrap_err();
        assert!(matches!(
            error,
            WorkspaceError::ToolDetails {
                code: "AGENT_REQUEST_CONFLICT",
                category: "conflict",
                ..
            }
        ));
    }

    #[test]
    fn persisted_runs_and_agent_tasks_follow_grant_identity_across_reopen_and_rotation() {
        use crate::auth::access_store::{AccessRecord, AccessStore, CredentialRecord};
        use crate::tools::runs::RunLog;
        use gld_policy::{CredentialKind, Grant, GrantPermissions, GrantStatus, ProjectScope};

        let home = tempfile::tempdir().expect("home");
        let workspace = tempfile::tempdir().expect("workspace");
        let context = || {
            ToolContext::for_test(workspace.path().into(), home.path().join("harness"))
                .expect("context")
        };
        let ctx = context();
        let project_id = crate::tools::runs::project_id(&canonical(ctx.workspace.root()));
        let access = AccessStore::open_in(home.path()).expect("access");
        let mut record = AccessRecord {
            grant: Grant {
                id: "grant-original".into(),
                name: "client".into(),
                scope: ProjectScope::AllProjects,
                permissions: GrantPermissions {
                    write: true,
                    ..Default::default()
                },
                status: GrantStatus::Active,
            },
            credential: CredentialRecord::prepare(
                "credential-original".into(),
                CredentialKind::Token,
                "test-secret-original",
                1,
                100,
                None,
                Vec::new(),
            )
            .expect("credential"),
        };
        access.insert(record.clone()).expect("insert");
        let caller = access
            .reader()
            .authenticate_token("hub", "credential-original", "test-secret-original", 100)
            .expect("authenticated");
        let original_key = caller.id().key().to_string();
        let tasks_root = agents::store::root(home.path());
        let runs_root = home.path().join("runs");
        let own = uuid::Uuid::new_v4().to_string();
        let legacy = uuid::Uuid::new_v4().to_string();
        for (id, owner) in [(&own, original_key.as_str()), (&legacy, "grant:client")] {
            let task: agents::store::AgentTask = serde_json::from_value(json!({
                "task_id": id,
                "project_id": project_id,
                "workspace_root": workspace.path(),
                "workspace_name": "test",
                "agent": "codex",
                "caller": owner,
                "grant": {"id": "grant-original", "name": "client"},
                "prompt_preview": "test",
                "state": "awaiting_review",
                "created_at_ms": 100
            }))
            .expect("task");
            agents::store::write(
                &agents::store::task_dir(&tasks_root, &project_id, id),
                &task,
            )
            .expect("persist task");
            RunLog::new(runs_root.clone(), &project_id, owner)
                .start(id, "true", None, 0, None)
                .expect("persist run")
                .finish("exited", Some(0), 0);
        }
        let legacy_dir = agents::store::task_dir(&tasks_root, &project_id, &legacy);
        let legacy_bytes = std::fs::read(legacy_dir.join(agents::store::TASK_FILE)).unwrap();
        drop(ctx);
        drop(caller);
        drop(access);

        // 每次从持久授权和任务重新读取；不复用原 AuthContext 或内存会话。
        for change in 0..4 {
            let access = AccessStore::open_in(home.path()).expect("reopen access");
            match change {
                1 => record.grant.permissions.write = false,
                2 => record.grant.name = "renamed-client".into(),
                3 => {
                    record.credential = CredentialRecord::prepare(
                        "credential-original".into(),
                        CredentialKind::Token,
                        "test-secret-rotated",
                        2,
                        100,
                        None,
                        Vec::new(),
                    )
                    .expect("rotated credential");
                }
                _ => {}
            }
            access.update(record.clone()).expect("update");
            drop(access);
            let access = AccessStore::open_in(home.path()).expect("reopen updated access");
            let reader = access.reader();
            let secret = if change == 3 {
                assert!(reader
                    .authenticate_token("hub", "credential-original", "test-secret-original", 100)
                    .is_err());
                "test-secret-rotated"
            } else {
                "test-secret-original"
            };
            let caller = reader
                .authenticate_token("hub", "credential-original", secret, 100)
                .expect("current credential");
            assert_eq!(caller.id().key(), original_key);
            assert_eq!(caller.grant().unwrap().permissions.write, change == 0);
            let ctx = context();
            let listed = list(&ctx, &caller, home.path());
            assert_eq!(listed["tasks"].as_array().unwrap().len(), 1);
            assert_eq!(listed["tasks"][0]["task_id"], own);
            assert!(
                this_project_task(&ctx, &caller, home.path(), &json!({"task_id": own})).is_ok()
            );
            assert!(
                this_project_task(&ctx, &caller, home.path(), &json!({"task_id": legacy})).is_err()
            );
            let runs = RunLog::new(runs_root.clone(), &project_id, caller.id().key());
            assert_eq!(runs.list().len(), 1);
            assert!(runs.load(&own).is_some());
            assert!(runs.load(&legacy).is_none());
        }

        let access = AccessStore::open_in(home.path()).expect("reopen access");
        access.revoke("grant-original").expect("revoke");
        record.grant.id = "grant-recreated".into();
        record.credential.id = "credential-recreated".into();
        access.insert(record).expect("recreate with same name");
        drop(access);
        let access = AccessStore::open_in(home.path()).expect("reopen recreated access");
        let caller = access
            .reader()
            .authenticate_token("hub", "credential-recreated", "test-secret-rotated", 100)
            .expect("recreated credential");
        let ctx = context();
        assert!(list(&ctx, &caller, home.path())["tasks"]
            .as_array()
            .unwrap()
            .is_empty());
        for id in [&own, &legacy] {
            assert!(
                this_project_task(&ctx, &caller, home.path(), &json!({"task_id": id})).is_err()
            );
        }
        let runs = RunLog::new(runs_root.clone(), &project_id, caller.id().key());
        assert!(runs.list().is_empty());
        assert!(runs.load(&own).is_none());
        assert!(runs.load(&legacy).is_none());
        assert_eq!(agents::list(home.path(), Some(&project_id)).len(), 2);
        assert_eq!(
            std::fs::read(legacy_dir.join(agents::store::TASK_FILE)).unwrap(),
            legacy_bytes
        );
        assert_eq!(
            agents::store::read(&legacy_dir).unwrap().caller,
            "grant:client"
        );
        assert!(RunLog::new(runs_root, &project_id, &original_key)
            .load(&own)
            .is_some());
    }

    #[test]
    fn same_grant_different_oauth_clients_cannot_share_agent_tasks() {
        use gld_policy::{
            CredentialKind, Grant, GrantPermissions, GrantStatus, McpSubject, ProjectScope,
        };
        let client = |name: &str| {
            AuthContext::verified_mcp(
                "hub",
                Grant {
                    id: "same-grant".into(),
                    name: "Team project".into(),
                    scope: ProjectScope::Selected(vec!["project".into()]),
                    permissions: GrantPermissions {
                        write: true,
                        ..Default::default()
                    },
                    status: GrantStatus::Active,
                },
                CredentialKind::OAuth,
                McpSubject::OAuth {
                    client_id: name.into(),
                },
            )
            .unwrap()
        };
        let alice = client("alice");
        let task: agents::store::AgentTask = serde_json::from_value(json!({
            "task_id": "task",
            "project_id": "project",
            "workspace_root": "/w",
            "workspace_name": "w",
            "agent": "codex",
            "caller": alice.id().key(),
            "grant": {"id":"same-grant","name":"Team project"},
            "prompt_preview": "fix",
            "state": "waiting_local_approval",
            "created_at_ms": 1
        }))
        .unwrap();
        assert!(visible_to(&alice, &task));
        assert!(!visible_to(&client("bob"), &task));
        assert!(visible_to(&AuthContext::local_operator(), &task));
    }

    /// 给 AI 的回包不带它自己写的提示、也不带 gld 本机记账的字段；审核要的照样都在。
    #[test]
    fn the_reply_leaves_out_the_prompt_and_local_bookkeeping() {
        let detail: TaskDetail = serde_json::from_value(json!({
            "task_id": "3f2a0000-0000-4000-8000-000000000000",
            "project_id": "e930f331b3792b0af10be1e667a89bae",
            "workspace_root": "/w",
            "workspace_name": "w",
            "agent": "codex",
            "caller": "local",
            "prompt_preview": "在 math_utils.py 末尾新增 quartiles(values) 和 iqr(values)……",
            "state": "awaiting_review",
            "created_at_ms": 1,
            "pid": 4242,
            "owner": "0000000000000000000000000000beef",
            "owner_pid": 32869,
            "recap": "做了什么：……",
            "file_stats": [{ "path": "a.py", "added": 1, "deleted": 0 }],
            "handoff_dir": "/w/.gld/handoff/x",
            "diff": "diff --git a/a.py b/a.py\n+x\n"
        }))
        .expect("detail");
        let value = present(detail);
        for gone in [
            "caller",
            "prompt_preview",
            "owner",
            "owner_pid",
            "pid",
            "project_id",
        ] {
            assert!(value.get(gone).is_none(), "{gone} 不该回给 AI：{value}");
        }
        for kept in [
            "task_id",
            "state",
            "recap",
            "file_stats",
            "diff",
            "next_action",
        ] {
            assert!(value.get(kept).is_some(), "{kept} 要在：{value}");
        }
    }

    /// diff 超过一页：给 AI 的回包不附第一页（审查 §54：两轮的第一页都是生成的数据，一次 143 KB），
    /// 下一步说清怎么按文件读、从哪接着读。不超过一页的照样整份附上。
    #[test]
    fn a_big_diff_is_left_out_and_the_reply_says_how_to_read_it() {
        let detail = |diff: &str, truncated: bool, next: Option<u64>| -> TaskDetail {
            serde_json::from_value(json!({
                "task_id": "3f2a0000-0000-4000-8000-000000000000",
                "project_id": "p",
                "workspace_root": "/w",
                "workspace_name": "w",
                "agent": "codex",
                "caller": "local",
                "prompt_preview": "fix",
                "state": "awaiting_review",
                "created_at_ms": 1,
                "diff_bytes": 171539,
                "handoff_dir": "/w/.gld/handoff/x",
                "diff": diff,
                "diff_truncated": truncated,
                "diff_next_offset": next
            }))
            .expect("detail")
        };
        let value = present(detail("diff --git a/x b/x\n", true, Some(65530)));
        assert!(value["diff"].is_null(), "{value}");
        assert_eq!(value["diff_truncated"], true);
        assert_eq!(value["diff_next_offset"], 0, "不附第一页，从头读得从 0 起");
        let next = value["next_action"].as_str().unwrap_or("");
        assert!(
            next.contains("171539 bytes")
                && next.contains("action=diff task_id=3f2a0000-0000-4000-8000-000000000000 path=")
                && next.contains("max_bytes=4096")
                && next.contains("offset=0"),
            "{next}"
        );

        let small = present(detail("diff --git a/x b/x\n+one\n", false, None));
        assert_eq!(small["diff"], "diff --git a/x b/x\n+one\n");
        assert!(small["next_action"]
            .as_str()
            .unwrap_or("")
            .contains("The diff field is this task's own change"));

        let page = present_page(agents::DiffPage {
            task_id: "t".into(),
            path: None,
            offset: 65530,
            next_offset: None,
            total_bytes: 70000,
            diff: String::new(),
        });
        assert!(page["next_offset"].is_null(), "{page}");
        assert!(page["next_action"].as_str().unwrap_or("").contains("end"));

        // 按文件读时，下一页的调用要带上同一个 path，不然读出去就到了下一个文件。
        let page = present_page(agents::DiffPage {
            task_id: "t".into(),
            path: Some("gen_cases.py".into()),
            offset: 170000,
            next_offset: Some(235530),
            total_bytes: 300000,
            diff: String::new(),
        });
        assert_eq!(page["path"], "gen_cases.py");
        assert!(
            page["next_action"]
                .as_str()
                .unwrap_or("")
                .contains("action=diff task_id=t path=gen_cases.py offset=235530"),
            "{page}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn agent_profiles_and_delegation_resolve_configured_executable_paths() {
        use std::os::unix::fs::PermissionsExt;

        let home = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let bin_dir = home.path().join("custom-agent-bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        let helper = bin_dir.join("custom-node-helper");
        std::fs::write(&helper, "#!/bin/sh\necho helper-ok\n").unwrap();
        std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();

        let fake_agent = bin_dir.join("custom-codex-probe");
        std::fs::write(
            &fake_agent,
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'probe 2.0'; exit 0; fi\ncat >/dev/null\ncustom-node-helper\n",
        )
        .unwrap();
        std::fs::set_permissions(&fake_agent, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(
            agents::agents_toml(home.path()),
            "[agents.probe]\ncommand = [\"custom-codex-probe\"]\nresult = { from = \"stdout\" }\n",
        )
        .unwrap();

        let bare_ctx = ToolContext::for_test(workspace.path().into(), home.path().join("harness"))
            .unwrap()
            .with_agent_delegation("auto");
        let before = agent_profiles(&bare_ctx, home.path()).unwrap();
        let probe_before = before["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == "probe")
            .unwrap();
        assert_eq!(
            probe_before["installed"], false,
            "不在系统 PATH 时默认应为未安装"
        );

        let configured_ctx = bare_ctx.with_agent_runtime(vec![bin_dir], String::new());
        let after = agent_profiles(&configured_ctx, home.path()).unwrap();
        let probe_after = after["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == "probe")
            .unwrap();
        assert_eq!(
            probe_after["installed"], true,
            "配置 executable_paths 后应识别为已安装"
        );

        let caller = AuthContext::local_operator();
        let started = start(
            &configured_ctx,
            &caller,
            home.path(),
            &json!({ "agent": "probe", "prompt": "run helper" }),
        )
        .unwrap();
        let task_id = started["task_id"].as_str().unwrap();
        let (_, finished) = agents::wait(home.path(), task_id, Duration::from_secs(5)).unwrap();
        assert_eq!(finished.state, State::AwaitingReview);
        assert_eq!(finished.agent_version.as_deref(), Some("probe 2.0"));
        assert_eq!(finished.recap.as_deref(), Some("helper-ok"));
    }
}
