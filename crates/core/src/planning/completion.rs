//! 只读查看规划结构，并在当前工作区快照上核对显式关联的证据。
//!
//! 不写规划状态、执行账本、baseline 或任务状态，也不替调用方跑任何命令：旧任务终态或验收指针
//! 只有在现在这份内容上仍然成立才算证据。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path};

use serde_json::{json, Value};

use crate::harness::model::{TaskStatus, VerificationRecord, WorktreePosition};
use crate::harness::Harness;

use super::review::{graph_links, link_target_digest, requirements_digest};

use super::{
    Goal, GoalStatus, Plan, PlanStatus, PlanStepStatus, PlanningLink, PlanningLinkKind,
    PlanningLinkStatus, PlanningLinkTarget, PlanningState, ReviewGate,
};

/// 回包 `snapshot.unreadable` 最多列这么多条，总数看 `unreadable_count`。
const UNREADABLE_SHOWN: usize = 20;

#[derive(Clone, Copy)]
pub enum CompletionTarget<'a> {
    Goal(&'a Goal),
    Plan(&'a Plan),
}

pub(crate) fn completion_report(
    state: &PlanningState,
    target: CompletionTarget<'_>,
    harness: &Harness,
) -> Value {
    let (current, unreadable) = harness.current_position();
    let mut assessment = Assessment {
        state,
        harness,
        current,
        unreadable,
        records: HashMap::new(),
        blockers: Vec::new(),
        evidence_blockers: Vec::new(),
        plans: Vec::new(),
        tasks: Vec::new(),
        requirements: Vec::new(),
        verification_refs: Vec::new(),
    };
    let target_ref = target;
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
            assessment.goal_links(goal);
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
    let gaps = evidence_gaps(&assessment);
    let verdict = if !assessment.blockers.is_empty() {
        "structure_blocked"
    } else if !assessment.evidence_blockers.is_empty() {
        "evidence_blocked"
    } else {
        "evidence_satisfied"
    };
    let mut blockers = assessment.blockers;
    blockers.extend(assessment.evidence_blockers);
    let (acceptance, formal) = acceptance_view(state, target_ref, verdict);
    json!({
        "evaluation_only": true,
        "state_changed": false,
        "evaluation_scope": "planning_structure_and_current_snapshot_evidence",
        "planning_revision": state.revision,
        "target": target,
        "snapshot": {
            "branch": assessment.current.branch,
            "head": assessment.current.head,
            "fingerprint": assessment.current.fingerprint,
            "complete": assessment.unreadable.is_empty(),
            "unreadable_count": assessment.unreadable.len(),
            "unreadable": assessment.unreadable.iter().take(UNREADABLE_SHOWN).collect::<Vec<_>>(),
        },
        "assessment": verdict,
        "blockers": blockers,
        "plans": assessment.plans,
        "tasks": assessment.tasks,
        "requirements": assessment.requirements,
        "acceptance": acceptance,
        "formal_completion": formal,
        "formal_completion_note": "formal completion only comes from local human acceptance (gld planning goal|plan accept); evidence_satisfied alone is not formal completion",
        "evidence_assessment": {
            "status": if verdict == "evidence_satisfied" { "satisfied" } else { "blocked" },
            "gaps": gaps,
            "verification_refs": assessment.verification_refs
        }
    })
}

struct Assessment<'a> {
    state: &'a PlanningState,
    harness: &'a Harness,
    /// 本次评估开始时扫描一次的工作区位置，所有证据都对它核对。
    current: WorktreePosition,
    /// 这次扫描没读到的文件。非空时指纹不覆盖它们，本来会通过的证据改报 `SNAPSHOT_INCOMPLETE`。
    unreadable: Vec<String>,
    /// 按任务缓存的验收记录；读不了时记下原因码。
    records: HashMap<String, Result<Vec<VerificationRecord>, &'static str>>,
    blockers: Vec<Value>,
    /// 结构满足之后仍不能通过的证据项；与 `blockers` 分开，决定 `evidence_blocked`。
    evidence_blockers: Vec<Value>,
    plans: Vec<Value>,
    tasks: Vec<Value>,
    requirements: Vec<Value>,
    verification_refs: Vec<Value>,
}

