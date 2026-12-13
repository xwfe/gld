//! 提请验收和人工验收共用的要求摘要（RFC-0017 D20-A1.4）。
//!
//! 摘要只覆盖“要做成什么”：Goal 的目标与验收条目、所含 Plan 的目标与步骤、目标图里未撤销的
//! 关联。时间戳、Goal/Plan 状态、审查字段、执行账本、`revision` 和 waiver 批准都不算在内，
//! 这些变了不代表要求变了。

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::completion::CompletionTarget;
use super::{Plan, PlanningLink, PlanningLinkStatus, PlanningLinkTarget, PlanningState};

/// 目标图里的 Plan：Plan 目标是它自己，Goal 目标按 `plan_ids` 的顺序取仍存在的 Plan。
pub(crate) fn target_plans<'a>(
    state: &'a PlanningState,
    target: &CompletionTarget<'a>,
) -> Vec<&'a Plan> {
    match target {
        CompletionTarget::Plan(plan) => vec![*plan],
        CompletionTarget::Goal(goal) => goal
            .plan_ids
            .iter()
            .filter_map(|id| state.plans.iter().find(|plan| &plan.id == id))
            .collect(),
    }
}

/// 目标图里未撤销的关联：指向 Goal 本身（含 criterion）或图里任一 Plan。
pub(crate) fn graph_links<'a>(
    state: &'a PlanningState,
    target: &CompletionTarget<'a>,
) -> Vec<&'a PlanningLink> {
    let plans = target_plans(state, target);
    let goal_id = match target {
        CompletionTarget::Goal(goal) => Some(goal.id.as_str()),
        CompletionTarget::Plan(_) => None,
    };
    let mut links = state
        .links
        .iter()
        .filter(|link| link.status == PlanningLinkStatus::Declared)
        .filter(|link| {
            link.target
                .goal_id
                .as_deref()
                .is_some_and(|id| Some(id) == goal_id)
                || link
                    .target
                    .plan_id
                    .as_deref()
                    .is_some_and(|id| plans.iter().any(|plan| plan.id == id))
        })
        .collect::<Vec<_>>();
    links.sort_by(|a, b| a.id.cmp(&b.id));
    links
}

pub fn requirements_digest(state: &PlanningState, target: CompletionTarget<'_>) -> String {
    let plans = target_plans(state, &target)
        .into_iter()
        .map(|plan| {
            json!({
                "id": plan.id,
                "objective": plan.objective,
                "steps": plan.steps.iter().map(|step| json!({
                    "id": step.id,
                    "title": step.title,
                    "status": step.status,
                })).collect::<Vec<_>>(),
            })
        })
        .collect::<Vec<_>>();
    let links = graph_links(state, &target)
        .into_iter()
        .map(|link| {
            json!({
                "id": link.id,
                "kind": link.kind,
                "target": link.target,
                "required": link.required,
                "task_id": link.task_id,
                "command": link.redacted_command(),
                "path": link.path,
                "requirement_id": link.requirement_id,
                "reason": link.reason,
            })
        })
        .collect::<Vec<_>>();
    let subject = match target {
        CompletionTarget::Goal(goal) => json!({
            "type": "goal",
            "id": goal.id,
            "objective": goal.objective,
            "constraints": goal.constraints,
            "success_criteria": goal.success_criteria.iter().map(|criterion| json!({
                "id": criterion.id,
                "text": criterion.text,
                "completed": criterion.completed,
            })).collect::<Vec<_>>(),
            "plan_ids": goal.plan_ids,
        }),
        CompletionTarget::Plan(plan) => json!({"type": "plan", "id": plan.id}),
    };
    // serde_json 的对象按键排序输出，同一份内容总得到同一串字节。
    let canonical: Value = json!({"target": subject, "plans": plans, "links": links});
    let bytes = serde_json::to_vec(&canonical).unwrap_or_default();
    format!("{:x}", Sha256::digest(bytes))
}

/// waiver 批准绑定的摘要取它所在目标（Plan 或 Goal）当前的要求摘要；目标没了返回 `None`。
pub(crate) fn link_target_digest(
    state: &PlanningState,
    target: &PlanningLinkTarget,
) -> Option<String> {
    let target = match (&target.plan_id, &target.goal_id) {
        (Some(plan_id), None) => {
            CompletionTarget::Plan(state.plans.iter().find(|plan| &plan.id == plan_id)?)
        }
        (None, Some(goal_id)) => {
            CompletionTarget::Goal(state.goals.iter().find(|goal| &goal.id == goal_id)?)
        }
        _ => return None,
    };
    Some(requirements_digest(state, target))
}

#[cfg(test)]
mod tests;
