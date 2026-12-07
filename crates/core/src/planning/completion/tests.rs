use std::fs;

use crate::harness::{HarnessStore, TaskSession};
use crate::planning::{
    PlanningLink, PlanningLinkKind, PlanningLinkStatus, PlanningLinkTarget, PlanningService,
    PLANNING_RELATIVE_PATH,
};

use super::*;

struct Fixture {
    workspace: tempfile::TempDir,
    _storage: tempfile::TempDir,
    harness: Harness,
    state: PlanningState,
}

impl Fixture {
    fn new() -> Self {
        let workspace = tempfile::tempdir().unwrap();
        let storage = tempfile::tempdir().unwrap();
        let service = PlanningService::new(workspace.path());
        let goal = service
            .create_goal(
                "Goal",
                "Deliver a change",
                vec!["Verified result".into()],
                Vec::new(),
            )
            .unwrap();
        service
            .create_plan(
                Some(goal.id),
                "Plan",
                "Implement",
                vec!["Check the change".into()],
            )
            .unwrap();
        let harness = Harness::new(workspace.path().into(), storage.path().into()).unwrap();
        Self {
            workspace,
            _storage: storage,
            harness,
            state: service.state().unwrap(),
        }
    }

    fn report(&self) -> Value {
        completion_report(
            &self.state,
            CompletionTarget::Goal(&self.state.goals[0]),
            &self.harness,
        )
    }

    fn task(&self) -> TaskSession {
        self.harness.start_task("Task record fixture").unwrap()
    }

    fn save_task(&self, task: &TaskSession) {
        HarnessStore::new(self.harness.store_root().into())
            .unwrap()
            .save_task(task)
            .unwrap();
    }

    fn complete_structure(&mut self) -> TaskSession {
        self.state.goals[0].success_criteria[0].completed = true;
        self.state.plans[0].steps[0].status = PlanStepStatus::Completed;
        let mut task = self.task();
        task.status = TaskStatus::Completed;
        task.latest_verification_id = Some("a".repeat(32));
        self.save_task(&task);
        let plan_id = self.state.plans[0].id.clone();
        self.state.links.push(task_link(&plan_id, &task.id));
        task
    }
}

fn task_link(plan_id: &str, task_id: &str) -> PlanningLink {
    PlanningLink {
        id: uuid::Uuid::new_v4().simple().to_string(),
        kind: PlanningLinkKind::Task,
        target: PlanningLinkTarget {
            plan_id: Some(plan_id.to_string()),
            goal_id: None,
            criterion_id: None,
        },
        required: Some(true),
        task_id: Some(task_id.to_string()),
        title: None,
        command: None,
        path: None,
        requirement_id: None,
        reason: None,
        source: json!({"kind": "test"}),
        plan_revision: None,
        status: PlanningLinkStatus::Declared,
        created_at: "1".into(),
        revoked_at: None,
        revoked_source: None,
    }
}

