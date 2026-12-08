use serde::Deserialize;
use serde_json::{json, Value};

use crate::auth::AuthContext;
use crate::planning::completion::{completion_report, valid_record_id, CompletionTarget};
use crate::planning::{
    GoalStatus, PlanStatus, PlanStepStatus, PlanningLinkKind, PlanningLinkTarget, PlanningService,
    PlanningState, ReviewOutcome, PLANNING_RELATIVE_PATH,
};

use super::context::ToolContext;
use super::workspace::{tool_ok, WorkspaceError, WorkspaceResult};

pub fn planning_state(ctx: &ToolContext, args: &Value) -> WorkspaceResult<Value> {
    let state = service(ctx).state().map_err(storage_error)?;
    let completion = if args.get("goal_id").is_some() || args.get("plan_id").is_some() {
        Some(completion_for(ctx, &state, args)?)
    } else {
        None
    };
    let mut value = json!({
        "storage_path": PLANNING_RELATIVE_PATH,
        "state": state
    });
    if let Some(completion) = completion {
        value["completion"] = completion;
    }
    Ok(tool_ok(value))
}

pub fn planning_completion(ctx: &ToolContext, args: &Value) -> WorkspaceResult<Value> {
    if args.as_object().is_some_and(|object| {
        object
            .keys()
            .any(|key| !matches!(key.as_str(), "action" | "goal_id" | "plan_id"))
    }) {
        return Err(WorkspaceError::invalid_argument(
            "completion only accepts goal_id or plan_id; it does not update planning state.",
        ));
    }
    let state = service(ctx).state().map_err(storage_error)?;
    Ok(tool_ok(json!({
        "completion": completion_for(ctx, &state, args)?,
        "storage_path": PLANNING_RELATIVE_PATH
    })))
}

fn completion_for(
    ctx: &ToolContext,
    state: &PlanningState,
    args: &Value,
) -> WorkspaceResult<Value> {
    let (kind, id, target) = match (args.get("goal_id"), args.get("plan_id")) {
        (Some(_), None) => {
            let id = required_string(args, "goal_id")?;
            (
                "Goal",
                id,
                state
                    .goals
                    .iter()
                    .find(|goal| goal.id == id)
                    .map(CompletionTarget::Goal),
            )
        }
        (None, Some(_)) => {
            let id = required_string(args, "plan_id")?;
            (
                "Plan",
                id,
                state
                    .plans
                    .iter()
                    .find(|plan| plan.id == id)
                    .map(CompletionTarget::Plan),
            )
        }
        _ => {
            return Err(WorkspaceError::invalid_argument(
                "completion requires exactly one explicit goal_id or plan_id.",
            ))
        }
    };
    let target = target.ok_or_else(|| WorkspaceError::Tool {
        code: "PLANNING_TARGET_NOT_FOUND",
        message: format!("{kind} {id} is not in this workspace's planning state."),
        category: "validation",
        retryable: false,
    })?;
    Ok(completion_report(state, target, &ctx.harness))
}

pub fn create_goal(ctx: &ToolContext, args: &Value) -> WorkspaceResult<Value> {
    let title = required_string(args, "title")?;
    let objective = required_string(args, "objective")?;
    let planning = service(ctx);
    let goal = planning
        .create_goal(
            title,
            objective,
            string_list(args.get("success_criteria"))?,
            string_list(args.get("constraints"))?,
        )
        .map_err(storage_error)?;
    let goal = planning
        .update_goal(&goal.id, None, None, None, None, None, Some(true))
        .map_err(storage_error)?;
    Ok(tool_ok(json!({
        "goal": goal,
        "focused": true,
        "storage_path": PLANNING_RELATIVE_PATH
    })))
}

pub fn update_goal(ctx: &ToolContext, args: &Value) -> WorkspaceResult<Value> {
    let goal_id = required_string(args, "goal_id")?;
    let status = optional_enum::<GoalStatus>(args, "status")?;
    if matches!(
        status,
        Some(GoalStatus::Completed | GoalStatus::AwaitingAcceptance | GoalStatus::Archived)
    ) {
        return Err(WorkspaceError::invalid_argument(
            "AI cannot complete/archive a Goal directly. Use request_goal_review when work is ready for human acceptance.",
        ));
    }
    let goal = service(ctx)
        .update_goal(
            goal_id,
            optional_string(args, "title"),
            optional_string(args, "objective"),
            status,
            optional_string_list(args.get("constraints"))?,
            optional_string_list(args.get("completed_criteria_ids"))?,
            args.get("focus").and_then(Value::as_bool),
        )
        .map_err(storage_error)?;
    Ok(tool_ok(
        json!({"goal": goal, "storage_path": PLANNING_RELATIVE_PATH}),
    ))
}

pub fn create_plan(ctx: &ToolContext, args: &Value) -> WorkspaceResult<Value> {
    let title = required_string(args, "title")?;
    let objective = required_string(args, "objective")?;
    let planning = service(ctx);
    let plan = planning
        .create_plan(
            optional_string(args, "goal_id"),
            title,
            objective,
            string_list(args.get("steps"))?,
        )
        .map_err(storage_error)?;
    let plan = planning
        .update_plan(&plan.id, Some(PlanStatus::Active), Vec::new(), Some(true))
        .map_err(storage_error)?;
    Ok(tool_ok(json!({
        "plan": plan,
        "focused": true,
        "storage_path": PLANNING_RELATIVE_PATH
    })))
}

