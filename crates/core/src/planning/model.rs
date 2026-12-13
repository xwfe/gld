use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const PLANNING_SCHEMA_VERSION: u32 = 3;

pub use gld_protocol::planning::{GoalStatus, PlanStatus, PlanStepStatus, PlanningMode};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalStatus {
    #[default]
    PendingApproval,
    Approved,
    Rejected,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanningProposal {
    pub id: String,
    pub source_request: String,
    pub title: String,
    pub objective: String,
    #[serde(default)]
    pub success_criteria: Vec<String>,
    #[serde(default)]
    pub constraints: Vec<String>,
    #[serde(default)]
    pub plan_steps: Vec<String>,
    #[serde(default)]
    pub approval_status: ProposalStatus,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SuccessCriterion {
    pub id: String,
    pub text: String,
    #[serde(default)]
    pub completed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Goal {
    pub id: String,
    pub title: String,
    pub objective: String,
    pub status: GoalStatus,
    #[serde(default)]
    pub success_criteria: Vec<SuccessCriterion>,
    #[serde(default)]
    pub constraints: Vec<String>,
    #[serde(default)]
    pub plan_ids: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default)]
    pub archived_at: Option<String>,
    #[serde(default)]
    pub review_requested_at: Option<String>,
    #[serde(default)]
    pub review_summary: Option<String>,
    #[serde(default)]
    pub review_feedback: Option<String>,
    #[serde(default)]
    pub execution_checkpoint: Option<ExecutionCheckpoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_request: Option<ReviewRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acceptance: Option<Acceptance>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_rejection: Option<Rejection>,
}

/// 提请验收那一刻的要求摘要、门槛和快照；验收时拿它和现在比。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReviewRequest {
    pub requested_at: String,
    pub source: Value,
    pub requirements_digest: String,
    pub gate: ReviewGate,
    pub assessment: String,
    pub snapshot: ReviewSnapshot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewGate {
    /// 目标图里有声明的要求，提请时 completion 为 `evidence_satisfied`。
    EvidenceSatisfied,
    /// 目标图里没有任何声明，沿用旧的直接提请。
    LegacyNotDeclared,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewSnapshot {
    pub branch: Option<String>,
    pub head: Option<String>,
    pub fingerprint: String,
}

/// 本机人工验收的记录；要求摘要仍一致时，归档才算正式完成。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Acceptance {
    pub accepted_at: String,
    pub source: Value,
    pub review_request: Option<ReviewRequest>,
    pub requirements_digest: String,
    pub snapshot: ReviewSnapshot,
    pub assessment: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via_goal_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rejection {
    pub rejected_at: String,
    pub feedback: Option<String>,
    pub requirements_digest: String,
}

/// waiver 的本机批准，只对批准时那份要求摘要有效。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WaiverApproval {
    pub source: Value,
    pub approved_at: String,
    pub requirements_digest: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecutionCheckpoint {
    pub current_step_id: Option<String>,
    #[serde(default)]
    pub completed_step_ids: Vec<String>,
    pub last_error: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ExecutionLedger {
    pub goal_id: Option<String>,
    pub plan_id: Option<String>,
    pub step_id: Option<String>,
    pub task_id: Option<String>,
    pub last_tool: Option<String>,
    /// 最近一次被记账的调用结果如何：completed / failed / running / timed_out /
    /// cancelled / unknown。命令类工具按命令终态算，不按调用的顶层 ok 算。
    #[serde(default)]
    pub state: String,
    /// 调用本身（参数、策略、传输）成没成。和 `state` 分开：命令退出非零时
    /// 它是 true、`state` 是 failed。
    #[serde(default)]
    pub call_ok: Option<bool>,
    /// 最近一条碰过的命令会话。后续 read_output 看到它结束了会补上终态。
    #[serde(default)]
    pub command: Option<CommandLedger>,
    pub last_error: Option<String>,
    #[serde(default)]
    pub changed_files: Vec<String>,
    pub history_checkpoint_ref: Option<String>,
    #[serde(default)]
    pub verification: Vec<String>,
    #[serde(default)]
    pub updated_at: String,
}

/// 台账里记的那条命令会话。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommandLedger {
    pub session_id: Option<String>,
    /// running / exited / timeout / killed / spawn_failed ……
    pub status: String,
    pub exit_code: Option<i64>,
    pub command_ok: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanStep {
    pub id: String,
    pub title: String,
    pub status: PlanStepStatus,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Plan {
    pub id: String,
    pub goal_id: Option<String>,
    pub title: String,
    pub objective: String,
    pub status: PlanStatus,
    #[serde(default)]
    pub steps: Vec<PlanStep>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub task_ids: Vec<String>,
    pub revision: u32,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default)]
    pub archived_at: Option<String>,
    #[serde(default)]
    pub review_requested_at: Option<String>,
    #[serde(default)]
    pub review_summary: Option<String>,
    #[serde(default)]
    pub review_feedback: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_request: Option<ReviewRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acceptance: Option<Acceptance>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_rejection: Option<Rejection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanningLinkTarget {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub criterion_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanningLinkKind {
    Task,
    Check,
    Review,
    Artifact,
    Waiver,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanningLinkStatus {
    Declared,
    Revoked,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanningLink {
    pub id: String,
    pub kind: PlanningLinkKind,
    pub target: PlanningLinkTarget,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requirement_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub source: Value,
    pub plan_revision: Option<u32>,
    pub status: PlanningLinkStatus,
    pub created_at: String,
    pub revoked_at: Option<String>,
    pub revoked_source: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<WaiverApproval>,
}

impl PlanningLink {
    pub(super) fn redacted_command(&self) -> Option<String> {
        let mut command = self.command.clone()?;
        if self.kind == PlanningLinkKind::Check {
            // 占位符可能比密钥长；声明时已限制原文长度，不能再次截断。
            crate::tools::history::redact_text(&mut command);
        }
        Some(command)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanningState {
    pub schema_version: u32,
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub mode: PlanningMode,
    pub focus_goal_id: Option<String>,
    pub focus_plan_id: Option<String>,
    #[serde(default)]
    pub proposals: Vec<PlanningProposal>,
    #[serde(default)]
    pub goals: Vec<Goal>,
    #[serde(default)]
    pub plans: Vec<Plan>,
    #[serde(default)]
    pub execution: ExecutionLedger,
    #[serde(default)]
    pub links: Vec<PlanningLink>,
}

impl Default for PlanningState {
    fn default() -> Self {
        Self {
            schema_version: PLANNING_SCHEMA_VERSION,
            revision: 0,
            mode: PlanningMode::Direct,
            focus_goal_id: None,
            focus_plan_id: None,
            proposals: Vec::new(),
            goals: Vec::new(),
            plans: Vec::new(),
            execution: ExecutionLedger::default(),
            links: Vec::new(),
        }
    }
}

pub(crate) fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

pub(crate) fn timestamp() -> String {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        .to_string()
}