impl Assessment<'_> {
    fn plan(&mut self, plan: &Plan) {
        let state = self.state;
        let task_links = state
            .links
            .iter()
            .filter(|link| {
                link.kind == PlanningLinkKind::Task
                    && link.status == PlanningLinkStatus::Declared
                    && link.target.plan_id.as_deref() == Some(plan.id.as_str())
            })
            .collect::<Vec<_>>();
        let task_refs = task_links
            .iter()
            .filter_map(|link| {
                link.task_id
                    .clone()
                    .map(|task_id| (task_id, link.required != Some(false)))
            })
            .collect::<Vec<_>>();
        let task_ids = task_refs
            .iter()
            .map(|(task_id, _)| task_id.clone())
            .collect::<Vec<_>>();
        for link in state.links.iter().filter(|link| {
            link.status == PlanningLinkStatus::Declared
                && link.kind != PlanningLinkKind::Task
                && link.target.plan_id.as_deref() == Some(plan.id.as_str())
        }) {
            self.requirement(link);
        }
        self.plans.push(json!({
            "plan_id": plan.id, "status": plan.status, "task_ids": task_ids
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
        if task_ids.is_empty() {
            self.blockers.push(json!({
                "code": "PLAN_TASK_LINKS_MISSING", "kind": "plan", "id": plan.id
            }));
        }
        let mut seen = HashSet::new();
        for (task_id, required) in &task_refs {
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
            self.task(&plan.id, task_id, *required);
        }
    }

    fn goal_links(&mut self, goal: &Goal) {
        let state = self.state;
        for link in state.links.iter().filter(|link| {
            link.status == PlanningLinkStatus::Declared
                && link.kind != PlanningLinkKind::Task
                && link.target.goal_id.as_deref() == Some(goal.id.as_str())
        }) {
            self.requirement(link);
        }
    }

    fn requirement(&mut self, link: &PlanningLink) {
        self.check_link_target(link);
        let mut value = json!({
            "link_id": link.id,
            "kind": link.kind,
            "target": link.target,
            "status": "declared",
            "verified": false,
            "plan_revision": link.plan_revision,
        });
        if let Some(required) = link.required {
            value["required"] = json!(required);
        }
        if let Some(status) = self.target_status(&link.target) {
            value["target_status"] = json!(status);
        }
        match link.kind {
            PlanningLinkKind::Check => {
                value["title"] = json!(link.title);
                let command = link.redacted_command();
                let evidence = self.check_evidence(link, command.as_deref());
                value["command"] = json!(command);
                self.attach_evidence(&mut value, link, evidence);
            }
            PlanningLinkKind::Review => {
                value["title"] = json!(link.title);
                // 审查记录要等 B8 才有来源；现在说不出它对应哪份快照，不能当通过。
                let evidence = evidence("unknown", Some("REVIEW_NOT_ASSESSABLE"));
                self.attach_evidence(&mut value, link, evidence);
            }
            PlanningLinkKind::Artifact => {
                value["title"] = json!(link.title);
                value["path"] = json!(link.path);
                let evidence = self.artifact_evidence(link);
                self.attach_evidence(&mut value, link, evidence);
            }
            PlanningLinkKind::Waiver => {
                value["requirement_id"] = json!(link.requirement_id);
                value["reason"] = json!(link.reason);
                let approval = self.waiver_approval(link);
                value["approval_status"] = json!(approval);
                value["approved"] = json!(approval == "approved");
                value["approval"] = json!(link.approval);
                let active = link.requirement_id.as_deref().is_some_and(|id| {
                    self.state
                        .links
                        .iter()
                        .any(|other| other.id == id && other.status == PlanningLinkStatus::Declared)
                });
                value["requirement_status"] = json!(if active { "declared" } else { "revoked" });
                if !active {
                    self.link_blocker("LINK_REQUIREMENT_NOT_FOUND", link);
                }
            }
            PlanningLinkKind::Task => {}
        }
        self.requirements.push(value);
    }

    /// 把证据结论挂到要求上；必需要求不是 `pass` 时报证据阻塞。
    fn attach_evidence(&mut self, value: &mut Value, link: &PlanningLink, evidence: Value) {
        let passed = evidence["status"] == "pass";
        let waived_by = self.approved_waiver_for(link);
        if let Some(waiver_id) = &waived_by {
            value["waived_by"] = json!(waiver_id);
        }
        if !passed && link.required != Some(false) && waived_by.is_none() {
            self.evidence_blockers.push(json!({
                "code": evidence["code"], "kind": "link", "id": link.id
            }));
        }
        value["verified"] = json!(passed);
        value["evidence"] = evidence;
    }

    /// 检查要求只按脱敏后的命令匹配目标下关联任务已接受的验收记录，不替调用方跑命令。
    fn check_evidence(&mut self, link: &PlanningLink, command: Option<&str>) -> Value {
        let Some(command) = command.map(str::trim).filter(|command| !command.is_empty()) else {
            return evidence("unknown", Some("CHECK_COMMAND_UNDECLARED"));
        };
        let mut matched = Vec::new();
        let mut unreadable = None;
        for task_id in self.target_task_ids(&link.target) {
            match self.records(&task_id) {
                Ok(records) => matched.extend(
                    records
                        .into_iter()
                        .filter(|record| record.command.trim() == command),
                ),
                Err(code) => {
                    unreadable.get_or_insert(code);
                }
            }
        }
        matched.sort_by_key(|record| record.created_at.parse::<u128>().unwrap_or(0));
        let mut newest_failure = None;
        for record in matched.iter().rev() {
            match self.harness.record_freshness(record, &self.current) {
                Ok(()) => return self.fresh_evidence(record),
                Err(code) => {
                    newest_failure.get_or_insert((code, record));
                }
            }
        }
        // 读不了的任务里可能正好有通过的记录，不能说它失败或没跑。
        if let Some(code) = unreadable {
            return evidence("unknown", Some(code));
        }
        if let Some((code, record)) = newest_failure {
            return record_evidence("fail", Some(code), record);
        }
        evidence("not_run", Some("CHECK_NOT_RUN"))
    }

    /// 产物要求只看现在工作区里那个路径：必须是工作区内的普通文件。
    ///
    /// 从工作区根一段一段往下看，任何一段是符号链接就停，不跟随：先跟随再查边界的话，
    /// 工作区外的路径存在与否会得到不同结论，completion 就成了探测工作区外文件的口子。
    fn artifact_evidence(&self, link: &PlanningLink) -> Value {
        let Some(path) = link.path.as_deref() else {
            return evidence("unknown", Some("ARTIFACT_PATH_MISSING"));
        };
        let mut full = self.harness.workspace_root().to_path_buf();
        let mut metadata = None;
        if !path.split('/').all(plain_segment) {
            return evidence("fail", Some("ARTIFACT_OUTSIDE_WORKSPACE"));
        }
        for part in path.split('/') {
            full.push(part);
            let current = match fs::symlink_metadata(&full) {
                Ok(current) => current,
                Err(error)
                    if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) =>
                {
                    return evidence("fail", Some("ARTIFACT_MISSING"))
                }
                Err(_) => return evidence("unknown", Some("ARTIFACT_UNREADABLE")),
            };
            if current.file_type().is_symlink() {
                return evidence("fail", Some("ARTIFACT_OUTSIDE_WORKSPACE"));
            }
            metadata = Some(current);
        }
        let Some(metadata) = metadata else {
            return evidence("unknown", Some("ARTIFACT_PATH_MISSING"));
        };
        if !metadata.is_file() {
            return evidence("fail", Some("ARTIFACT_NOT_FILE"));
        }
        let mut value = evidence("pass", None);
        value["bytes"] = json!(metadata.len());
        value
    }

    /// 目标下未撤销 task 关联的任务：Plan 目标取该 Plan；Goal 目标取它关联的各 Plan。
    fn target_task_ids(&self, target: &PlanningLinkTarget) -> Vec<String> {
        let plan_ids: Vec<&str> = match (&target.plan_id, &target.goal_id) {
            (Some(plan_id), _) => vec![plan_id.as_str()],
            (None, Some(goal_id)) => self
                .state
                .goals
                .iter()
                .find(|goal| &goal.id == goal_id)
                .map(|goal| goal.plan_ids.iter().map(String::as_str).collect())
                .unwrap_or_default(),
            (None, None) => Vec::new(),
        };
        let mut seen = HashSet::new();
        self.state
            .links
            .iter()
            .filter(|link| {
                link.kind == PlanningLinkKind::Task && link.status == PlanningLinkStatus::Declared
            })
            .filter(|link| {
                link.target
                    .plan_id
                    .as_deref()
                    .is_some_and(|plan_id| plan_ids.contains(&plan_id))
            })
            .filter_map(|link| link.task_id.clone())
            .filter(|task_id| seen.insert(task_id.clone()))
            .collect()
    }

    fn check_link_target(&mut self, link: &PlanningLink) {
        let state = self.state;
        match (&link.target.plan_id, &link.target.goal_id) {
            (Some(plan_id), None) => {
                if !state.plans.iter().any(|plan| &plan.id == plan_id) {
                    self.link_blocker("LINK_TARGET_NOT_FOUND", link);
                }
            }
            (None, Some(goal_id)) => match state.goals.iter().find(|goal| &goal.id == goal_id) {
                Some(goal) => {
                    if let Some(criterion_id) = &link.target.criterion_id {
                        if !goal
                            .success_criteria
                            .iter()
                            .any(|criterion| &criterion.id == criterion_id)
                        {
                            self.link_blocker("LINK_CRITERION_NOT_FOUND", link);
                        }
                    }
                }
                None => self.link_blocker("LINK_TARGET_NOT_FOUND", link),
            },
            _ => self.link_blocker("LINK_TARGET_INVALID", link),
        }
    }

    /// waiver 的批准只对它目标当前的要求摘要有效：没批准是 `pending`，摘要变了是 `stale`。
    fn waiver_approval(&self, link: &PlanningLink) -> &'static str {
        match &link.approval {
            None => "pending",
            Some(approval) => {
                if link_target_digest(self.state, &link.target).as_deref()
                    == Some(approval.requirements_digest.as_str())
                {
                    "approved"
                } else {
                    "stale"
                }
            }
        }
    }

    /// 抵掉这条要求的、当前有效的已批准 waiver。被抵掉的要求照常报告证据，只是不阻塞。
    fn approved_waiver_for(&self, link: &PlanningLink) -> Option<String> {
        self.state
            .links
            .iter()
            .filter(|waiver| {
                waiver.kind == PlanningLinkKind::Waiver
                    && waiver.status == PlanningLinkStatus::Declared
                    && waiver.requirement_id.as_deref() == Some(link.id.as_str())
            })
            .find(|waiver| self.waiver_approval(waiver) == "approved")
            .map(|waiver| waiver.id.clone())
    }

    fn link_blocker(&mut self, code: &str, link: &PlanningLink) {
        self.blockers.push(json!({
            "code": code, "kind": "link", "id": link.id
        }));
    }

    fn target_status(&self, target: &PlanningLinkTarget) -> Option<String> {
        fn status_string<T: serde::Serialize>(status: &T) -> Option<String> {
            serde_json::to_value(status)
                .ok()
                .and_then(|value| value.as_str().map(str::to_string))
        }
        if let Some(plan_id) = &target.plan_id {
            return self
                .state
                .plans
                .iter()
                .find(|plan| &plan.id == plan_id)
                .and_then(|plan| status_string(&plan.status));
        }
        if let Some(goal_id) = &target.goal_id {
            return self
                .state
                .goals
                .iter()
                .find(|goal| &goal.id == goal_id)
                .and_then(|goal| status_string(&goal.status));
        }
        None
    }

    fn task_blocker(&mut self, code: &str, plan_id: &str, task_id: &str) {
        self.blockers.push(json!({
            "code": code, "kind": "task", "id": task_id, "plan_id": plan_id
        }));
    }

    fn task(&mut self, plan_id: &str, task_id: &str, required: bool) {
        let mut reference = json!({"plan_id": plan_id, "task_id": task_id, "required": required});
        // Harness 任务由 simple UUID 标识。不能把项目内 JSON 的路径片段交给 load_task。
        if !valid_record_id(task_id) {
            reference["record_status"] = json!("invalid_reference");
            reference["evidence"] = evidence("blocked", Some("TASK_REFERENCE_INVALID"));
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
                reference["evidence"] = evidence("blocked", Some("TASK_RECORD_MISMATCH"));
                self.task_blocker("TASK_RECORD_MISMATCH", plan_id, task_id);
                self.tasks.push(reference);
                return;
            }
            Err(error) => {
                reference["record_status"] = json!("unavailable");
                reference["error_code"] = json!(error.code());
                reference["evidence"] = evidence("blocked", Some("TASK_RECORD_UNAVAILABLE"));
                self.task_blocker("TASK_RECORD_UNAVAILABLE", plan_id, task_id);
                self.tasks.push(reference);
                return;
            }
        };
        reference["record_status"] = json!("available");
        reference["task_status"] = json!(task.status);
        reference["pending_steps_count"] = json!(task.pending_steps.len());
        if required && task.status != TaskStatus::Completed {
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
        if required && !task.pending_steps.is_empty() {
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
            Some(_) if required => {
                self.task_blocker("VERIFICATION_REFERENCE_INVALID", plan_id, task_id)
            }
            None if required => {
                self.task_blocker("VERIFICATION_REFERENCE_MISSING", plan_id, task_id)
            }
            _ => {}
        }
        reference["evidence"] = self.task_evidence(plan_id, &task, required);
        self.tasks.push(reference);
    }

    /// 任务最新一条验收记录在当前快照上还成不成立。结构上已报的问题只标 `blocked`，不重复报阻塞。
    fn task_evidence(
        &mut self,
        plan_id: &str,
        task: &crate::harness::TaskSession,
        required: bool,
    ) -> Value {
        if task.status != TaskStatus::Completed {
            return evidence(
                "blocked",
                Some(if task.status == TaskStatus::CompletedUnverified {
                    "TASK_COMPLETED_UNVERIFIED"
                } else {
                    "TASK_NOT_COMPLETED"
                }),
            );
        }
        if !task.pending_steps.is_empty() {
            return evidence("blocked", Some("TASK_PENDING_STEPS"));
        }
        let id = match task.latest_verification_id.as_deref() {
            None => return evidence("not_run", Some("VERIFICATION_REFERENCE_MISSING")),
            Some(id) if !valid_record_id(id) => {
                return evidence("blocked", Some("VERIFICATION_REFERENCE_INVALID"))
            }
            Some(id) => id,
        };
        let records = match self.records(&task.id) {
            Ok(records) => records,
            Err(code) => {
                if required {
                    self.evidence_task_blocker(code, plan_id, &task.id);
                }
                return evidence("unknown", Some(code));
            }
        };
        let Some(record) = records.iter().find(|record| record.id == id) else {
            if required {
                self.evidence_task_blocker("VERIFICATION_RECORD_NOT_FOUND", plan_id, &task.id);
            }
            return evidence("blocked", Some("VERIFICATION_RECORD_NOT_FOUND"));
        };
        match self.harness.record_freshness(record, &self.current) {
            Ok(()) => {
                let evidence = self.fresh_evidence(record);
                if required && evidence["status"] != "pass" {
                    self.evidence_task_blocker("SNAPSHOT_INCOMPLETE", plan_id, &task.id);
                }
                evidence
            }
            Err(code) => {
                if required {
                    self.evidence_task_blocker(code, plan_id, &task.id);
                }
                record_evidence("fail", Some(code), record)
            }
        }
    }

    /// 对当前快照有效的记录：快照扫全了才是 `pass`，否则说不准，报 `unknown`。
    fn fresh_evidence(&self, record: &VerificationRecord) -> Value {
        if self.unreadable.is_empty() {
            record_evidence("pass", None, record)
        } else {
            record_evidence("unknown", Some("SNAPSHOT_INCOMPLETE"), record)
        }
    }

    fn evidence_task_blocker(&mut self, code: &str, plan_id: &str, task_id: &str) {
        self.evidence_blockers.push(json!({
            "code": code, "kind": "task", "id": task_id, "plan_id": plan_id
        }));
    }

    /// 一个任务的全部已接受验收记录，每次评估最多读一次。
    fn records(&mut self, task_id: &str) -> Result<Vec<VerificationRecord>, &'static str> {
        if let Some(cached) = self.records.get(task_id) {
            return cached.clone();
        }
        let loaded = self.load_records(task_id);
        self.records.insert(task_id.to_string(), loaded.clone());
        loaded
    }

    fn load_records(&self, task_id: &str) -> Result<Vec<VerificationRecord>, &'static str> {
        if !valid_record_id(task_id) {
            return Err("TASK_REFERENCE_INVALID");
        }
        match self.harness.task(task_id) {
            Ok(task) if task.id == task_id && task.workspace_id == self.harness.workspace_id() => {}
            Ok(_) => return Err("TASK_RECORD_MISMATCH"),
            Err(_) => return Err("TASK_RECORD_UNAVAILABLE"),
        }
        self.harness
            .task_verification_records(task_id)
            .map_err(|error| error.code())
    }
}

