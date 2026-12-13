use std::path::Path;

use serde_json::Value;

use crate::error::{AppError, AppResult};
use crate::harness::model::TaskSession;
use crate::harness::Harness;

use super::completion::{completion_report, valid_record_id, CompletionTarget};
use super::model::{
    new_id, timestamp, Acceptance, CommandLedger, ExecutionCheckpoint, Goal, GoalStatus, Plan,
    PlanStatus, PlanStep, PlanStepStatus, PlanningLink, PlanningLinkKind, PlanningLinkStatus,
    PlanningLinkTarget, PlanningMode, PlanningProposal, PlanningState, ProposalStatus, Rejection,
    ReviewGate, ReviewRequest, ReviewSnapshot, SuccessCriterion, WaiverApproval,
};
use super::review::{graph_links, link_target_digest, requirements_digest};
use super::store::PlanningStore;

#[derive(Debug, Clone)]
pub struct PlanningService {
    store: PlanningStore,
}

#[derive(Debug, Clone, Default)]
pub struct ExecutionLedgerUpdate {
    pub task_id: Option<String>,
    pub last_tool: Option<String>,
    pub state: Option<String>,
    pub call_ok: Option<bool>,
    /// 这次调用碰到的命令会话；`None` 表示这次不是命令类调用，原来记的那条保持不动。
    pub command: Option<CommandLedger>,
    pub last_error: Option<String>,
    pub changed_files: Vec<String>,
    pub history_checkpoint_ref: Option<String>,
    pub verification: Vec<String>,
}

impl PlanningService {
    pub fn new(workspace_root: &Path) -> Self {
        Self {
            store: PlanningStore::new(workspace_root),
        }
    }

    /// 目标图里有声明时，只有当前快照上 completion 为 `evidence_satisfied` 才提请；否则不写
    /// 状态，回 `EvidenceNotSatisfied`。没有任何声明的旧目标照旧直接提请。
    pub fn request_goal_review(
        &self,
        goal_id: &str,
        summary: &str,
        source: Value,
        harness: &Harness,
    ) -> AppResult<ReviewOutcome<Goal>> {
        let summary = required_text(summary, "Review summary")?;
        self.store.update_if_changed(|state| {
            let index = state
                .goals
                .iter()
                .position(|goal| goal.id == goal_id)
                .ok_or_else(|| AppError::Message(format!("goal not found: {goal_id}")))?;
            if matches!(
                state.goals[index].status,
                GoalStatus::Archived | GoalStatus::Cancelled
            ) {
                return Err(AppError::Message(
                    "Archived or cancelled goals cannot be submitted for review".into(),
                ));
            }
            let request = match review_gate(
                state,
                CompletionTarget::Goal(&state.goals[index]),
                source,
                harness,
            ) {
                Ok(request) => request,
                Err(blocked) => return Ok((blocked, false)),
            };
            let goal = &mut state.goals[index];
            goal.status = GoalStatus::AwaitingAcceptance;
            goal.acceptance = None;
            goal.review_requested_at = Some(request.requested_at.clone());
            goal.review_summary = Some(summary);
            goal.review_feedback = None;
            goal.updated_at = request.requested_at.clone();
            goal.review_request = Some(request);
            Ok((ReviewOutcome::Requested(goal.clone()), true))
        })
    }

    pub fn request_plan_review(
        &self,
        plan_id: &str,
        summary: &str,
        source: Value,
        harness: &Harness,
    ) -> AppResult<ReviewOutcome<Plan>> {
        let summary = required_text(summary, "Review summary")?;
        self.store.update_if_changed(|state| {
            let index = state
                .plans
                .iter()
                .position(|plan| plan.id == plan_id)
                .ok_or_else(|| AppError::Message(format!("plan not found: {plan_id}")))?;
            if matches!(
                state.plans[index].status,
                PlanStatus::Archived | PlanStatus::Cancelled
            ) {
                return Err(AppError::Message(
                    "Archived or cancelled plans cannot be submitted for review".into(),
                ));
            }
            let request = match review_gate(
                state,
                CompletionTarget::Plan(&state.plans[index]),
                source,
                harness,
            ) {
                Ok(request) => request,
                Err(blocked) => return Ok((blocked, false)),
            };
            let plan = &mut state.plans[index];
            plan.status = PlanStatus::AwaitingAcceptance;
            plan.acceptance = None;
            plan.review_requested_at = Some(request.requested_at.clone());
            plan.review_summary = Some(summary);
            plan.review_feedback = None;
            plan.updated_at = request.requested_at.clone();
            plan.revision = plan.revision.saturating_add(1);
            plan.review_request = Some(request);
            Ok((ReviewOutcome::Requested(plan.clone()), true))
        })
    }

    /// 人工验收：先在当前快照上复核提请时的要求摘要、授权和证据，任何一项不再成立就拒绝，
    /// 目标保持待验收，`state.json` 不改。
    pub fn accept_goal_review(
        &self,
        goal_id: &str,
        source: Value,
        harness: &Harness,
        grant_active: &dyn Fn(&str) -> bool,
    ) -> AppResult<Goal> {
        self.store.update(|state| {
            let goal_index = state
                .goals
                .iter()
                .position(|goal| goal.id == goal_id)
                .ok_or_else(|| AppError::Message(format!("goal not found: {goal_id}")))?;
            let goal = &state.goals[goal_index];
            if goal.status != GoalStatus::AwaitingAcceptance {
                return Err(AppError::Message(
                    "Goal is not waiting for human acceptance".into(),
                ));
            }
            let checked = acceptance_check(
                state,
                CompletionTarget::Goal(goal),
                goal.review_request.as_ref(),
                harness,
                grant_active,
            )?;
            let plan_digests: Vec<(String, String)> = goal
                .plan_ids
                .iter()
                .filter_map(|id| state.plans.iter().find(|plan| &plan.id == id))
                .map(|plan| {
                    (
                        plan.id.clone(),
                        requirements_digest(state, CompletionTarget::Plan(plan)),
                    )
                })
                .collect();

            let now = timestamp();
            let linked_plan_ids = state.goals[goal_index].plan_ids.clone();
            {
                let goal = &mut state.goals[goal_index];
                goal.status = GoalStatus::Archived;
                goal.archived_at = Some(now.clone());
                goal.review_feedback = None;
                goal.updated_at = now.clone();
                goal.acceptance = Some(checked.acceptance(
                    &now,
                    source.clone(),
                    goal.review_request.take(),
                    None,
                ));
            }

            for plan in &mut state.plans {
                if linked_plan_ids.iter().any(|id| id == &plan.id)
                    && !matches!(plan.status, PlanStatus::Archived | PlanStatus::Cancelled)
                {
                    plan.status = PlanStatus::Archived;
                    plan.archived_at = Some(now.clone());
                    plan.review_feedback = None;
                    plan.updated_at = now.clone();
                    plan.revision = plan.revision.saturating_add(1);
                    let mut acceptance = checked.acceptance(
                        &now,
                        source.clone(),
                        plan.review_request.take(),
                        Some(goal_id.to_string()),
                    );
                    if let Some((_, digest)) = plan_digests.iter().find(|(id, _)| id == &plan.id) {
                        acceptance.requirements_digest = digest.clone();
                    }
                    plan.acceptance = Some(acceptance);
                }
            }

            if state.focus_goal_id.as_deref() == Some(goal_id) {
                state.focus_goal_id = None;
                if state
                    .focus_plan_id
                    .as_ref()
                    .is_some_and(|id| linked_plan_ids.iter().any(|plan_id| plan_id == id))
                {
                    state.focus_plan_id = None;
                }
            }
            Ok(state.goals[goal_index].clone())
        })
    }