pub fn update_plan(ctx: &ToolContext, args: &Value) -> WorkspaceResult<Value> {
    let plan_id = required_string(args, "plan_id")?;
    let status = optional_enum::<PlanStatus>(args, "status")?;
    if matches!(
        status,
        Some(PlanStatus::Completed | PlanStatus::AwaitingAcceptance | PlanStatus::Archived)
    ) {
        return Err(WorkspaceError::invalid_argument(
            "AI cannot complete/archive a Plan directly. Use request_plan_review when work is ready for human acceptance.",
        ));
    }
    let step_updates = args
        .get("step_updates")
        .map(|value| serde_json::from_value::<Vec<StepUpdate>>(value.clone()))
        .transpose()
        .map_err(|error| {
            WorkspaceError::invalid_argument(format!("invalid step_updates: {error}"))
        })?
        .unwrap_or_default()
        .into_iter()
        .map(|update| (update.step_id, update.status, update.notes))
        .collect();
    let plan = service(ctx)
        .update_plan(
            plan_id,
            status,
            step_updates,
            args.get("focus").and_then(Value::as_bool),
        )
        .map_err(storage_error)?;
    Ok(tool_ok(
        json!({"plan": plan, "storage_path": PLANNING_RELATIVE_PATH}),
    ))
}

pub fn request_goal_review(
    ctx: &ToolContext,
    caller: &AuthContext,
    args: &Value,
) -> WorkspaceResult<Value> {
    reject_caller_source(args)?;
    let outcome = service(ctx)
        .request_goal_review(
            required_string(args, "goal_id")?,
            required_string(args, "summary")?,
            link_source(caller),
            &ctx.harness,
        )
        .map_err(storage_error)?;
    let goal = requested(outcome)?;
    Ok(tool_ok(json!({
        "review_request": goal.review_request,
        "goal": goal,
        "awaiting_human_acceptance": true,
        "storage_path": PLANNING_RELATIVE_PATH
    })))
}

pub fn request_plan_review(
    ctx: &ToolContext,
    caller: &AuthContext,
    args: &Value,
) -> WorkspaceResult<Value> {
    reject_caller_source(args)?;
    let outcome = service(ctx)
        .request_plan_review(
            required_string(args, "plan_id")?,
            required_string(args, "summary")?,
            link_source(caller),
            &ctx.harness,
        )
        .map_err(storage_error)?;
    let plan = requested(outcome)?;
    Ok(tool_ok(json!({
        "review_request": plan.review_request,
        "plan": plan,
        "awaiting_human_acceptance": true,
        "storage_path": PLANNING_RELATIVE_PATH
    })))
}

fn requested<T>(outcome: ReviewOutcome<T>) -> WorkspaceResult<T> {
    match outcome {
        ReviewOutcome::Requested(target) => Ok(target),
        ReviewOutcome::EvidenceNotSatisfied {
            assessment,
            blockers,
        } => Err(WorkspaceError::ToolDetails {
            code: "REVIEW_EVIDENCE_NOT_SATISFIED",
            message: format!(
                "declared requirements must be evidence_satisfied before requesting acceptance; completion is {assessment}"
            ),
            category: "validation",
            retryable: false,
            details: json!({"assessment": assessment, "blockers": blockers}),
        }),
    }
}

pub fn link_task(ctx: &ToolContext, caller: &AuthContext, args: &Value) -> WorkspaceResult<Value> {
    reject_caller_source(args)?;
    let plan_id = required_string(args, "plan_id")?.to_string();
    let task_id = required_string(args, "task_id")?.to_string();
    let required = optional_bool(args, "required")?.unwrap_or(true);
    // Harness 按 `<task_id>.json` 拼路径读记录；不合格式的 ID 不能交给它。
    if !valid_record_id(&task_id) {
        return Err(WorkspaceError::Tool {
            code: "TASK_RECORD_MISMATCH",
            message: "task_id must be a Harness task id".into(),
            category: "validation",
            retryable: false,
        });
    }
    let task = ctx
        .harness
        .task(&task_id)
        .map_err(|error| WorkspaceError::Tool {
            code: error.code(),
            message: error.to_string(),
            category: "validation",
            retryable: false,
        })?;
    let link = service(ctx)
        .link_task(
            &plan_id,
            &task_id,
            required,
            link_source(caller),
            &task,
            ctx.harness.workspace_id(),
        )
        .map_err(storage_error)?;
    Ok(tool_ok(json!({
        "link": link,
        "storage_path": PLANNING_RELATIVE_PATH
    })))
}

pub fn unlink_task(
    ctx: &ToolContext,
    caller: &AuthContext,
    args: &Value,
) -> WorkspaceResult<Value> {
    reject_caller_source(args)?;
    let link = service(ctx)
        .unlink_task(required_string(args, "link_id")?, link_source(caller))
        .map_err(storage_error)?;
    Ok(tool_ok(json!({
        "link": link,
        "storage_path": PLANNING_RELATIVE_PATH
    })))
}

pub fn declare_requirement(
    ctx: &ToolContext,
    caller: &AuthContext,
    args: &Value,
) -> WorkspaceResult<Value> {
    reject_caller_source(args)?;
    let kind = match required_string(args, "kind")? {
        "check" => PlanningLinkKind::Check,
        "review" => PlanningLinkKind::Review,
        "artifact" => PlanningLinkKind::Artifact,
        "waiver" => PlanningLinkKind::Waiver,
        other => {
            return Err(WorkspaceError::invalid_argument(format!(
                "declare_requirement kind must be check, review, artifact or waiver, got {other}"
            )))
        }
    };
    let target = link_target(args)?;
    let path = optional_string(args, "path");
    let path = match (kind, path) {
        (PlanningLinkKind::Artifact, Some(path)) => Some(normalize_artifact_path(&path)?),
        (_, path) => path,
    };
    let link = service(ctx)
        .declare_requirement(
            kind,
            target,
            optional_bool(args, "required")?,
            optional_string(args, "title"),
            optional_string(args, "command"),
            path,
            optional_string(args, "requirement_id"),
            optional_string(args, "reason"),
            link_source(caller),
        )
        .map_err(storage_error)?;
    Ok(tool_ok(json!({
        "link": link,
        "storage_path": PLANNING_RELATIVE_PATH
    })))
}