fn evidence(status: &str, code: Option<&str>) -> Value {
    let mut value = json!({"status": status});
    if let Some(code) = code {
        value["code"] = json!(code);
    }
    value
}

fn record_evidence(status: &str, code: Option<&str>, record: &VerificationRecord) -> Value {
    let mut value = evidence(status, code);
    value["verification_id"] = json!(record.id);
    value["task_id"] = json!(record.task_id);
    value["command"] = json!(record.command);
    value["exit_code"] = json!(record.exit_code);
    value["session_id"] = json!(record.session_id);
    value["recorded_at"] = json!(record.created_at);
    value["changed_during_run"] = json!(record.changed_during_run);
    value
}

/// 人工验收在哪一步，以及提请时的摘要和证据放到现在还成不成立。不查 grant：MCP 读不到授权存储，
/// 授权只在本机 accept 时复核。
fn acceptance_view(
    state: &PlanningState,
    target: CompletionTarget<'_>,
    verdict: &str,
) -> (Value, bool) {
    let (archived, awaiting, request, acceptance, rejected) = match target {
        CompletionTarget::Goal(goal) => (
            goal.status == GoalStatus::Archived,
            goal.status == GoalStatus::AwaitingAcceptance,
            goal.review_request.as_ref(),
            goal.acceptance.as_ref(),
            goal.last_rejection.is_some(),
        ),
        CompletionTarget::Plan(plan) => (
            plan.status == PlanStatus::Archived,
            plan.status == PlanStatus::AwaitingAcceptance,
            plan.review_request.as_ref(),
            plan.acceptance.as_ref(),
            plan.last_rejection.is_some(),
        ),
    };
    if archived {
        if let Some(acceptance) = acceptance {
            let formal = acceptance.requirements_digest == requirements_digest(state, target);
            return (
                json!({
                    "state": "accepted",
                    "accepted": acceptance,
                    "review_request": acceptance.review_request,
                    "current": null
                }),
                formal,
            );
        }
    }
    let state_name = if awaiting {
        "awaiting_human"
    } else if rejected && request.is_none() {
        "rejected"
    } else {
        "not_requested"
    };
    let current = match request {
        Some(request) => {
            let digest_matches = request.requirements_digest == requirements_digest(state, target);
            let evidence_matches =
                request.gate == ReviewGate::LegacyNotDeclared || verdict == "evidence_satisfied";
            let mut codes = Vec::new();
            if !digest_matches {
                codes.push("REVIEW_REQUIREMENTS_CHANGED");
            }
            if !evidence_matches {
                codes.push("REVIEW_EVIDENCE_STALE");
            }
            json!({
                "digest_matches": digest_matches,
                "evidence_matches": evidence_matches,
                "codes": codes
            })
        }
        None if awaiting && !graph_links(state, &target).is_empty() => json!({
            "digest_matches": false,
            "evidence_matches": false,
            "codes": ["REVIEW_REQUEST_STALE"]
        }),
        None => Value::Null,
    };
    (
        json!({"state": state_name, "review_request": request, "current": current}),
        false,
    )
}