    pub fn reject_goal_review(&self, goal_id: &str, feedback: Option<String>) -> AppResult<Goal> {
        self.store.update(|state| {
            let goal_index = state
                .goals
                .iter()
                .position(|goal| goal.id == goal_id)
                .ok_or_else(|| AppError::Message(format!("goal not found: {goal_id}")))?;
            if state.goals[goal_index].status != GoalStatus::AwaitingAcceptance {
                return Err(AppError::Message(
                    "Goal is not waiting for human acceptance".into(),
                ));
            }
            let digest =
                requirements_digest(state, CompletionTarget::Goal(&state.goals[goal_index]));
            let linked_plan_ids = state.goals[goal_index].plan_ids.clone();
            let now = timestamp();
            let feedback = feedback.and_then(non_empty);
            {
                let goal = &mut state.goals[goal_index];
                goal.status = GoalStatus::Active;
                goal.acceptance = None;
                goal.review_requested_at = None;
                goal.review_request = None;
                goal.review_feedback = feedback.clone();
                goal.last_rejection = Some(Rejection {
                    rejected_at: now.clone(),
                    feedback,
                    requirements_digest: digest,
                });
                goal.updated_at = now.clone();
            }
            for plan in &mut state.plans {
                if linked_plan_ids.iter().any(|id| id == &plan.id)
                    && plan.status == PlanStatus::AwaitingAcceptance
                {
                    plan.status = PlanStatus::Active;
                    plan.acceptance = None;
                    plan.review_requested_at = None;
                    plan.review_request = None;
                    plan.updated_at = now.clone();
                    plan.revision = plan.revision.saturating_add(1);
                }
            }
            state.focus_goal_id = Some(goal_id.to_string());
            Ok(state.goals[goal_index].clone())
        })
    }

    /// 同 [`Self::accept_goal_review`]，只验收一个 Plan。
    pub fn accept_plan_review(
        &self,
        plan_id: &str,
        source: Value,
        harness: &Harness,
        grant_active: &dyn Fn(&str) -> bool,
    ) -> AppResult<Plan> {
        self.store.update(|state| {
            let index = state
                .plans
                .iter()
                .position(|plan| plan.id == plan_id)
                .ok_or_else(|| AppError::Message(format!("plan not found: {plan_id}")))?;
            let plan = &state.plans[index];
            if plan.status != PlanStatus::AwaitingAcceptance {
                return Err(AppError::Message(
                    "Plan is not waiting for human acceptance".into(),
                ));
            }
            let checked = acceptance_check(
                state,
                CompletionTarget::Plan(plan),
                plan.review_request.as_ref(),
                harness,
                grant_active,
            )?;
            let now = timestamp();
            let plan = &mut state.plans[index];
            plan.status = PlanStatus::Archived;
            plan.archived_at = Some(now.clone());
            plan.review_feedback = None;
            plan.updated_at = now.clone();
            plan.revision = plan.revision.saturating_add(1);
            plan.acceptance =
                Some(checked.acceptance(&now, source, plan.review_request.take(), None));
            let output = plan.clone();
            if state.focus_plan_id.as_deref() == Some(plan_id) {
                state.focus_plan_id = None;
            }
            Ok(output)
        })
    }

    pub fn reject_plan_review(&self, plan_id: &str, feedback: Option<String>) -> AppResult<Plan> {
        self.store.update(|state| {
            let index = state
                .plans
                .iter()
                .position(|plan| plan.id == plan_id)
                .ok_or_else(|| AppError::Message(format!("plan not found: {plan_id}")))?;
            if state.plans[index].status != PlanStatus::AwaitingAcceptance {
                return Err(AppError::Message(
                    "Plan is not waiting for human acceptance".into(),
                ));
            }
            let digest = requirements_digest(state, CompletionTarget::Plan(&state.plans[index]));
            let now = timestamp();
            let feedback = feedback.and_then(non_empty);
            let plan = &mut state.plans[index];
            plan.status = PlanStatus::Active;
            plan.acceptance = None;
            plan.review_requested_at = None;
            plan.review_request = None;
            plan.review_feedback = feedback.clone();
            plan.last_rejection = Some(Rejection {
                rejected_at: now.clone(),
                feedback,
                requirements_digest: digest,
            });
            plan.updated_at = now;
            plan.revision = plan.revision.saturating_add(1);
            let output = plan.clone();
            state.focus_plan_id = Some(plan_id.to_string());
            if let Some(goal_id) = output.goal_id.as_ref() {
                state.focus_goal_id = Some(goal_id.clone());
            }
            Ok(output)
        })
    }

    pub fn reject_proposal(&self, proposal_id: &str) -> AppResult<PlanningProposal> {
        self.store.update(|state| {
            let proposal = state
                .proposals
                .iter_mut()
                .find(|proposal| proposal.id == proposal_id)
                .ok_or_else(|| AppError::Message(format!("proposal not found: {proposal_id}")))?;
            proposal.approval_status = ProposalStatus::Rejected;
            Ok(proposal.clone())
        })
    }

    pub fn pending_proposals(&self) -> AppResult<Vec<PlanningProposal>> {
        let state = self.store.load()?;
        Ok(state
            .proposals
            .into_iter()
            .filter(|proposal| proposal.approval_status == ProposalStatus::PendingApproval)
            .collect())
    }

    pub fn state(&self) -> AppResult<PlanningState> {
        self.store.load()
    }