fn codes(report: &Value) -> Vec<&str> {
    report["blockers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|blocker| blocker["code"].as_str().unwrap())
        .collect()
}

#[test]
fn completion_requires_explicit_links_and_does_not_use_the_last_execution() {
    let mut f = Fixture::new();
    let task = f.task();
    f.state.execution.task_id = Some(task.id);
    f.state.execution.state = "completed".into();
    f.state.execution.verification = vec!["true exited 0".into()];
    let report = f.report();
    assert_eq!(report["assessment"], "structure_blocked");
    assert!(codes(&report).contains(&"GOAL_CRITERION_UNMET"));
    assert!(codes(&report).contains(&"PLAN_STEP_UNFINISHED"));
    assert!(codes(&report).contains(&"PLAN_TASK_LINKS_MISSING"));
    assert_eq!(report["tasks"], json!([]));
    assert_eq!(
        report["evidence_assessment"]["verification_refs"],
        json!([])
    );
    assert_eq!(report["planning_revision"], f.state.revision);

    f.state.goals[0].success_criteria.clear();
    f.state.goals[0].plan_ids.clear();
    let report = f.report();
    assert!(codes(&report).contains(&"GOAL_CRITERIA_MISSING"));
    assert!(codes(&report).contains(&"GOAL_PLAN_LINKS_MISSING"));
    assert_eq!(report["plans"], json!([]));
}

#[test]
fn completion_respects_the_explicit_goal_plan_graph() {
    let mut f = Fixture::new();
    let plan_id = f.state.plans[0].id.clone();
    f.state.goals[0].plan_ids = vec![plan_id.clone(), plan_id, "missing-plan".into()];
    f.state.plans[0].goal_id = Some("another-goal".into());
    let report = f.report();
    assert!(codes(&report).contains(&"PLAN_GOAL_MISMATCH"));
    assert!(codes(&report).contains(&"DUPLICATE_PLAN_REFERENCE"));
    assert!(codes(&report).contains(&"LINKED_PLAN_NOT_FOUND"));
    assert_eq!(report["plans"], json!([]));
    assert_eq!(report["tasks"], json!([]));
}

#[test]
fn completion_does_not_turn_recorded_success_into_current_evidence() {
    let mut f = Fixture::new();
    let task = f.complete_structure();
    // 这只是记录引用：没有声明检查要求、审查或产物，也没有核对现在的工作区。
    fs::write(
        f.workspace.path().join("after-verification.txt"),
        "changed later",
    )
    .unwrap();
    let state_path = f.workspace.path().join(PLANNING_RELATIVE_PATH);
    let before = fs::read(&state_path).unwrap();
    let task_before = serde_json::to_value(f.harness.task(&task.id).unwrap()).unwrap();
    let report = f.report();
    assert_eq!(report["assessment"], "evidence_not_assessed");
    assert_eq!(report["evaluation_only"], true);
    assert_eq!(report["state_changed"], false);
    assert_eq!(
        report["evaluation_scope"],
        "planning_structure_and_record_references"
    );
    assert_eq!(report["blockers"], json!([]));
    assert_eq!(report["evidence_assessment"]["status"], "not_assessed");
    assert!(report["evidence_assessment"]["gaps"]
        .as_array()
        .unwrap()
        .contains(&json!("current_snapshot_not_checked")));
    assert!(report["evidence_assessment"]["gaps"]
        .as_array()
        .unwrap()
        .contains(&json!("required_checks_not_declared")));
    assert_eq!(
        report["evidence_assessment"]["verification_refs"][0]["verification_id"],
        "a".repeat(32)
    );
    assert_eq!(
        report["evidence_assessment"]["verification_refs"][0]["source"],
        "task.latest_verification_id"
    );
    assert_eq!(fs::read(&state_path).unwrap(), before);
    assert_eq!(
        serde_json::to_value(f.harness.task(&task.id).unwrap()).unwrap(),
        task_before
    );
}

#[test]
fn completion_keeps_unfinished_steps_and_unverified_tasks_visible() {
    let mut f = Fixture::new();
    let mut task = f.complete_structure();
    task.status = TaskStatus::CompletedUnverified;
    task.pending_steps = vec!["still needed".into()];
    task.latest_verification_id = None;
    f.save_task(&task);
    for status in [
        PlanStepStatus::Pending,
        PlanStepStatus::InProgress,
        PlanStepStatus::Blocked,
        PlanStepStatus::Skipped,
    ] {
        f.state.plans[0].steps[0].status = status;
        let report = f.report();
        assert_eq!(report["assessment"], "structure_blocked");
        assert!(codes(&report).contains(&"TASK_COMPLETED_UNVERIFIED"));
        assert!(codes(&report).contains(&"TASK_PENDING_STEPS"));
        assert!(codes(&report).contains(&"VERIFICATION_REFERENCE_MISSING"));
        assert!(
            codes(&report).contains(&if status == PlanStepStatus::Skipped {
                "PLAN_STEP_SKIPPED_WITHOUT_WAIVER"
            } else {
                "PLAN_STEP_UNFINISHED"
            })
        );
    }
    f.state.plans[0].steps.clear();
    assert!(codes(&f.report()).contains(&"PLAN_STEPS_MISSING"));
}

#[test]
fn completion_rejects_path_references_and_mismatched_task_records() {
    let mut f = Fixture::new();
    let mut task = f.complete_structure();
    task.workspace_id = "foreign-workspace".into();
    task.objective = "private-task-marker".into();
    // 放在当前项目文件位置但内容声称属于别处：必须先核对身份再取字段。
    let task_path = f
        .harness
        .store_root()
        .join("workspaces")
        .join(f.harness.workspace_id())
        .join("tasks")
        .join(format!("{}.json", task.id));
    fs::write(&task_path, serde_json::to_vec(&task).unwrap()).unwrap();
    let plan_id = f.state.plans[0].id.clone();
    for task_id in ["../outside".to_string(), "b".repeat(32), task.id.clone()] {
        f.state.links.push(task_link(&plan_id, &task_id));
    }
    let report = f.report();
    for code in [
        "TASK_RECORD_MISMATCH",
        "TASK_REFERENCE_INVALID",
        "TASK_RECORD_UNAVAILABLE",
        "DUPLICATE_TASK_REFERENCE",
    ] {
        assert!(codes(&report).contains(&code), "{report}");
    }
    assert!(!report.to_string().contains("private-task-marker"));
    assert!(!report
        .to_string()
        .contains(&f.harness.store_root().display().to_string()));
    assert_eq!(
        report["evidence_assessment"]["verification_refs"],
        json!([])
    );
    fs::write(task_path, "not json").unwrap();
    assert!(codes(&f.report()).contains(&"TASK_RECORD_UNAVAILABLE"));
}

#[test]
fn completion_bounds_task_record_reads() {
    let mut f = Fixture::new();
    let plan_id = f.state.plans[0].id.clone();
    for id in 0..101 {
        f.state
            .links
            .push(task_link(&plan_id, &format!("{id:032x}")));
    }
    let report = f.report();
    assert_eq!(report["tasks"].as_array().unwrap().len(), 100);
    assert!(codes(&report).contains(&"TASK_REFERENCE_LIMIT_REACHED"));
}

#[test]
fn optional_task_links_do_not_block_completion() {
    let mut f = Fixture::new();
    f.complete_structure();
    let plan_id = f.state.plans[0].id.clone();
    let optional = f.task();
    let mut link = task_link(&plan_id, &optional.id);
    link.required = Some(false);
    f.state.links.push(link);
    let report = f.report();
    for code in [
        "TASK_NOT_COMPLETED",
        "TASK_PENDING_STEPS",
        "VERIFICATION_REFERENCE_MISSING",
    ] {
        assert!(!codes(&report).contains(&code), "{code}: {report}");
    }
    let entry = report["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|task| task["task_id"] == optional.id)
        .unwrap();
    assert_eq!(entry["required"], false);
    assert_eq!(entry["task_status"], json!(optional.status));
}

#[test]
fn waivers_for_revoked_requirements_are_blocked() {
    let mut f = Fixture::new();
    let plan_id = f.state.plans[0].id.clone();
    let mut check = task_link(&plan_id, "unused");
    check.kind = PlanningLinkKind::Check;
    check.task_id = None;
    check.title = Some("cargo test".into());
    check.status = PlanningLinkStatus::Revoked;
    let mut waiver = task_link(&plan_id, "unused");
    waiver.kind = PlanningLinkKind::Waiver;
    waiver.task_id = None;
    waiver.required = None;
    waiver.requirement_id = Some(check.id.clone());
    waiver.reason = Some("accepted risk".into());
    let waiver_id = waiver.id.clone();
    f.state.links.extend([check, waiver]);
    let report = f.report();
    assert!(
        report["blockers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|blocker| {
                blocker["code"] == "LINK_REQUIREMENT_NOT_FOUND" && blocker["id"] == waiver_id
            }),
        "{report}"
    );
    let entry = report["requirements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|requirement| requirement["link_id"] == waiver_id)
        .unwrap();
    assert_eq!(entry["requirement_status"], "revoked");
    assert_eq!(entry["approved"], false);
}