fn evidence_gaps(assessment: &Assessment<'_>) -> Vec<&'static str> {
    let checks = assessment
        .requirements
        .iter()
        .any(|requirement| requirement["kind"] == "check");
    let mut gaps = Vec::new();
    if !checks {
        gaps.push("required_checks_not_declared");
    }
    let declared = |kind: &str| {
        assessment
            .requirements
            .iter()
            .any(|requirement| requirement["kind"] == kind)
    };
    if assessment.requirements.iter().any(|requirement| {
        requirement["kind"] == "waiver" && requirement["approval_status"] != "approved"
    }) {
        gaps.push("waivers_not_approved");
    }
    if declared("review") {
        gaps.push("review_not_assessed");
    }
    gaps
}

pub(crate) fn valid_record_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

#[cfg(test)]
mod tests;

/// 产物路径的一段只能是本平台上的一个普通文件名。盘符、反斜杠、`.`/`..` 和空段都不算：
/// 在 Windows 上中间一段 `C:` 会让 `PathBuf::push` 换掉整条路径，跑到工作区外。
fn plain_segment(part: &str) -> bool {
    !part.is_empty()
        && !part.contains([':', '\\'])
        && matches!(
            Path::new(part).components().collect::<Vec<_>>()[..],
            [Component::Normal(normal)] if normal == part
        )
}
