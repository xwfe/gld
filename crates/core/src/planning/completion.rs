//! 只读查看规划结构与已有记录引用，不把旧任务终态或验收指针当成当前 Goal 的完成证据。

use std::collections::HashSet;

use serde_json::{json, Value};

use crate::harness::{model::TaskStatus, Harness};

use super::{Goal, Plan, PlanStepStatus, PlanningState};

pub(crate) enum CompletionTarget<'a> {
    Goal(&'a Goal),
    Plan(&'a Plan),
}

pub(crate) fn completion_report(
    state: &PlanningState,
    target: CompletionTarget<'_>,
    harness: &Harness,
) -> Value {
    let mut assessment = Assessment {
        harness,
        blockers: Vec::new(),
        plans: Vec::new(),
        tasks: Vec::new(),
        verification_refs: Vec::new(),
    };
    let target = match target {
        CompletionTarget::Goal(goal) => {
            if goal.success_criteria.is_empty() {
                assessment.blockers.push(json!({
                    "code": "GOAL_CRITERIA_MISSING", "kind": "goal", "id": goal.id
                }));
            }
            for criterion in &goal.success_criteria {
                if !criterion.completed || criterion.text.trim().is_empty() {
                    assessment.blockers.push(json!({
                        "code": "GOAL_CRITERION_UNMET", "kind": "goal", "id": goal.id,
                        "criterion_id": criterion.id
                    }));
                }
            }
            if goal.plan_ids.is_empty() {
                assessment.blockers.push(json!({
                    "code": "GOAL_PLAN_LINKS_MISSING", "kind": "goal", "id": goal.id
                }));
            }
            let mut seen = HashSet::new();
            for plan_id in &goal.plan_ids {
                if !seen.insert(plan_id) {
                    assessment.blockers.push(json!({
                        "code": "DUPLICATE_PLAN_REFERENCE", "kind": "goal", "id": goal.id,
                        "plan_id": plan_id
                    }));
                    continue;
                }
                match state.plans.iter().find(|plan| &plan.id == plan_id) {
                    Some(plan) if plan.goal_id.as_deref() == Some(goal.id.as_str()) => {
                        assessment.plan(plan);
                    }
                    Some(_) => assessment.blockers.push(json!({
                        "code": "PLAN_GOAL_MISMATCH", "kind": "goal", "id": goal.id,
                        "plan_id": plan_id
                    })),
                    None => assessment.blockers.push(json!({
                        "code": "LINKED_PLAN_NOT_FOUND", "kind": "goal", "id": goal.id,
                        "plan_id": plan_id
                    })),
                }
            }
            json!({"kind": "goal", "id": goal.id, "status": goal.status})
        }
        CompletionTarget::Plan(plan) => {
            assessment.plan(plan);
            json!({"kind": "plan", "id": plan.id, "status": plan.status})
        }
    };
    json!({
        "evaluation_only": true,
        "state_changed": false,
        "evaluation_scope": "planning_structure_and_record_references",
        "planning_revision": state.revision,
        "target": target,
        "assessment": if assessment.blockers.is_empty() {
            "evidence_not_assessed"
        } else {
            "structure_blocked"
        },
        "blockers": assessment.blockers,
        "plans": assessment.plans,
        "tasks": assessment.tasks,
        "evidence_assessment": {
            "status": "not_assessed",
            "gaps": [
                "required_checks_not_declared",
                "waivers_not_declared",
                "current_snapshot_not_checked",
                "review_not_assessed",
                "artifacts_not_assessed"
            ],
            "verification_refs": assessment.verification_refs
        }
    })
}

struct Assessment<'a> {
    harness: &'a Harness,
    blockers: Vec<Value>,
    plans: Vec<Value>,
    tasks: Vec<Value>,
    verification_refs: Vec<Value>,
}