pub fn revoke_requirement(
    ctx: &ToolContext,
    caller: &AuthContext,
    args: &Value,
) -> WorkspaceResult<Value> {
    reject_caller_source(args)?;
    let link = service(ctx)
        .revoke_requirement(required_string(args, "link_id")?, link_source(caller))
        .map_err(storage_error)?;
    Ok(tool_ok(json!({
        "link": link,
        "storage_path": PLANNING_RELATIVE_PATH
    })))
}

fn reject_caller_source(args: &Value) -> WorkspaceResult<()> {
    if args.get("source").is_some() {
        return Err(WorkspaceError::invalid_argument(
            "source is derived from the caller and cannot be supplied",
        ));
    }
    Ok(())
}

fn link_source(caller: &AuthContext) -> Value {
    let mut source = json!({
        "authority": if caller.is_local_operator() {
            "operator"
        } else if caller.actions_workspace_id().is_some() {
            "actions"
        } else {
            "mcp"
        },
        "caller_id": caller.id().key(),
    });
    if let Some(kind) = caller.credential_kind() {
        source["credential_kind"] = json!(kind);
    }
    if let Some(grant_id) = caller.id().grant_id() {
        source["grant_id"] = json!(grant_id);
    }
    source
}

fn link_target(args: &Value) -> WorkspaceResult<PlanningLinkTarget> {
    let plan_id = optional_string(args, "plan_id");
    let goal_id = optional_string(args, "goal_id");
    let criterion_id = optional_string(args, "criterion_id");
    if plan_id.is_some() == goal_id.is_some() {
        return Err(WorkspaceError::invalid_argument(
            "link target must be exactly one of plan_id or goal_id",
        ));
    }
    if criterion_id.is_some() && goal_id.is_none() {
        return Err(WorkspaceError::invalid_argument(
            "criterion_id requires goal_id",
        ));
    }
    Ok(PlanningLinkTarget {
        plan_id,
        goal_id,
        criterion_id,
    })
}

#[derive(Debug, Deserialize)]
struct StepUpdate {
    step_id: String,
    status: PlanStepStatus,
    #[serde(default)]
    notes: Option<String>,
}

fn service(ctx: &ToolContext) -> PlanningService {
    PlanningService::new(ctx.workspace.root())
}

fn required_string<'a>(args: &'a Value, key: &str) -> WorkspaceResult<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| WorkspaceError::invalid_argument(format!("{key} is required")))
}

fn optional_string(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn optional_bool(args: &Value, key: &str) -> WorkspaceResult<Option<bool>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_bool()
            .map(Some)
            .ok_or_else(|| WorkspaceError::invalid_argument(format!("{key} must be a boolean"))),
    }
}

fn normalize_artifact_path(raw: &str) -> WorkspaceResult<String> {
    let raw = raw.trim();
    let invalid = || WorkspaceError::invalid_argument("artifact path must be a relative path");
    if raw.is_empty() || raw.contains('\\') || raw.starts_with('/') {
        return Err(invalid());
    }
    if raw.len() >= 2 {
        let bytes = raw.as_bytes();
        if bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            return Err(invalid());
        }
    }
    let mut parts = Vec::new();
    for segment in raw.split('/') {
        if segment.is_empty() || segment == ".." || segment.contains(':') {
            return Err(invalid());
        }
        if segment == "." {
            continue;
        }
        parts.push(segment);
    }
    if parts.is_empty() {
        return Err(invalid());
    }
    Ok(parts.join("/"))
}

fn string_list(value: Option<&Value>) -> WorkspaceResult<Vec<String>> {
    optional_string_list(value).map(Option::unwrap_or_default)
}

fn optional_string_list(value: Option<&Value>) -> WorkspaceResult<Option<Vec<String>>> {
    value
        .map(|value| {
            serde_json::from_value::<Vec<String>>(value.clone())
                .map_err(|error| WorkspaceError::invalid_argument(error.to_string()))
        })
        .transpose()
}

fn optional_enum<T>(args: &Value, key: &str) -> WorkspaceResult<Option<T>>
where
    T: serde::de::DeserializeOwned,
{
    args.get(key)
        .map(|value| {
            serde_json::from_value(value.clone()).map_err(|error| {
                WorkspaceError::invalid_argument(format!("invalid {key}: {error}"))
            })
        })
        .transpose()
}

fn storage_error(error: crate::error::AppError) -> WorkspaceError {
    let message = error.to_string();
    if let Some((code, detail)) = message.split_once(": ") {
        if let Some(code) = planning_error_code(code) {
            return WorkspaceError::Tool {
                code,
                message: detail.to_string(),
                category: if code == "PLANNING_SCHEMA_UNSUPPORTED" {
                    "storage"
                } else {
                    "validation"
                },
                retryable: false,
            };
        }
    }
    WorkspaceError::Tool {
        code: "PLANNING_STORE_ERROR",
        message,
        category: "storage",
        retryable: false,
    }
}