    pub fn record_execution(&self, update: ExecutionLedgerUpdate) -> AppResult<PlanningState> {
        self.store.update(|state| {
            let focused_plan = state
                .focus_plan_id
                .as_deref()
                .and_then(|id| state.plans.iter().find(|plan| plan.id == id));
            let current_step_id = focused_plan.and_then(|plan| {
                plan.steps
                    .iter()
                    .find(|step| step.status == PlanStepStatus::InProgress)
                    .or_else(|| {
                        plan.steps
                            .iter()
                            .find(|step| step.status == PlanStepStatus::Pending)
                    })
                    .map(|step| step.id.clone())
            });
            let completed_step_ids = focused_plan
                .map(|plan| {
                    plan.steps
                        .iter()
                        .filter(|step| step.status == PlanStepStatus::Completed)
                        .map(|step| step.id.clone())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();

            state.execution.goal_id = state.focus_goal_id.clone();
            state.execution.plan_id = state.focus_plan_id.clone();
            state.execution.step_id = current_step_id.clone();
            if update.task_id.is_some() {
                state.execution.task_id = update.task_id;
            }
            if update.last_tool.is_some() {
                state.execution.last_tool = update.last_tool;
            }
            if let Some(value) = update.state {
                state.execution.state = value;
            }
            if update.call_ok.is_some() {
                state.execution.call_ok = update.call_ok;
            }
            if update.command.is_some() {
                state.execution.command = update.command;
            }
            state.execution.last_error = update.last_error.clone();
            if !update.changed_files.is_empty() {
                state.execution.changed_files = update.changed_files;
            }
            if update.history_checkpoint_ref.is_some() {
                state.execution.history_checkpoint_ref = update.history_checkpoint_ref;
            }
            if !update.verification.is_empty() {
                state.execution.verification = update.verification;
            }
            state.execution.updated_at = timestamp();

            if let Some(goal_id) = state.focus_goal_id.as_deref() {
                if let Some(goal) = state.goals.iter_mut().find(|goal| goal.id == goal_id) {
                    goal.execution_checkpoint = Some(ExecutionCheckpoint {
                        current_step_id,
                        completed_step_ids,
                        last_error: update.last_error,
                        updated_at: state.execution.updated_at.clone(),
                    });
                    goal.updated_at = state.execution.updated_at.clone();
                }
            }
            Ok(state.clone())
        })
    }

    /// 后来读到的命令终态补回台账。只认台账里记着的那一条会话。
    ///
    /// read_output 不是写操作，不走 `record_execution`；可"exec_command 返回 running、
    /// 之后读到退出 7"时台账得跟着变，否则它永远停在 running（审查 D03）。
    /// `state` 只在它说的正是这条命令（还停在 running）时才改——之后又有别的调用被
    /// 记了账，`state` 说的就是那一次，不能被这条旧命令覆盖。
    ///
    /// 返回有没有改。没改就不写盘：每次写都会递增 revision。
    pub fn record_command_observation(
        &self,
        command: CommandLedger,
        state: &str,
        error: Option<String>,
    ) -> AppResult<bool> {
        let tracks = |planning: &PlanningState| {
            planning.execution.command.as_ref().is_some_and(|current| {
                current.session_id.is_some()
                    && current.session_id == command.session_id
                    && *current != command
            })
        };
        if !tracks(&self.store.load()?) {
            return Ok(false);
        }
        self.store.update(|planning| {
            if !tracks(planning) {
                return Ok(false);
            }
            if planning.execution.state == "running" {
                planning.execution.state = state.to_string();
                planning.execution.last_error = error;
            }
            planning.execution.command = Some(command.clone());
            planning.execution.updated_at = timestamp();
            Ok(true)
        })
    }

    pub fn create_proposal(
        &self,
        source_request: &str,
        title: &str,
        objective: &str,
        success_criteria: Vec<String>,
        constraints: Vec<String>,
        plan_steps: Vec<String>,
    ) -> AppResult<PlanningProposal> {
        let source_request = required_text(source_request, "Proposal request")?;
        let title = required_text(title, "Proposal title")?;
        let objective = required_text(objective, "Proposal objective")?;
        self.store.update(|state| {
            let proposal = PlanningProposal {
                id: new_id(),
                source_request,
                title,
                objective,
                success_criteria,
                constraints,
                plan_steps,
                approval_status: ProposalStatus::PendingApproval,
                created_at: timestamp(),
            };
            state.proposals.push(proposal.clone());
            Ok(proposal)
        })
    }

    pub fn approve_proposal(&self, proposal_id: &str) -> AppResult<(Goal, Plan)> {
        self.store.update(|state| {
            let proposal = state
                .proposals
                .iter_mut()
                .find(|proposal| proposal.id == proposal_id)
                .ok_or_else(|| AppError::Message(format!("proposal not found: {proposal_id}")))?;
            proposal.approval_status = ProposalStatus::Approved;

            let now = timestamp();
            let goal = Goal {
                id: new_id(),
                title: proposal.title.clone(),
                objective: proposal.objective.clone(),
                status: GoalStatus::Active,
                success_criteria: proposal
                    .success_criteria
                    .iter()
                    .cloned()
                    .map(|text| SuccessCriterion {
                        id: new_id(),
                        text,
                        completed: false,
                    })
                    .collect(),
                constraints: proposal.constraints.clone(),
                plan_ids: Vec::new(),
                created_at: now.clone(),
                updated_at: now.clone(),
                archived_at: None,
                review_requested_at: None,
                review_summary: None,
                review_feedback: None,
                execution_checkpoint: None,
                review_request: None,
                acceptance: None,
                last_rejection: None,
            };
            let plan = Plan {
                id: new_id(),
                goal_id: Some(goal.id.clone()),
                title: proposal.title.clone(),
                objective: proposal.objective.clone(),
                status: PlanStatus::Active,
                steps: proposal
                    .plan_steps
                    .iter()
                    .cloned()
                    .map(|title| PlanStep {
                        id: new_id(),
                        title,
                        status: PlanStepStatus::Pending,
                        notes: None,
                    })
                    .collect(),
                task_ids: Vec::new(),
                revision: 1,
                created_at: now.clone(),
                updated_at: now,
                archived_at: None,
                review_requested_at: None,
                review_summary: None,
                review_feedback: None,
                review_request: None,
                acceptance: None,
                last_rejection: None,
            };
            state.focus_goal_id = Some(goal.id.clone());
            state.focus_plan_id = Some(plan.id.clone());
            state.goals.push(goal.clone());
            state.plans.push(plan.clone());
            Ok((goal, plan))
        })
    }

    pub fn set_mode(&self, mode: PlanningMode) -> AppResult<PlanningState> {
        self.store.update(|state| {
            state.mode = mode;
            Ok(state.clone())
        })
    }

    pub fn create_goal(
        &self,
        title: &str,
        objective: &str,
        success_criteria: Vec<String>,
        constraints: Vec<String>,
    ) -> AppResult<Goal> {
        let title = required_text(title, "Goal title")?;
        let objective = required_text(objective, "Goal objective")?;
        self.store.update(|state| {
            let now = timestamp();
            let goal = Goal {
                id: new_id(),
                title,
                objective,
                status: GoalStatus::Active,
                success_criteria: success_criteria
                    .into_iter()
                    .filter_map(non_empty)
                    .map(|text| SuccessCriterion {
                        id: new_id(),
                        text,
                        completed: false,
                    })
                    .collect(),
                constraints: constraints.into_iter().filter_map(non_empty).collect(),
                plan_ids: Vec::new(),
                created_at: now.clone(),
                updated_at: now,
                archived_at: None,
                review_requested_at: None,
                review_summary: None,
                review_feedback: None,
                execution_checkpoint: None,
                review_request: None,
                acceptance: None,
                last_rejection: None,
            };
            if state.focus_goal_id.is_none() {
                state.focus_goal_id = Some(goal.id.clone());
            }
            state.goals.push(goal.clone());
            Ok(goal)
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_goal(
        &self,
        goal_id: &str,
        title: Option<String>,
        objective: Option<String>,
        status: Option<GoalStatus>,
        constraints: Option<Vec<String>>,
        completed_criteria_ids: Option<Vec<String>>,
        focus: Option<bool>,
    ) -> AppResult<Goal> {
        self.store.update(|state| {
            let goal = state
                .goals
                .iter_mut()
                .find(|goal| goal.id == goal_id)
                .ok_or_else(|| AppError::Message(format!("goal not found: {goal_id}")))?;
            if let Some(value) = title {
                goal.title = required_text(&value, "Goal title")?;
            }
            if let Some(value) = objective {
                goal.objective = required_text(&value, "Goal objective")?;
            }
            if let Some(value) = status {
                goal.status = value;
                if value != GoalStatus::Archived {
                    goal.acceptance = None;
                }
            }
            if let Some(values) = constraints {
                goal.constraints = values.into_iter().filter_map(non_empty).collect();
            }
            if let Some(ids) = completed_criteria_ids {
                for criterion in &mut goal.success_criteria {
                    criterion.completed = ids.iter().any(|id| id == &criterion.id);
                }
            }
            goal.updated_at = timestamp();
            let output = goal.clone();
            if focus == Some(true) {
                state.focus_goal_id = Some(goal_id.to_string());
            } else if focus == Some(false) && state.focus_goal_id.as_deref() == Some(goal_id) {
                state.focus_goal_id = None;
            }
            Ok(output)
        })
    }

    pub fn create_plan(
        &self,
        goal_id: Option<String>,
        title: &str,
        objective: &str,
        steps: Vec<String>,
    ) -> AppResult<Plan> {
        let title = required_text(title, "Plan title")?;
        let objective = required_text(objective, "Plan objective")?;
        self.store.update(|state| {
            if let Some(id) = goal_id.as_deref() {
                if !state.goals.iter().any(|goal| goal.id == id) {
                    return Err(AppError::Message(format!("goal not found: {id}")));
                }
            }
            let now = timestamp();
            let plan = Plan {
                id: new_id(),
                goal_id: goal_id.clone(),
                title,
                objective,
                status: PlanStatus::Draft,
                steps: steps
                    .into_iter()
                    .filter_map(non_empty)
                    .map(|title| PlanStep {
                        id: new_id(),
                        title,
                        status: PlanStepStatus::Pending,
                        notes: None,
                    })
                    .collect(),
                task_ids: Vec::new(),
                revision: 1,
                created_at: now.clone(),
                updated_at: now,
                archived_at: None,
                review_requested_at: None,
                review_summary: None,
                review_feedback: None,
                review_request: None,
                acceptance: None,
                last_rejection: None,
            };
            if let Some(id) = goal_id.as_deref() {
                if let Some(goal) = state.goals.iter_mut().find(|goal| goal.id == id) {
                    goal.plan_ids.push(plan.id.clone());
                    goal.updated_at = timestamp();
                }
            }
            state.plans.push(plan.clone());
            Ok(plan)
        })
    }

    pub fn update_plan(
        &self,
        plan_id: &str,
        status: Option<PlanStatus>,
        step_updates: Vec<(String, PlanStepStatus, Option<String>)>,
        focus: Option<bool>,
    ) -> AppResult<Plan> {
        self.store.update(|state| {
            let plan = state
                .plans
                .iter_mut()
                .find(|plan| plan.id == plan_id)
                .ok_or_else(|| AppError::Message(format!("plan not found: {plan_id}")))?;
            if let Some(value) = status {
                plan.status = value;
                if value != PlanStatus::Archived {
                    plan.acceptance = None;
                }
            }
            for (step_id, step_status, notes) in step_updates {
                let step = plan
                    .steps
                    .iter_mut()
                    .find(|step| step.id == step_id)
                    .ok_or_else(|| AppError::Message(format!("plan step not found: {step_id}")))?;
                step.status = step_status;
                if notes.is_some() {
                    step.notes = notes;
                }
            }
            plan.revision = plan.revision.saturating_add(1);
            plan.updated_at = timestamp();
            let output = plan.clone();
            if focus == Some(true) {
                state.focus_plan_id = Some(plan_id.to_string());
                if let Some(goal_id) = output.goal_id.as_ref() {
                    state.focus_goal_id = Some(goal_id.clone());
                }
            } else if focus == Some(false) && state.focus_plan_id.as_deref() == Some(plan_id) {
                state.focus_plan_id = None;
            }
            Ok(output)
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn declare_requirement(
        &self,
        kind: PlanningLinkKind,
        target: PlanningLinkTarget,
        required: Option<bool>,
        title: Option<String>,
        command: Option<String>,
        path: Option<String>,
        requirement_id: Option<String>,
        reason: Option<String>,
        source: Value,
    ) -> AppResult<PlanningLink> {
        if kind == PlanningLinkKind::Task {
            return Err(coded(
                "INVALID_ARGUMENT",
                "task links use link_task, not declare_requirement",
            ));
        }
        let title = match kind {
            PlanningLinkKind::Check | PlanningLinkKind::Review | PlanningLinkKind::Artifact => {
                Some(bounded_text(
                    title.as_deref().unwrap_or(""),
                    "Requirement title",
                    500,
                )?)
            }
            PlanningLinkKind::Waiver => None,
            PlanningLinkKind::Task => unreachable!(),
        };
        let command = command
            .map(|value| bounded_text(&value, "Check command", 500))
            .transpose()?
            .as_deref()
            .map(crate::harness::recorded_command_text);
        let path = path
            .map(|value| bounded_text(&value, "Artifact path", 1024))
            .transpose()?;
        let requirement_id = requirement_id
            .map(|value| bounded_text(&value, "Waiver requirement_id", 200))
            .transpose()?;
        let reason = reason
            .map(|value| bounded_text(&value, "Waiver reason", 500))
            .transpose()?;
        validate_requirement_shape(
            kind,
            title.is_some(),
            command.is_some(),
            path.is_some(),
            requirement_id.is_some(),
            reason.is_some(),
        )?;
        if kind == PlanningLinkKind::Waiver && required.is_some() {
            return Err(coded(
                "INVALID_ARGUMENT",
                "waiver links do not take required",
            ));
        }
        let required = if kind == PlanningLinkKind::Waiver {
            None
        } else {
            Some(required.unwrap_or(true))
        };
        self.store.update_if_changed(|state| {
            validate_link_target(state, &target)?;
            if kind == PlanningLinkKind::Waiver {
                let requirement_id = requirement_id
                    .as_deref()
                    .ok_or_else(|| coded("INVALID_ARGUMENT", "waiver requirement_id is required"))?;
                let waived = state.links.iter().any(|link| {
                    link.status == PlanningLinkStatus::Declared
                        && matches!(
                            link.kind,
                            PlanningLinkKind::Check
                                | PlanningLinkKind::Review
                                | PlanningLinkKind::Artifact
                        )
                        && link.id.as_str() == requirement_id
                        && link.target == target
                });
                if !waived {
                    return Err(coded(
                        "LINK_REQUIREMENT_NOT_FOUND",
                        "requirement_id must reference a declared check, review or artifact link with the same target",
                    ));
                }
            }
            if let Some(existing) = state.links.iter().find(|link| {
                link.status == PlanningLinkStatus::Declared
                    && same_requirement_key(
                        link,
                        kind,
                        &target,
                        title.as_deref(),
                        command.as_deref(),
                        path.as_deref(),
                        requirement_id.as_deref(),
                    )
            }) {
                if existing.required != required || existing.reason != reason {
                    return Err(already_declared(&existing.id, "revoke_requirement"));
                }
                return Ok((existing.clone(), false));
            }
            ensure_link_capacity(state, &target)?;
            let link = PlanningLink {
                id: new_id(),
                kind,
                target: target.clone(),
                required,
                task_id: None,
                title,
                command,
                path,
                requirement_id,
                reason,
                source,
                plan_revision: plan_revision_for(state, &target),
                status: PlanningLinkStatus::Declared,
                created_at: timestamp(),
                revoked_at: None,
                revoked_source: None,
                approval: None,
            };
            state.links.push(link.clone());
            Ok((link, true))
        })
    }

    pub fn link_task(
        &self,
        plan_id: &str,
        task_id: &str,
        required: bool,
        source: Value,
        task: &TaskSession,
        workspace_id: &str,
    ) -> AppResult<PlanningLink> {
        if !valid_record_id(task_id) || task.id != task_id || task.workspace_id != workspace_id {
            return Err(coded(
                "TASK_RECORD_MISMATCH",
                "task record does not match this workspace",
            ));
        }
        let target = PlanningLinkTarget {
            plan_id: Some(plan_id.to_string()),
            goal_id: None,
            criterion_id: None,
        };
        self.store.update_if_changed(|state| {
            validate_link_target(state, &target)?;
            if let Some(existing) = state.links.iter().find(|link| {
                link.status == PlanningLinkStatus::Declared
                    && link.kind == PlanningLinkKind::Task
                    && link.target == target
                    && link.task_id.as_deref() == Some(task_id)
            }) {
                if existing.required != Some(required) {
                    return Err(already_declared(&existing.id, "unlink_task"));
                }
                return Ok((existing.clone(), false));
            }
            ensure_link_capacity(state, &target)?;
            let link = PlanningLink {
                id: new_id(),
                kind: PlanningLinkKind::Task,
                target: target.clone(),
                required: Some(required),
                task_id: Some(task_id.to_string()),
                title: None,
                command: None,
                path: None,
                requirement_id: None,
                reason: None,
                source,
                plan_revision: plan_revision_for(state, &target),
                status: PlanningLinkStatus::Declared,
                created_at: timestamp(),
                revoked_at: None,
                revoked_source: None,
                approval: None,
            };
            state.links.push(link.clone());
            Ok((link, true))
        })
    }

    pub fn unlink_task(&self, link_id: &str, source: Value) -> AppResult<PlanningLink> {
        self.revoke_link(link_id, PlanningLinkKind::Task, source)
    }

    pub fn revoke_requirement(&self, link_id: &str, source: Value) -> AppResult<PlanningLink> {
        self.store.update_if_changed(|state| {
            let link = state
                .links
                .iter_mut()
                .find(|link| link.id == link_id)
                .ok_or_else(|| {
                    coded(
                        "PLANNING_LINK_NOT_FOUND",
                        format!("planning link not found: {link_id}"),
                    )
                })?;
            if link.kind == PlanningLinkKind::Task {
                return Err(coded(
                    "PLANNING_LINK_KIND_MISMATCH",
                    "task links use unlink_task, not revoke_requirement",
                ));
            }
            if link.status == PlanningLinkStatus::Revoked {
                return Ok((link.clone(), false));
            }
            link.status = PlanningLinkStatus::Revoked;
            link.revoked_at = Some(timestamp());
            link.revoked_source = Some(source);
            Ok((link.clone(), true))
        })
    }

    /// 本机人工批准 waiver：绑定它目标当前的要求摘要。同一摘要下重复批准不改状态。
    pub fn approve_waiver(&self, link_id: &str, source: Value) -> AppResult<PlanningLink> {
        self.store.update_if_changed(|state| {
            let index = state
                .links
                .iter()
                .position(|link| link.id == link_id)
                .ok_or_else(|| {
                    coded(
                        "PLANNING_LINK_NOT_FOUND",
                        format!("planning link not found: {link_id}"),
                    )
                })?;
            let link = &state.links[index];
            if link.kind != PlanningLinkKind::Waiver {
                return Err(coded(
                    "PLANNING_LINK_KIND_MISMATCH",
                    "only waiver links can be approved",
                ));
            }
            if link.status == PlanningLinkStatus::Revoked {
                return Err(coded(
                    "PLANNING_LINK_REVOKED",
                    format!("waiver {link_id} was revoked; declare a new one"),
                ));
            }
            let waived = link.requirement_id.as_deref().is_some_and(|id| {
                state
                    .links
                    .iter()
                    .any(|other| other.id == id && other.status == PlanningLinkStatus::Declared)
            });
            if !waived {
                return Err(coded(
                    "LINK_REQUIREMENT_NOT_FOUND",
                    "the waived requirement was revoked or no longer exists",
                ));
            }
            let digest = link_target_digest(state, &link.target).ok_or_else(|| {
                coded(
                    "LINK_TARGET_NOT_FOUND",
                    "the waiver target no longer exists",
                )
            })?;
            let link = &mut state.links[index];
            if link
                .approval
                .as_ref()
                .is_some_and(|approval| approval.requirements_digest == digest)
            {
                return Ok((link.clone(), false));
            }
            link.approval = Some(WaiverApproval {
                source,
                approved_at: timestamp(),
                requirements_digest: digest,
            });
            Ok((link.clone(), true))
        })
    }

    /// 本机人工驳回 waiver：按 operator 身份撤销，理由记在撤销来源里。
    pub fn reject_waiver(
        &self,
        link_id: &str,
        reason: Option<String>,
        mut source: Value,
    ) -> AppResult<PlanningLink> {
        if let Some(reason) = reason.and_then(non_empty) {
            source["reason"] = Value::String(reason);
        }
        self.revoke_link(link_id, PlanningLinkKind::Waiver, source)
    }

    fn revoke_link(
        &self,
        link_id: &str,
        kind: PlanningLinkKind,
        source: Value,
    ) -> AppResult<PlanningLink> {
        self.store.update_if_changed(|state| {
            let link = state
                .links
                .iter_mut()
                .find(|link| link.id == link_id)
                .ok_or_else(|| {
                    coded(
                        "PLANNING_LINK_NOT_FOUND",
                        format!("planning link not found: {link_id}"),
                    )
                })?;
            if link.kind != kind {
                return Err(coded(
                    "PLANNING_LINK_KIND_MISMATCH",
                    format!("planning link is not a {kind:?} link"),
                ));
            }
            if link.status == PlanningLinkStatus::Revoked {
                return Ok((link.clone(), false));
            }
            link.status = PlanningLinkStatus::Revoked;
            link.revoked_at = Some(timestamp());
            link.revoked_source = Some(source);
            Ok((link.clone(), true))
        })
    }

    pub fn update_execution_checkpoint(
        &self,
        goal_id: &str,
        current_step_id: Option<String>,
        completed_step_ids: Vec<String>,
        last_error: Option<String>,
    ) -> AppResult<Goal> {
        self.store.update(|state| {
            let goal = state
                .goals
                .iter_mut()
                .find(|goal| goal.id == goal_id)
                .ok_or_else(|| AppError::Message(format!("goal not found: {goal_id}")))?;
            goal.execution_checkpoint = Some(ExecutionCheckpoint {
                current_step_id,
                completed_step_ids,
                last_error,
                updated_at: timestamp(),
            });
            goal.updated_at = timestamp();
            Ok(goal.clone())
        })
    }

    pub fn resume_context(&self) -> AppResult<Option<(Goal, Plan)>> {
        let state = self.store.load()?;
        let Some(goal_id) = state.focus_goal_id else {
            return Ok(None);
        };
        let Some(goal) = state.goals.iter().find(|goal| goal.id == goal_id) else {
            return Ok(None);
        };
        let plan = state
            .focus_plan_id
            .as_deref()
            .and_then(|id| state.plans.iter().find(|plan| plan.id == id));
        Ok(plan.cloned().map(|plan| (goal.clone(), plan)))
    }
}

fn validate_link_target(state: &PlanningState, target: &PlanningLinkTarget) -> AppResult<()> {
    if target.criterion_id.is_some() && target.goal_id.is_none() {
        return Err(coded(
            "INVALID_ARGUMENT",
            "criterion_id requires goal_id target",
        ));
    }
    match (&target.plan_id, &target.goal_id) {
        (Some(plan_id), None) => {
            if !state.plans.iter().any(|plan| &plan.id == plan_id) {
                return Err(coded("LINK_TARGET_NOT_FOUND", plan_id.clone()));
            }
        }
        (None, Some(goal_id)) => {
            let goal = state
                .goals
                .iter()
                .find(|goal| &goal.id == goal_id)
                .ok_or_else(|| coded("LINK_TARGET_NOT_FOUND", goal_id.clone()))?;
            if let Some(criterion_id) = &target.criterion_id {
                if !goal
                    .success_criteria
                    .iter()
                    .any(|criterion| &criterion.id == criterion_id)
                {
                    return Err(coded("LINK_CRITERION_NOT_FOUND", criterion_id.clone()));
                }
            }
        }
        _ => {
            return Err(coded(
                "INVALID_ARGUMENT",
                "link target must be exactly one of plan_id or goal_id",
            ))
        }
    }
    Ok(())
}

fn plan_revision_for(state: &PlanningState, target: &PlanningLinkTarget) -> Option<u32> {
    target.plan_id.as_ref().and_then(|plan_id| {
        state
            .plans
            .iter()
            .find(|plan| &plan.id == plan_id)
            .map(|plan| plan.revision)
    })
}

fn ensure_link_capacity(state: &PlanningState, target: &PlanningLinkTarget) -> AppResult<()> {
    let count = state
        .links
        .iter()
        .filter(|link| link.status == PlanningLinkStatus::Declared && link.target == *target)
        .count();
    if count >= 100 {
        return Err(coded("LINK_LIMIT_REACHED", "100 declared links per target"));
    }
    Ok(())
}

fn same_requirement_key(
    link: &PlanningLink,
    kind: PlanningLinkKind,
    target: &PlanningLinkTarget,
    title: Option<&str>,
    command: Option<&str>,
    path: Option<&str>,
    requirement_id: Option<&str>,
) -> bool {
    if link.kind != kind || link.target != *target {
        return false;
    }
    match kind {
        PlanningLinkKind::Check => {
            link.title.as_deref() == title && link.redacted_command().as_deref() == command
        }
        PlanningLinkKind::Review => link.title.as_deref() == title,
        PlanningLinkKind::Artifact => {
            link.title.as_deref() == title && link.path.as_deref() == path
        }
        PlanningLinkKind::Waiver => link.requirement_id.as_deref() == requirement_id,
        PlanningLinkKind::Task => false,
    }
}

fn already_declared(link_id: &str, revoke_action: &str) -> AppError {
    coded(
        "LINK_ALREADY_DECLARED",
        format!(
            "link {link_id} already declares this with a different required or reason; {revoke_action} it first, then declare again"
        ),
    )
}

fn validate_requirement_shape(
    kind: PlanningLinkKind,
    has_title: bool,
    has_command: bool,
    has_path: bool,
    has_requirement_id: bool,
    has_reason: bool,
) -> AppResult<()> {
    let ok = match kind {
        PlanningLinkKind::Check => has_title && !has_path && !has_requirement_id && !has_reason,
        PlanningLinkKind::Review => {
            has_title && !has_command && !has_path && !has_requirement_id && !has_reason
        }
        PlanningLinkKind::Artifact => {
            has_title && has_path && !has_command && !has_requirement_id && !has_reason
        }
        PlanningLinkKind::Waiver => {
            !has_title && !has_command && !has_path && has_requirement_id && has_reason
        }
        PlanningLinkKind::Task => false,
    };
    if ok {
        Ok(())
    } else {
        Err(coded(
            "INVALID_ARGUMENT",
            format!("invalid fields for {kind:?} requirement"),
        ))
    }
}

fn bounded_text(value: &str, label: &str, max_chars: usize) -> AppResult<String> {
    let value = value.trim();
    if value.is_empty() {
        return Err(coded(
            "INVALID_ARGUMENT",
            format!("{label} cannot be empty"),
        ));
    }
    if value.chars().count() > max_chars {
        return Err(coded(
            "INVALID_ARGUMENT",
            format!("{label} exceeds {max_chars} characters"),
        ));
    }
    Ok(value.to_string())
}

/// 提请验收的结果：成功写入，或因声明的证据不成立而未写。
#[derive(Debug, Clone)]
pub enum ReviewOutcome<T> {
    Requested(T),
    EvidenceNotSatisfied { assessment: String, blockers: Value },
}

fn review_gate<T>(
    state: &PlanningState,
    target: CompletionTarget<'_>,
    source: Value,
    harness: &Harness,
) -> Result<ReviewRequest, ReviewOutcome<T>> {
    let declared = !graph_links(state, &target).is_empty();
    let report = completion_report(state, target, harness);
    let assessment = report["assessment"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    if declared && assessment != "evidence_satisfied" {
        return Err(ReviewOutcome::EvidenceNotSatisfied {
            assessment,
            blockers: report["blockers"].clone(),
        });
    }
    Ok(ReviewRequest {
        requested_at: timestamp(),
        source,
        requirements_digest: requirements_digest(state, target),
        gate: if declared {
            ReviewGate::EvidenceSatisfied
        } else {
            ReviewGate::LegacyNotDeclared
        },
        assessment,
        snapshot: report_snapshot(&report),
    })
}

/// 验收前复核通过时当前快照上的结论，用来写 `acceptance`。
struct AcceptanceCheck {
    digest: String,
    snapshot: ReviewSnapshot,
    assessment: String,
}

impl AcceptanceCheck {
    fn acceptance(
        &self,
        now: &str,
        source: Value,
        review_request: Option<ReviewRequest>,
        via_goal_id: Option<String>,
    ) -> Acceptance {
        Acceptance {
            accepted_at: now.to_string(),
            source,
            review_request,
            requirements_digest: self.digest.clone(),
            snapshot: self.snapshot.clone(),
            assessment: self.assessment.clone(),
            via_goal_id,
        }
    }
}

/// 按顺序复核：有声明却没有提请记录、要求摘要变了、提请用的 grant 不再有效、
/// 提请时成立的证据现在不成立。
fn acceptance_check(
    state: &PlanningState,
    target: CompletionTarget<'_>,
    request: Option<&ReviewRequest>,
    harness: &Harness,
    grant_active: &dyn Fn(&str) -> bool,
) -> AppResult<AcceptanceCheck> {
    let digest = requirements_digest(state, target);
    match request {
        None if !graph_links(state, &target).is_empty() => {
            return Err(coded(
                "REVIEW_REQUEST_STALE",
                "this target has declared requirements but no review_request; request review again",
            ));
        }
        None => {}
        Some(request) => {
            if request.requirements_digest != digest {
                return Err(coded(
                    "REVIEW_REQUIREMENTS_CHANGED",
                    "requirements changed after review was requested; request review again",
                ));
            }
            if let Some(grant_id) = request.source.get("grant_id").and_then(Value::as_str) {
                if !grant_active(grant_id) {
                    return Err(coded(
                        "REVIEW_AUTHORIZATION_CHANGED",
                        format!("grant {grant_id} that requested review is no longer active"),
                    ));
                }
            }
        }
    }
    let report = completion_report(state, target, harness);
    let assessment = report["assessment"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    if request.is_some_and(|request| request.gate == ReviewGate::EvidenceSatisfied)
        && assessment != "evidence_satisfied"
    {
        return Err(coded(
            "REVIEW_EVIDENCE_STALE",
            format!(
                "evidence no longer holds on the current snapshot ({assessment}); blockers: {}",
                report["blockers"]
            ),
        ));
    }
    Ok(AcceptanceCheck {
        digest,
        snapshot: report_snapshot(&report),
        assessment,
    })
}

fn report_snapshot(report: &Value) -> ReviewSnapshot {
    let text = |key: &str| report["snapshot"][key].as_str().map(str::to_string);
    ReviewSnapshot {
        branch: text("branch"),
        head: text("head"),
        fingerprint: text("fingerprint").unwrap_or_default(),
    }
}

fn coded(code: &str, message: impl Into<String>) -> AppError {
    AppError::Message(format!("{code}: {}", message.into()))
}

fn required_text(value: &str, label: &str) -> AppResult<String> {
    non_empty(value.to_string())
        .ok_or_else(|| AppError::Message(format!("{label} cannot be empty")))
}

fn non_empty(value: String) -> Option<String> {
    let value = value.trim().to_string();
    (!value.is_empty()).then_some(value)
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tempfile::tempdir;

    use super::*;

    fn test_harness(workspace: &tempfile::TempDir) -> (Harness, tempfile::TempDir) {
        let storage = tempdir().expect("harness storage");
        let harness =
            Harness::new(workspace.path().into(), storage.path().into()).expect("harness");
        (harness, storage)
    }

    #[test]
    fn planning_state_is_stored_inside_workspace() {
        let workspace = tempdir().expect("workspace");
        let service = PlanningService::new(workspace.path());

        let goal = service
            .create_goal(
                "Ship Goal mode",
                "Persist Goal state with the project",
                vec!["Goal survives restart".into()],
                vec!["Do not use app data".into()],
            )
            .expect("create goal");
        let plan = service
            .create_plan(
                Some(goal.id.clone()),
                "First plan",
                "Implement project-local planning",
                vec!["Model".into(), "Store".into()],
            )
            .expect("create plan");

        assert!(workspace
            .path()
            .join(super::super::PLANNING_RELATIVE_PATH)
            .exists());
        let reloaded = PlanningService::new(workspace.path())
            .state()
            .expect("reload");
        assert_eq!(reloaded.goals.len(), 1);
        assert_eq!(reloaded.plans.len(), 1);
        assert_eq!(reloaded.goals[0].plan_ids, vec![plan.id]);
    }

    #[test]
    fn updating_plan_progress_preserves_goal_link() {
        let workspace = tempdir().expect("workspace");
        let service = PlanningService::new(workspace.path());
        let goal = service
            .create_goal("Goal", "Objective", Vec::new(), Vec::new())
            .expect("goal");
        let plan = service
            .create_plan(Some(goal.id), "Plan", "Objective", vec!["Step".into()])
            .expect("plan");
        let step_id = plan.steps[0].id.clone();

        let updated = service
            .update_plan(
                &plan.id,
                Some(PlanStatus::Active),
                vec![(step_id, PlanStepStatus::Completed, None)],
                Some(true),
            )
            .expect("update");

        assert_eq!(updated.status, PlanStatus::Active);
        assert_eq!(updated.steps[0].status, PlanStepStatus::Completed);
        assert_eq!(service.state().expect("state").focus_plan_id, Some(plan.id));
    }

    #[test]
    fn execution_ledger_converges_goal_plan_task_and_history_state() {
        let workspace = tempdir().expect("workspace");
        let service = PlanningService::new(workspace.path());
        let goal = service
            .create_goal("Goal", "Objective", Vec::new(), Vec::new())
            .expect("goal");
        service
            .update_goal(&goal.id, None, None, None, None, None, Some(true))
            .expect("focus goal");
        let plan = service
            .create_plan(
                Some(goal.id.clone()),
                "Plan",
                "Objective",
                vec!["Step".into()],
            )
            .expect("plan");
        let step_id = plan.steps[0].id.clone();
        service
            .update_plan(
                &plan.id,
                Some(PlanStatus::Active),
                vec![(step_id.clone(), PlanStepStatus::InProgress, None)],
                Some(true),
            )
            .expect("focus plan");

        let state = service
            .record_execution(ExecutionLedgerUpdate {
                task_id: Some("task-1".into()),
                last_tool: Some("history_manage:checkpoint".into()),
                state: Some("completed".into()),
                history_checkpoint_ref: Some("docs/history-session/6.md".into()),
                verification: vec!["cargo test".into()],
                ..ExecutionLedgerUpdate::default()
            })
            .expect("record execution");

        assert_eq!(state.execution.goal_id.as_deref(), Some(goal.id.as_str()));
        assert_eq!(state.execution.plan_id.as_deref(), Some(plan.id.as_str()));
        assert_eq!(state.execution.step_id.as_deref(), Some(step_id.as_str()));
        assert_eq!(state.execution.task_id.as_deref(), Some("task-1"));
        assert_eq!(
            state.execution.history_checkpoint_ref.as_deref(),
            Some("docs/history-session/6.md")
        );
        assert_eq!(
            state.goals[0]
                .execution_checkpoint
                .as_ref()
                .unwrap()
                .current_step_id
                .as_deref(),
            Some(step_id.as_str())
        );
    }

    #[test]
    fn ai_review_request_waits_for_human_acceptance_and_archives_after_acceptance() {
        let workspace = tempdir().expect("workspace");
        let service = PlanningService::new(workspace.path());
        let goal = service
            .create_goal(
                "AI goal",
                "Finish the requested work",
                Vec::new(),
                Vec::new(),
            )
            .expect("goal");
        service
            .update_goal(&goal.id, None, None, None, None, None, Some(true))
            .expect("focus goal");
        let plan = service
            .create_plan(
                Some(goal.id.clone()),
                "AI plan",
                "Execute the implementation",
                vec!["Implement".into(), "Verify".into()],
            )
            .expect("plan");
        service
            .update_plan(&plan.id, Some(PlanStatus::Active), Vec::new(), Some(true))
            .expect("focus plan");

        let harness = test_harness(&workspace);
        let ReviewOutcome::Requested(reviewed_plan) = service
            .request_plan_review(
                &plan.id,
                "Implementation and verification completed",
                json!({"authority": "mcp"}),
                &harness.0,
            )
            .expect("request plan review")
        else {
            panic!("legacy plan review must be requested")
        };
        let ReviewOutcome::Requested(reviewed_goal) = service
            .request_goal_review(
                &goal.id,
                "All requested outcomes are ready for acceptance",
                json!({"authority": "mcp"}),
                &harness.0,
            )
            .expect("request goal review")
        else {
            panic!("legacy goal review must be requested")
        };
        assert_eq!(reviewed_plan.status, PlanStatus::AwaitingAcceptance);
        assert_eq!(reviewed_goal.status, GoalStatus::AwaitingAcceptance);

        let archived_goal = service
            .accept_goal_review(
                &goal.id,
                json!({"authority": "operator"}),
                &harness.0,
                &|_| unreachable!("legacy requests carry no grant"),
            )
            .expect("accept goal");
        let state = service.state().expect("state");
        assert_eq!(archived_goal.status, GoalStatus::Archived);
        assert!(archived_goal.archived_at.is_some());
        let acceptance = archived_goal.acceptance.as_ref().expect("acceptance");
        assert_eq!(acceptance.source["authority"], "operator");
        assert_eq!(
            acceptance.review_request.as_ref().unwrap().gate,
            ReviewGate::LegacyNotDeclared
        );
        assert!(archived_goal.review_request.is_none());
        let archived_plan = state.plans.iter().find(|item| item.id == plan.id).unwrap();
        assert_eq!(
            archived_plan
                .acceptance
                .as_ref()
                .unwrap()
                .via_goal_id
                .as_deref(),
            Some(goal.id.as_str())
        );
        assert_eq!(state.focus_goal_id, None);
        assert_eq!(state.focus_plan_id, None);
        assert_eq!(
            state
                .plans
                .iter()
                .find(|item| item.id == plan.id)
                .unwrap()
                .status,
            PlanStatus::Archived
        );
    }

    #[test]
    fn rearchiving_a_reopened_goal_or_plan_requires_fresh_acceptance() {
        let workspace = tempdir().unwrap();
        let service = PlanningService::new(workspace.path());
        let harness = test_harness(&workspace);
        let goal = service
            .create_goal("Goal", "Objective", Vec::new(), Vec::new())
            .unwrap();
        let plan = service
            .create_plan(Some(goal.id.clone()), "Plan", "Objective", Vec::new())
            .unwrap();
        service
            .request_goal_review(&goal.id, "Ready", json!({"authority": "mcp"}), &harness.0)
            .unwrap();
        service
            .accept_goal_review(
                &goal.id,
                json!({"authority": "operator"}),
                &harness.0,
                &|_| true,
            )
            .unwrap();
        let state = service.state().unwrap();
        assert!(state.goals[0].acceptance.is_some());
        assert_eq!(
            state.plans[0].acceptance.as_ref().unwrap().via_goal_id,
            Some(goal.id.clone())
        );

        for (goal_status, plan_status) in [
            (GoalStatus::Active, PlanStatus::Active),
            (GoalStatus::Archived, PlanStatus::Archived),
        ] {
            service
                .update_goal(&goal.id, None, None, Some(goal_status), None, None, None)
                .unwrap();
            service
                .update_plan(&plan.id, Some(plan_status), Vec::new(), None)
                .unwrap();
        }

        let state = service.state().unwrap();
        let goal_report =
            completion_report(&state, CompletionTarget::Goal(&state.goals[0]), &harness.0);
        let plan_report =
            completion_report(&state, CompletionTarget::Plan(&state.plans[0]), &harness.0);
        assert_eq!(
            [
                goal_report["formal_completion"].as_bool(),
                plan_report["formal_completion"].as_bool()
            ],
            [Some(false), Some(false)]
        );
        assert!(state.goals[0].acceptance.is_none());
        assert!(state.plans[0].acceptance.is_none());
    }

    #[test]
    fn rejected_review_reactivates_work_and_preserves_human_feedback() {
        let workspace = tempdir().expect("workspace");
        let service = PlanningService::new(workspace.path());
        let goal = service
            .create_goal("Review me", "Need human acceptance", Vec::new(), Vec::new())
            .expect("goal");
        let harness = test_harness(&workspace);
        service
            .request_goal_review(
                &goal.id,
                "Ready for review",
                json!({"authority": "mcp"}),
                &harness.0,
            )
            .expect("request review");

        let rejected = service
            .reject_goal_review(&goal.id, Some("Add one more regression test".into()))
            .expect("reject review");
        let state = service.state().expect("state");
        assert_eq!(rejected.status, GoalStatus::Active);
        assert_eq!(
            rejected.review_feedback.as_deref(),
            Some("Add one more regression test")
        );
        assert_eq!(state.focus_goal_id.as_deref(), Some(goal.id.as_str()));
        assert!(rejected.review_request.is_none());
        let rejection = rejected.last_rejection.as_ref().expect("last_rejection");
        assert_eq!(
            rejection.feedback.as_deref(),
            Some("Add one more regression test")
        );
        assert_eq!(
            rejection.requirements_digest,
            requirements_digest(&state, CompletionTarget::Goal(&state.goals[0]))
        );
    }

    fn awaiting_plan(source: Value) -> (tempfile::TempDir, PlanningService, Harness, Goal, Plan) {
        let workspace = tempdir().expect("workspace");
        let service = PlanningService::new(workspace.path());
        let goal = service
            .create_goal("Goal", "Objective", Vec::new(), Vec::new())
            .expect("goal");
        let plan = service
            .create_plan(
                Some(goal.id.clone()),
                "Plan",
                "Objective",
                vec!["Step".into()],
            )
            .expect("plan");
        let harness = Harness::new(workspace.path().into(), workspace.path().join(".harness"))
            .expect("harness");
        let ReviewOutcome::Requested(plan) = service
            .request_plan_review(&plan.id, "ready", source, &harness)
            .expect("request")
        else {
            panic!("legacy plan review must be requested")
        };
        (workspace, service, harness, goal, plan)
    }

    fn accept_code<T: std::fmt::Debug>(result: AppResult<T>) -> String {
        let message = result.unwrap_err().to_string();
        message.split(':').next().unwrap().to_string()
    }

    #[test]
    fn acceptance_rejects_changed_goal_constraints_without_writing() {
        let workspace = tempdir().unwrap();
        let service = PlanningService::new(workspace.path());
        let harness = test_harness(&workspace);
        let goal = service
            .create_goal("Goal", "Objective", Vec::new(), Vec::new())
            .unwrap();
        let request = service
            .request_goal_review(&goal.id, "Ready", json!({"authority": "mcp"}), &harness.0)
            .unwrap();
        assert!(matches!(request, ReviewOutcome::Requested(_)));
        service
            .update_goal(
                &goal.id,
                None,
                None,
                None,
                Some(vec!["No new dependencies".into()]),
                None,
                None,
            )
            .unwrap();

        let path = workspace.path().join(super::super::PLANNING_RELATIVE_PATH);
        let before = std::fs::read(&path).unwrap();
        let result = service.accept_goal_review(&goal.id, json!({}), &harness.0, &|_| true);
        assert_eq!(accept_code(result), "REVIEW_REQUIREMENTS_CHANGED");
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn acceptance_rejects_changed_requirements_and_keeps_the_state() {
        let (workspace, service, harness, _goal, plan) =
            awaiting_plan(json!({"authority": "operator"}));
        service
            .store
            .update(|state| {
                state.plans[0].steps[0].title = "Renamed".into();
                Ok(())
            })
            .expect("change step");
        let path = workspace.path().join(super::super::PLANNING_RELATIVE_PATH);
        let before = std::fs::read(&path).unwrap();
        let result = service.accept_plan_review(&plan.id, json!({}), &harness, &|_| true);
        assert_eq!(accept_code(result), "REVIEW_REQUIREMENTS_CHANGED");
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert_eq!(
            service.state().unwrap().plans[0].status,
            PlanStatus::AwaitingAcceptance
        );
    }

    #[test]
    fn acceptance_needs_the_requesting_grant_to_stay_active() {
        let source = json!({"authority": "mcp", "grant_id": "grant-1"});
        let (_workspace, service, harness, _goal, plan) = awaiting_plan(source);
        let revoked = service.accept_plan_review(&plan.id, json!({}), &harness, &|_| false);
        assert_eq!(accept_code(revoked), "REVIEW_AUTHORIZATION_CHANGED");
        assert_eq!(
            service.state().unwrap().plans[0].status,
            PlanStatus::AwaitingAcceptance
        );

        // 轮换凭据不换 grant_id，只要 grant 仍有效就照常验收。
        let accepted = service
            .accept_plan_review(
                &plan.id,
                json!({"authority": "operator"}),
                &harness,
                &|id| id == "grant-1",
            )
            .expect("accept with active grant");
        assert_eq!(accepted.status, PlanStatus::Archived);
        assert_eq!(
            accepted.acceptance.unwrap().review_request.unwrap().source["grant_id"],
            "grant-1"
        );
    }

    #[test]
    fn a_linked_target_awaiting_without_a_review_request_is_stale() {
        let (_workspace, service, harness, _goal, plan) =
            awaiting_plan(json!({"authority": "operator"}));
        service
            .store
            .update(|state| {
                state.plans[0].review_request = None;
                Ok(())
            })
            .expect("drop request");
        let legacy = service
            .accept_plan_review(
                &plan.id,
                json!({"authority": "operator"}),
                &harness,
                &|_| true,
            )
            .expect("no links: legacy accept");
        assert!(legacy.acceptance.unwrap().review_request.is_none());

        let (_workspace, service, harness, _goal, plan) =
            awaiting_plan(json!({"authority": "operator"}));
        service
            .store
            .update(|state| {
                state.plans[0].review_request = None;
                let now = timestamp();
                state.links.push(PlanningLink {
                    id: "link-1".into(),
                    kind: PlanningLinkKind::Artifact,
                    target: PlanningLinkTarget {
                        plan_id: Some(state.plans[0].id.clone()),
                        goal_id: None,
                        criterion_id: None,
                    },
                    status: PlanningLinkStatus::Declared,
                    required: None,
                    task_id: None,
                    command: None,
                    path: Some("out.txt".into()),
                    requirement_id: None,
                    title: Some("Out".into()),
                    reason: None,
                    plan_revision: None,
                    source: json!({"authority": "operator"}),
                    created_at: now,
                    revoked_at: None,
                    revoked_source: None,
                    approval: None,
                });
                Ok(())
            })
            .expect("old linked target");
        let stale = service.accept_plan_review(&plan.id, json!({}), &harness, &|_| true);
        assert_eq!(accept_code(stale), "REVIEW_REQUEST_STALE");
        let rejected = service
            .reject_plan_review(&plan.id, Some("redo".into()))
            .expect("old targets can still be rejected");
        assert_eq!(rejected.status, PlanStatus::Active);
        assert!(rejected.last_rejection.is_some());
    }

    #[test]
    fn goal_acceptance_records_which_goal_archived_its_plans() {
        let workspace = tempdir().expect("workspace");
        let service = PlanningService::new(workspace.path());
        let goal = service
            .create_goal("Goal", "Objective", Vec::new(), Vec::new())
            .expect("goal");
        let plan = service
            .create_plan(
                Some(goal.id.clone()),
                "Plan",
                "Objective",
                vec!["Step".into()],
            )
            .expect("plan");
        let harness = Harness::new(workspace.path().into(), workspace.path().join(".harness"))
            .expect("harness");
        service
            .request_goal_review(
                &goal.id,
                "ready",
                json!({"authority": "operator"}),
                &harness,
            )
            .expect("request");
        service
            .accept_goal_review(
                &goal.id,
                json!({"authority": "operator"}),
                &harness,
                &|_| true,
            )
            .expect("accept");
        let state = service.state().unwrap();
        let plan = state.plans.iter().find(|item| item.id == plan.id).unwrap();
        assert_eq!(plan.status, PlanStatus::Archived);
        let acceptance = plan.acceptance.as_ref().expect("plan acceptance");
        assert_eq!(acceptance.via_goal_id.as_deref(), Some(goal.id.as_str()));
        assert_eq!(
            acceptance.requirements_digest,
            requirements_digest(&state, CompletionTarget::Plan(plan))
        );
    }
}