impl Assessment<'_> {
    fn plan(&mut self, plan: &Plan) {
        self.plans.push(json!({
            "plan_id": plan.id, "status": plan.status, "task_ids": plan.task_ids
        }));
        if plan.steps.is_empty() {
            self.blockers.push(json!({
                "code": "PLAN_STEPS_MISSING", "kind": "plan", "id": plan.id
            }));
        }
        for step in &plan.steps {
            if step.status != PlanStepStatus::Completed || step.title.trim().is_empty() {
                self.blockers.push(json!({
                    "code": if step.status == PlanStepStatus::Skipped {
                        "PLAN_STEP_SKIPPED_WITHOUT_WAIVER"
                    } else {
                        "PLAN_STEP_UNFINISHED"
                    },
                    "kind": "plan", "id": plan.id, "step_id": step.id,
                    "status": step.status
                }));
            }
        }
        if plan.task_ids.is_empty() {
            self.blockers.push(json!({
                "code": "PLAN_TASK_LINKS_MISSING", "kind": "plan", "id": plan.id
            }));
        }
        let mut seen = HashSet::new();
        for task_id in &plan.task_ids {
            if !seen.insert(task_id) {
                self.task_blocker("DUPLICATE_TASK_REFERENCE", &plan.id, task_id);
                continue;
            }
            // 规划文件由项目持有；一个查询不能按其中任意多的引用无界读取任务基线。
            if self.tasks.len() >= 100 {
                self.blockers.push(json!({
                    "code": "TASK_REFERENCE_LIMIT_REACHED", "kind": "plan", "id": plan.id,
                    "limit": 100
                }));
                break;
            }
            self.task(&plan.id, task_id);
        }
    }

    fn task_blocker(&mut self, code: &str, plan_id: &str, task_id: &str) {
        self.blockers.push(json!({
            "code": code, "kind": "task", "id": task_id, "plan_id": plan_id
        }));
    }

    fn task(&mut self, plan_id: &str, task_id: &str) {
        let mut reference = json!({"plan_id": plan_id, "task_id": task_id});
        // Harness 任务由 simple UUID 标识。不能把项目内 JSON 的路径片段交给 load_task。
        if !valid_record_id(task_id) {
            reference["record_status"] = json!("invalid_reference");
            self.task_blocker("TASK_REFERENCE_INVALID", plan_id, task_id);
            self.tasks.push(reference);
            return;
        }
        let task = match self.harness.task(task_id) {
            Ok(task) if task.id == task_id && task.workspace_id == self.harness.workspace_id() => {
                task
            }
            Ok(_) => {
                reference["record_status"] = json!("identity_mismatch");
                self.task_blocker("TASK_RECORD_MISMATCH", plan_id, task_id);
                self.tasks.push(reference);
                return;
            }
            Err(error) => {
                reference["record_status"] = json!("unavailable");
                reference["error_code"] = json!(error.code());
                self.task_blocker("TASK_RECORD_UNAVAILABLE", plan_id, task_id);
                self.tasks.push(reference);
                return;
            }
        };
        reference["record_status"] = json!("available");
        reference["task_status"] = json!(task.status);
        reference["pending_steps_count"] = json!(task.pending_steps.len());
        if task.status != TaskStatus::Completed {
            self.task_blocker(
                if task.status == TaskStatus::CompletedUnverified {
                    "TASK_COMPLETED_UNVERIFIED"
                } else {
                    "TASK_NOT_COMPLETED"
                },
                plan_id,
                task_id,
            );
        }
        if !task.pending_steps.is_empty() {
            self.task_blocker("TASK_PENDING_STEPS", plan_id, task_id);
        }
        match task.latest_verification_id.as_deref() {
            Some(id) if valid_record_id(id) => {
                reference["latest_verification_id"] = json!(id);
                self.verification_refs.push(json!({
                    "plan_id": plan_id, "task_id": task_id, "verification_id": id,
                    "source": "task.latest_verification_id"
                }));
            }
            Some(_) => self.task_blocker("VERIFICATION_REFERENCE_INVALID", plan_id, task_id),
            None => self.task_blocker("VERIFICATION_REFERENCE_MISSING", plan_id, task_id),
        }
        self.tasks.push(reference);
    }
}

fn valid_record_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

#[cfg(test)]
mod tests;