fn planning_error_code(code: &str) -> Option<&'static str> {
    match code {
        "INVALID_ARGUMENT" => Some("INVALID_ARGUMENT"),
        "LINK_TARGET_NOT_FOUND" => Some("LINK_TARGET_NOT_FOUND"),
        "LINK_CRITERION_NOT_FOUND" => Some("LINK_CRITERION_NOT_FOUND"),
        "LINK_LIMIT_REACHED" => Some("LINK_LIMIT_REACHED"),
        "LINK_REQUIREMENT_NOT_FOUND" => Some("LINK_REQUIREMENT_NOT_FOUND"),
        "LINK_ALREADY_DECLARED" => Some("LINK_ALREADY_DECLARED"),
        "PLANNING_LINK_NOT_FOUND" => Some("PLANNING_LINK_NOT_FOUND"),
        "PLANNING_LINK_KIND_MISMATCH" => Some("PLANNING_LINK_KIND_MISMATCH"),
        "PLANNING_LINK_REVOKED" => Some("PLANNING_LINK_REVOKED"),
        "PLANNING_SCHEMA_UNSUPPORTED" => Some("PLANNING_SCHEMA_UNSUPPORTED"),
        "TASK_RECORD_MISMATCH" => Some("TASK_RECORD_MISMATCH"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn mcp_goal_and_plan_tools_share_project_local_state() {
        let workspace = tempdir().expect("workspace");
        let harness = tempdir().expect("harness");
        let ctx =
            ToolContext::for_test(workspace.path().to_path_buf(), harness.path().to_path_buf())
                .expect("context");

        let goal = create_goal(
            &ctx,
            &json!({
                "title": "Goal mode",
                "objective": "Persist goal state",
                "success_criteria": ["Stored in workspace"]
            }),
        )
        .expect("goal");
        let goal_id = goal["goal"]["id"].as_str().expect("goal id");
        create_plan(
            &ctx,
            &json!({
                "goal_id": goal_id,
                "title": "Plan mode",
                "objective": "Implement Plan",
                "steps": ["Model", "UI"]
            }),
        )
        .expect("plan");

        let state = planning_state(&ctx, &json!({})).expect("state");
        assert_eq!(state["state"]["goals"].as_array().unwrap().len(), 1);
        assert_eq!(state["state"]["plans"].as_array().unwrap().len(), 1);
        assert!(workspace.path().join(PLANNING_RELATIVE_PATH).exists());
    }

    #[test]
    fn redeclaring_with_different_required_or_reason_is_rejected() {
        let workspace = tempdir().expect("workspace");
        let harness = tempdir().expect("harness");
        let ctx =
            ToolContext::for_test(workspace.path().to_path_buf(), harness.path().to_path_buf())
                .expect("context");
        let plan = create_plan(
            &ctx,
            &json!({"title":"Plan","objective":"Build","steps":["Step"]}),
        )
        .expect("plan");
        let plan_id = plan["plan"]["id"].as_str().unwrap().to_string();
        let caller = AuthContext::local_operator();
        let state_path = workspace.path().join(PLANNING_RELATIVE_PATH);
        let snapshot = || std::fs::read(&state_path).expect("state bytes");
        let revision = || {
            planning_state(&ctx, &json!({})).unwrap()["state"]["revision"]
                .as_u64()
                .unwrap()
        };
        let assert_conflict = |result: WorkspaceResult<Value>, bytes: &[u8], rev: u64| {
            let error = result.expect_err("changed field must not be ignored");
            assert_eq!(error.code(), "LINK_ALREADY_DECLARED");
            assert_eq!(snapshot(), bytes);
            assert_eq!(revision(), rev);
        };

        let task = ctx.harness.start_task("link fixture").expect("task");
        link_task(
            &ctx,
            &caller,
            &json!({"plan_id": plan_id, "task_id": task.id}),
        )
        .expect("link");
        let (bytes, rev) = (snapshot(), revision());
        assert_conflict(
            link_task(
                &ctx,
                &caller,
                &json!({"plan_id": plan_id, "task_id": task.id, "required": false}),
            ),
            &bytes,
            rev,
        );

        let check_args =
            json!({"kind":"check", "plan_id": plan_id, "title":"cargo test", "required": true});
        let check = declare_requirement(&ctx, &caller, &check_args).expect("check");
        let check_id = check["link"]["id"].clone();
        let (bytes, rev) = (snapshot(), revision());
        assert_conflict(
            declare_requirement(
                &ctx,
                &caller,
                &json!({"kind":"check", "plan_id": plan_id, "title":"cargo test", "required": false}),
            ),
            &bytes,
            rev,
        );
        let again = declare_requirement(&ctx, &caller, &check_args).expect("same declaration");
        assert_eq!(again["link"]["id"], check_id);
        assert_eq!(snapshot(), bytes);

        let waiver = |reason: &str| {
            declare_requirement(
                &ctx,
                &caller,
                &json!({"kind":"waiver", "plan_id": plan_id, "requirement_id": check_id, "reason": reason}),
            )
        };
        waiver("a").expect("waiver");
        let (bytes, rev) = (snapshot(), revision());
        assert_conflict(waiver("b"), &bytes, rev);

        revoke_requirement(&ctx, &caller, &json!({"link_id": check_id})).expect("revoke");
        let fresh = declare_requirement(
            &ctx,
            &caller,
            &json!({"kind":"check", "plan_id": plan_id, "title":"cargo test", "required": false}),
        )
        .expect("redeclare after revoke");
        assert_ne!(fresh["link"]["id"], check_id);
        assert_eq!(fresh["link"]["required"], false);
    }

    #[test]
    fn planning_links_validate_idempotently_and_report_unverified_requirements() {
        let workspace = tempdir().expect("workspace");
        let harness = tempdir().expect("harness");
        let ctx =
            ToolContext::for_test(workspace.path().to_path_buf(), harness.path().to_path_buf())
                .expect("context");
        let goal = create_goal(
            &ctx,
            &json!({"title":"Goal","objective":"Ship","success_criteria":["Done"]}),
        )
        .expect("goal");
        let goal_id = goal["goal"]["id"].as_str().unwrap().to_string();
        let plan = create_plan(
            &ctx,
            &json!({"goal_id": goal_id, "title":"Plan","objective":"Build","steps":["Step"]}),
        )
        .expect("plan");
        let plan_id = plan["plan"]["id"].as_str().unwrap().to_string();
        let caller = AuthContext::local_operator();
        let revision = || {
            planning_state(&ctx, &json!({})).unwrap()["state"]["revision"]
                .as_u64()
                .unwrap()
        };

        let task = ctx.harness.start_task("link fixture").expect("task");
        let before = revision();
        let linked = link_task(
            &ctx,
            &caller,
            &json!({"plan_id": plan_id, "task_id": task.id}),
        )
        .expect("link");
        let link = linked["link"].clone();
        let link_id = link["id"].as_str().unwrap().to_string();
        assert_eq!(link["kind"], "task");
        assert_eq!(link["source"]["authority"], "operator");
        assert_eq!(revision(), before + 1);

        let again = link_task(
            &ctx,
            &caller,
            &json!({"plan_id": plan_id, "task_id": task.id}),
        )
        .expect("idempotent link");
        assert_eq!(again["link"]["id"], link_id);
        assert_eq!(
            revision(),
            before + 1,
            "duplicate link must not bump revision"
        );

        assert!(link_task(
            &ctx,
            &caller,
            &json!({"plan_id": plan_id, "task_id": task.id, "source": {"kind":"caller"}}),
        )
        .is_err());
        assert!(link_task(
            &ctx,
            &caller,
            &json!({"plan_id": plan_id, "task_id": "0".repeat(32)}),
        )
        .is_err());
        for task_id in ["../../outside", "../outside", "a/b", ""] {
            assert_eq!(
                link_task(
                    &ctx,
                    &caller,
                    &json!({"plan_id": plan_id, "task_id": task_id}),
                )
                .unwrap_err()
                .code(),
                if task_id.is_empty() {
                    "INVALID_ARGUMENT"
                } else {
                    "TASK_RECORD_MISMATCH"
                },
                "{task_id} must be rejected before reading a record"
            );
        }
        assert_eq!(
            link_task(
                &ctx,
                &caller,
                &json!({"plan_id": plan_id, "task_id": task.id, "required": "false"}),
            )
            .unwrap_err()
            .code(),
            "INVALID_ARGUMENT"
        );

        let check = declare_requirement(
            &ctx,
            &caller,
            &json!({"kind":"check","plan_id": plan_id, "title":"cargo test", "command":"cargo test"}),
        )
        .expect("check")
        ["link"]
            .clone();
        assert_eq!(check["required"], true);
        assert_eq!(check["status"], "declared");
        let check_id = check["id"].as_str().unwrap().to_string();
        assert_eq!(
            declare_requirement(
                &ctx,
                &caller,
                &json!({"kind":"check","plan_id":"missing-plan","title":"cargo test"}),
            )
            .unwrap_err()
            .code(),
            "LINK_TARGET_NOT_FOUND"
        );
        assert_eq!(
            declare_requirement(
                &ctx,
                &caller,
                &json!({"kind":"check","plan_id": plan_id, "title":"x", "required": "false"}),
            )
            .unwrap_err()
            .code(),
            "INVALID_ARGUMENT"
        );
        assert_eq!(
            declare_requirement(
                &ctx,
                &caller,
                &json!({"kind":"waiver","plan_id": plan_id, "requirement_id":"req-1", "reason":"accepted risk"}),
            )
            .unwrap_err()
            .code(),
            "LINK_REQUIREMENT_NOT_FOUND"
        );
        assert_eq!(
            declare_requirement(
                &ctx,
                &caller,
                &json!({"kind":"waiver","goal_id": goal_id, "requirement_id": check_id, "reason":"accepted risk"}),
            )
            .unwrap_err()
            .code(),
            "LINK_REQUIREMENT_NOT_FOUND"
        );
        let waiver = declare_requirement(
            &ctx,
            &caller,
            &json!({"kind":"waiver","plan_id": plan_id, "requirement_id": check_id, "reason":"accepted risk"}),
        )
        .expect("waiver")["link"]
            .clone();
        assert!(waiver.get("required").is_none());

        assert_eq!(
            revoke_requirement(&ctx, &caller, &json!({"link_id": link_id}))
                .unwrap_err()
                .code(),
            "PLANNING_LINK_KIND_MISMATCH"
        );
        assert_eq!(
            unlink_task(
                &ctx,
                &caller,
                &json!({"link_id": check["id"].as_str().unwrap()})
            )
            .unwrap_err()
            .code(),
            "PLANNING_LINK_KIND_MISMATCH"
        );
        assert_eq!(
            unlink_task(&ctx, &caller, &json!({"link_id": "missing"}))
                .unwrap_err()
                .code(),
            "PLANNING_LINK_NOT_FOUND"
        );
        let revoked = unlink_task(&ctx, &caller, &json!({"link_id": link_id})).expect("unlink")
            ["link"]
            .clone();
        assert_eq!(revoked["status"], "revoked");
        assert!(revoked["revoked_at"].is_string());

        let report = planning_completion(&ctx, &json!({"goal_id": goal_id})).expect("completion")
            ["completion"]
            .clone();
        let requirements = report["requirements"].as_array().unwrap();
        assert!(requirements.iter().any(|item| item["kind"] == "check"
            && item["verified"] == false
            && item["evidence"]["code"] == "CHECK_NOT_RUN"));
        assert!(requirements
            .iter()
            .any(|item| item["kind"] == "waiver" && item["approved"] == false));
        let gaps = report["evidence_assessment"]["gaps"].as_array().unwrap();
        assert!(!gaps.contains(&json!("required_checks_not_declared")));
        assert!(gaps.contains(&json!("waivers_not_approved")));
        assert!(!gaps.contains(&json!("current_snapshot_not_checked")));
        assert_eq!(report["evidence_assessment"]["status"], "blocked");
        assert_eq!(report["formal_completion"], false);
    }

    #[test]
    fn artifact_paths_are_lexical_and_do_not_require_existing_parents() {
        let workspace = tempdir().expect("workspace");
        let harness = tempdir().expect("harness");
        let ctx =
            ToolContext::for_test(workspace.path().to_path_buf(), harness.path().to_path_buf())
                .expect("context");
        let goal = create_goal(
            &ctx,
            &json!({"title":"Goal","objective":"Ship","success_criteria":["Done"]}),
        )
        .expect("goal");
        let plan = create_plan(
            &ctx,
            &json!({"goal_id": goal["goal"]["id"], "title":"Plan","objective":"Build","steps":["Step"]}),
        )
        .expect("plan");
        let plan_id = plan["plan"]["id"].as_str().unwrap().to_string();
        let caller = AuthContext::local_operator();

        let artifact = declare_requirement(
            &ctx,
            &caller,
            &json!({"kind":"artifact","plan_id": plan_id, "title":"report", "path":"dist/report.html"}),
        )
        .expect("artifact")["link"]
            .clone();
        assert_eq!(artifact["path"], "dist/report.html");
        assert!(!workspace.path().join("dist").exists());

        for path in [
            "/abs/report.html",
            "../report.html",
            "a/../../report.html",
            "C:/report.html",
            "\\\\server\\share\\report.html",
            "a//report.html",
            "a/C:/report.html",
            "report.html:stream",
        ] {
            assert_eq!(
                declare_requirement(
                    &ctx,
                    &caller,
                    &json!({"kind":"artifact","plan_id": plan_id, "title":"bad", "path": path}),
                )
                .unwrap_err()
                .code(),
                "INVALID_ARGUMENT",
                "{path} must be rejected"
            );
        }
    }

    fn grant_caller(grant_id: &str) -> AuthContext {
        AuthContext::verified_mcp(
            "project-entry",
            gld_policy::Grant {
                id: grant_id.into(),
                name: "Writer".into(),
                scope: gld_policy::ProjectScope::AllProjects,
                permissions: gld_policy::GrantPermissions::default(),
                status: gld_policy::GrantStatus::Active,
            },
            gld_policy::CredentialKind::Token,
            gld_policy::McpSubject::Token,
        )
        .expect("grant caller")
    }

    fn review_fixture() -> (
        tempfile::TempDir,
        tempfile::TempDir,
        ToolContext,
        String,
        String,
    ) {
        let workspace = tempdir().expect("workspace");
        let harness = tempdir().expect("harness");
        let ctx =
            ToolContext::for_test(workspace.path().to_path_buf(), harness.path().to_path_buf())
                .expect("context");
        let goal = create_goal(&ctx, &json!({"title":"Goal","objective":"Ship"})).expect("goal");
        let goal_id = goal["goal"]["id"].as_str().unwrap().to_string();
        let plan = create_plan(
            &ctx,
            &json!({"goal_id": goal_id, "title":"Plan","objective":"Build","steps":["Step"]}),
        )
        .expect("plan");
        let plan_id = plan["plan"]["id"].as_str().unwrap().to_string();
        (workspace, harness, ctx, goal_id, plan_id)
    }

    #[test]
    fn a_declared_target_without_satisfied_evidence_cannot_request_review() {
        let (workspace, _harness, ctx, goal_id, plan_id) = review_fixture();
        let caller = grant_caller("grant-1");
        declare_requirement(
            &ctx,
            &caller,
            &json!({"kind":"check","plan_id": plan_id,"title":"Tests","command":"cargo test"}),
        )
        .expect("declare");
        let path = workspace.path().join(PLANNING_RELATIVE_PATH);
        let before = std::fs::read(&path).expect("state");

        for result in [
            request_plan_review(
                &ctx,
                &caller,
                &json!({"plan_id": plan_id, "summary": "done"}),
            ),
            request_goal_review(
                &ctx,
                &caller,
                &json!({"goal_id": goal_id, "summary": "done"}),
            ),
        ] {
            let error = result.expect_err("evidence is not satisfied");
            assert_eq!(error.code(), "REVIEW_EVIDENCE_NOT_SATISFIED");
            let WorkspaceError::ToolDetails { details, .. } = error else {
                panic!("details expected");
            };
            assert_eq!(details["assessment"], "structure_blocked");
            assert!(!details["blockers"].as_array().unwrap().is_empty());
        }
        assert_eq!(
            std::fs::read(&path).expect("state"),
            before,
            "state unchanged"
        );
        let state = planning_state(&ctx, &json!({})).expect("state");
        assert_eq!(state["state"]["plans"][0]["status"], "active");
        assert!(state["state"]["plans"][0].get("review_request").is_none());
    }

    #[test]
    fn a_target_without_declarations_keeps_the_legacy_review_request() {
        let (_workspace, _harness, ctx, goal_id, plan_id) = review_fixture();
        let caller = grant_caller("grant-1");
        let plan = request_plan_review(
            &ctx,
            &caller,
            &json!({"plan_id": plan_id, "summary": "done"}),
        )
        .expect("legacy plan review");
        let request = &plan["review_request"];
        assert_eq!(request["gate"], "legacy_not_declared");
        assert_eq!(request["assessment"], "structure_blocked");
        assert_eq!(request["source"]["authority"], "mcp");
        assert_eq!(request["source"]["grant_id"], "grant-1");
        assert_eq!(request["requirements_digest"].as_str().unwrap().len(), 64);
        assert!(request["snapshot"]["fingerprint"].as_str().is_some());
        assert_eq!(plan["plan"]["status"], "awaiting_acceptance");
        assert_eq!(plan["plan"]["review_request"], *request);

        let goal = request_goal_review(
            &ctx,
            &caller,
            &json!({"goal_id": goal_id, "summary": "done"}),
        )
        .expect("legacy goal review");
        assert_eq!(goal["review_request"]["gate"], "legacy_not_declared");
        assert_eq!(goal["goal"]["status"], "awaiting_acceptance");
        assert_eq!(goal["goal"]["review_feedback"], Value::Null);
    }

    #[test]
    fn a_review_request_cannot_supply_its_own_source() {
        let (_workspace, _harness, ctx, _goal_id, plan_id) = review_fixture();
        let error = request_plan_review(
            &ctx,
            &AuthContext::local_operator(),
            &json!({"plan_id": plan_id, "summary": "done", "source": {"authority": "operator"}}),
        )
        .expect_err("source is derived");
        assert_eq!(error.code(), "INVALID_ARGUMENT");
    }

    fn link_id(output: WorkspaceResult<Value>) -> String {
        output.expect("link")["link"]["id"]
            .as_str()
            .unwrap()
            .to_string()
    }

    fn plan_completion(ctx: &ToolContext, plan_id: &str) -> Value {
        planning_completion(ctx, &json!({"plan_id": plan_id})).expect("completion")["completion"]
            .clone()
    }

    fn requirement<'a>(report: &'a Value, id: &str) -> &'a Value {
        report["requirements"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["link_id"] == id)
            .unwrap()
    }

    fn blocks(report: &Value, id: &str) -> bool {
        report["blockers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|blocker| blocker["id"] == id)
    }

    fn has_gap(report: &Value, gap: &str) -> bool {
        report["evidence_assessment"]["gaps"]
            .as_array()
            .unwrap()
            .contains(&json!(gap))
    }

    fn operator() -> Value {
        json!({"authority": "operator"})
    }

    #[test]
    fn an_approved_waiver_lifts_its_blocker_until_the_requirements_change() {
        let (workspace, _harness, ctx, _goal_id, plan_id) = review_fixture();
        let caller = grant_caller("grant-1");
        let check = link_id(declare_requirement(
            &ctx,
            &caller,
            &json!({"kind":"check","plan_id": plan_id,"title":"Tests","command":"cargo test"}),
        ));
        let waiver = link_id(declare_requirement(
            &ctx,
            &caller,
            &json!({"kind":"waiver","plan_id": plan_id,"title":"Skip","requirement_id": check,"reason":"flaky"}),
        ));

        let pending = plan_completion(&ctx, &plan_id);
        assert_eq!(requirement(&pending, &waiver)["approval_status"], "pending");
        assert_eq!(requirement(&pending, &waiver)["approved"], false);
        assert!(blocks(&pending, &check), "{pending}");
        assert!(has_gap(&pending, "waivers_not_approved"));

        let approved = service(&ctx)
            .approve_waiver(&waiver, operator())
            .expect("approve");
        assert_eq!(approved.approval.as_ref().unwrap().source, operator());
        let report = plan_completion(&ctx, &plan_id);
        let waived = requirement(&report, &check);
        assert_eq!(waived["evidence"]["status"], "not_run");
        assert_eq!(waived["verified"], false);
        assert_eq!(waived["waived_by"], waiver.as_str());
        assert!(!blocks(&report, &check), "{report}");
        assert_eq!(requirement(&report, &waiver)["approval_status"], "approved");
        assert_eq!(requirement(&report, &waiver)["approved"], true);
        assert!(!has_gap(&report, "waivers_not_approved"));

        let path = workspace.path().join(PLANNING_RELATIVE_PATH);
        let before = std::fs::read(&path).unwrap();
        service(&ctx)
            .approve_waiver(&waiver, operator())
            .expect("repeat");
        assert_eq!(
            std::fs::read(&path).unwrap(),
            before,
            "same digest is a no-op"
        );

        declare_requirement(
            &ctx,
            &caller,
            &json!({"kind":"check","plan_id": plan_id,"title":"Lint","command":"cargo clippy"}),
        )
        .expect("another check");
        let stale = plan_completion(&ctx, &plan_id);
        assert_eq!(requirement(&stale, &waiver)["approval_status"], "stale");
        assert_eq!(requirement(&stale, &waiver)["approved"], false);
        assert!(requirement(&stale, &check).get("waived_by").is_none());
        assert!(blocks(&stale, &check));
        assert!(has_gap(&stale, "waivers_not_approved"));

        let reapproved = service(&ctx)
            .approve_waiver(&waiver, operator())
            .expect("reapprove");
        assert_ne!(
            reapproved.approval.unwrap().requirements_digest,
            approved.approval.unwrap().requirements_digest
        );
        assert!(!blocks(&plan_completion(&ctx, &plan_id), &check));
    }

    #[test]
    fn rejecting_a_waiver_revokes_it_as_the_operator() {
        let (_workspace, _harness, ctx, _goal_id, plan_id) = review_fixture();
        let caller = grant_caller("grant-1");
        let check = link_id(declare_requirement(
            &ctx,
            &caller,
            &json!({"kind":"check","plan_id": plan_id,"title":"Tests","command":"cargo test"}),
        ));
        let waiver = link_id(declare_requirement(
            &ctx,
            &caller,
            &json!({"kind":"waiver","plan_id": plan_id,"title":"Skip","reason":"later","requirement_id": check}),
        ));
        service(&ctx)
            .approve_waiver(&waiver, operator())
            .expect("approve");
        let rejected = service(&ctx)
            .reject_waiver(&waiver, Some("needs real tests".into()), operator())
            .expect("reject");
        assert_eq!(
            rejected.status,
            crate::planning::PlanningLinkStatus::Revoked
        );
        let source = rejected.revoked_source.unwrap();
        assert_eq!(source["authority"], "operator");
        assert_eq!(source["reason"], "needs real tests");
        assert!(blocks(&plan_completion(&ctx, &plan_id), &check));
    }

    #[test]
    fn only_a_live_waiver_with_a_live_requirement_can_be_approved() {
        let (_workspace, _harness, ctx, _goal_id, plan_id) = review_fixture();
        let caller = grant_caller("grant-1");
        let declare = |args: Value| link_id(declare_requirement(&ctx, &caller, &args));
        let check = declare(
            json!({"kind":"check","plan_id": plan_id,"title":"Tests","command":"cargo test"}),
        );
        let other = declare(
            json!({"kind":"check","plan_id": plan_id,"title":"Lint","command":"cargo clippy"}),
        );
        let revoked = declare(
            json!({"kind":"waiver","plan_id": plan_id,"title":"A","reason":"later","requirement_id": check}),
        );
        let orphan = declare(
            json!({"kind":"waiver","plan_id": plan_id,"title":"B","reason":"later","requirement_id": other}),
        );
        revoke_requirement(&ctx, &caller, &json!({"link_id": revoked})).expect("revoke waiver");
        revoke_requirement(&ctx, &caller, &json!({"link_id": other})).expect("revoke check");
        let code = |id: &str| {
            storage_error(service(&ctx).approve_waiver(id, operator()).unwrap_err()).code()
        };
        assert_eq!(code("missing"), "PLANNING_LINK_NOT_FOUND");
        assert_eq!(code(&check), "PLANNING_LINK_KIND_MISMATCH");
        assert_eq!(code(&revoked), "PLANNING_LINK_REVOKED");
        assert_eq!(code(&orphan), "LINK_REQUIREMENT_NOT_FOUND");
    }

    #[test]
    fn mcp_cannot_approve_or_accept_its_own_work() {
        let (workspace, _harness, ctx, goal_id, plan_id) = review_fixture();
        let check = link_id(declare_requirement(
            &ctx,
            &AuthContext::local_operator(),
            &json!({"kind":"check","plan_id": plan_id,"title":"Tests","command":"cargo test"}),
        ));
        let path = workspace.path().join(PLANNING_RELATIVE_PATH);
        let before = std::fs::read(&path).unwrap();
        for args in [
            json!({"action": "approve_waiver", "link_id": "waiver-1"}),
            json!({"action": "reject_waiver", "link_id": "waiver-1"}),
            json!({"action": "accept_goal_review", "goal_id": goal_id}),
            json!({"action": "accept_plan_review", "plan_id": plan_id}),
        ] {
            let output = crate::tools::call_tool(&ctx, "planning_manage", &args);
            assert_eq!(output["ok"], false, "{output}");
            let message = output["error"]["message"].as_str().unwrap();
            assert!(message.starts_with("Unknown planning action"), "{output}");
        }
        for field in [
            json!({"approval": {"authority": "operator"}}),
            json!({"approved": true}),
        ] {
            let mut args = json!({"action": "declare_requirement", "kind": "waiver",
                "plan_id": plan_id, "title": "Skip", "reason": "later", "requirement_id": check});
            args.as_object_mut()
                .unwrap()
                .extend(field.as_object().unwrap().clone());
            let output = crate::tools::call_tool(&ctx, "planning_manage", &args);
            assert_eq!(output["ok"], false, "{output}");
            let field = field.as_object().unwrap().keys().next().unwrap().clone();
            assert_eq!(
                output["error"]["details"]["unknown_arguments"],
                json!([field]),
                "{output}"
            );
        }
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn an_agent_task_awaiting_review_is_not_harness_evidence() {
        let (workspace, _harness, ctx, _goal_id, plan_id) = review_fixture();
        let home = tempdir().expect("home");
        let task_id = uuid::Uuid::new_v4().to_string();
        let task: crate::agents::store::AgentTask = serde_json::from_value(json!({
            "task_id": task_id,
            "project_id": "project",
            "workspace_root": workspace.path(),
            "workspace_name": "test",
            "agent": "codex",
            "caller": "local",
            "prompt_preview": "test",
            "state": "awaiting_review",
            "created_at_ms": 100
        }))
        .expect("agent task");
        let root = crate::agents::store::root(home.path());
        crate::agents::store::write(
            &crate::agents::store::task_dir(&root, "project", &task_id),
            &task,
        )
        .expect("persist agent task");

        let path = workspace.path().join(PLANNING_RELATIVE_PATH);
        let before = std::fs::read(&path).unwrap();
        let error = link_task(
            &ctx,
            &AuthContext::local_operator(),
            &json!({"plan_id": plan_id, "task_id": task_id}),
        )
        .unwrap_err();
        assert_eq!(error.code(), "TASK_RECORD_MISMATCH", "{error:?}");
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }
}
