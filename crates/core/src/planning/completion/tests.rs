use std::fs;

use std::path::{Path, PathBuf};

use crate::harness::model::VerificationRecord;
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

    fn record(&self, task_id: &str) -> VerificationRecord {
        let (position, _) = self.harness.current_position();
        VerificationRecord {
            id: uuid::Uuid::new_v4().simple().to_string(),
            task_id: task_id.to_string(),
            command: "git --version".into(),
            category: "command".into(),
            exit_code: Some(0),
            passed: true,
            change_id: None,
            session_id: Some("session".into()),
            fingerprint: position.fingerprint,
            branch: position.branch,
            head: position.head,
            changed_during_run: Vec::new(),
            created_at: "1".into(),
        }
    }

    /// 结构全部满足，且关联任务带一条真实写进事件日志的验收记录。
    fn verified_task(&mut self, edit: impl FnOnce(&mut VerificationRecord)) -> TaskSession {
        self.state.goals[0].success_criteria[0].completed = true;
        self.state.plans[0].steps[0].status = PlanStepStatus::Completed;
        let mut task = self.task();
        let mut record = self.record(&task.id);
        edit(&mut record);
        self.harness
            .record_event(
                &task.id,
                "verification_recorded",
                Some("task_manage"),
                json!({}),
                json!({"verification": record}),
            )
            .unwrap();
        task.status = TaskStatus::Completed;
        task.latest_verification_id = Some(record.id);
        self.save_task(&task);
        let plan_id = self.state.plans[0].id.clone();
        self.state.links.push(task_link(&plan_id, &task.id));
        task
    }

    fn event_count(&self, task_id: &str) -> usize {
        self.harness
            .list_events(task_id, 0, usize::MAX)
            .unwrap()
            .into_items()
            .len()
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
        approval: None,
    }
}

fn task_evidence<'a>(report: &'a Value, task_id: &str) -> &'a Value {
    &report["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|task| task["task_id"] == task_id)
        .unwrap_or_else(|| panic!("no task {task_id}: {report}"))["evidence"]
}

fn find_file(dir: &Path, name: &str) -> Option<PathBuf> {
    for entry in fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = find_file(&path, name) {
                return Some(found);
            }
        } else if path.file_name().is_some_and(|file| file == name) {
            return Some(path);
        }
    }
    None
}

fn requirement_link(plan_id: &str, kind: PlanningLinkKind) -> PlanningLink {
    let mut link = task_link(plan_id, "unused");
    link.kind = kind;
    link.task_id = None;
    link.title = Some("requirement".into());
    link
}

fn check_link(plan_id: &str, command: Option<&str>) -> PlanningLink {
    let mut link = requirement_link(plan_id, PlanningLinkKind::Check);
    link.command = command.map(str::to_string);
    link
}

fn requirement_evidence<'a>(report: &'a Value, link_id: &str) -> &'a Value {
    &report["requirements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|requirement| requirement["link_id"] == link_id)
        .unwrap_or_else(|| panic!("no requirement {link_id}: {report}"))["evidence"]
}

fn artifact_link(plan_id: &str, path: &str) -> PlanningLink {
    let mut link = requirement_link(plan_id, PlanningLinkKind::Artifact);
    link.path = Some(path.to_string());
    link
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
    // 任务只带一个验收指针，事件日志里没有这条记录：不能当证据。
    fs::write(
        f.workspace.path().join("after-verification.txt"),
        "changed later",
    )
    .unwrap();
    let state_path = f.workspace.path().join(PLANNING_RELATIVE_PATH);
    let before = fs::read(&state_path).unwrap();
    let task_before = serde_json::to_value(f.harness.task(&task.id).unwrap()).unwrap();
    let report = f.report();
    assert_eq!(report["assessment"], "evidence_blocked");
    assert_eq!(report["evaluation_only"], true);
    assert_eq!(report["state_changed"], false);
    assert_eq!(
        report["evaluation_scope"],
        "planning_structure_and_current_snapshot_evidence"
    );
    assert_eq!(codes(&report), ["VERIFICATION_RECORD_NOT_FOUND"]);
    assert_eq!(
        task_evidence(&report, &task.id),
        &json!({"status": "blocked", "code": "VERIFICATION_RECORD_NOT_FOUND"})
    );
    assert_eq!(report["evidence_assessment"]["status"], "blocked");
    assert_eq!(report["formal_completion"], false);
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

#[test]
fn task_evidence_passes_only_while_the_record_matches_the_current_snapshot() {
    let mut f = Fixture::new();
    let task = f.verified_task(|_| {});
    let report = f.report();
    assert_eq!(report["blockers"], json!([]), "{report}");
    assert_ne!(report["assessment"], "evidence_blocked");
    assert_eq!(
        report["snapshot"]["fingerprint"],
        f.harness.current_position().0.fingerprint
    );
    let evidence = task_evidence(&report, &task.id);
    assert_eq!(evidence["status"], "pass", "{report}");
    assert_eq!(evidence["command"], "git --version");
    assert_eq!(
        evidence["verification_id"],
        json!(task.latest_verification_id)
    );

    fs::write(f.workspace.path().join("after.txt"), "changed later").unwrap();
    let report = f.report();
    assert_eq!(report["assessment"], "evidence_blocked");
    assert_eq!(codes(&report), ["EVIDENCE_STALE"]);
    assert_eq!(task_evidence(&report, &task.id)["status"], "fail");
    assert_eq!(task_evidence(&report, &task.id)["code"], "EVIDENCE_STALE");
}

#[test]
fn task_evidence_rejects_empty_and_failed_records() {
    type Edit = fn(&mut VerificationRecord);
    let cases: [(Edit, &str); 3] = [
        (
            |record| record.command = String::new(),
            "EVIDENCE_COMMAND_EMPTY",
        ),
        (|record| record.passed = false, "EVIDENCE_FAILED"),
        (|record| record.exit_code = Some(2), "EVIDENCE_FAILED"),
    ];
    for (edit, code) in cases {
        let mut f = Fixture::new();
        let task = f.verified_task(edit);
        let report = f.report();
        assert_eq!(report["assessment"], "evidence_blocked", "{report}");
        assert_eq!(codes(&report), [code]);
        assert_eq!(task_evidence(&report, &task.id)["status"], "fail");
        assert_eq!(task_evidence(&report, &task.id)["code"], code);
    }
}

#[test]
fn task_evidence_is_unknown_when_the_event_log_is_unreadable() {
    let mut f = Fixture::new();
    let task = f.verified_task(|_| {});
    let log = find_file(f.harness.store_root(), &format!("{}.jsonl", task.id)).unwrap();
    let mut bytes = fs::read(&log).unwrap();
    bytes.extend_from_slice(b"not json\n");
    fs::write(&log, bytes).unwrap();
    let report = f.report();
    assert_eq!(report["assessment"], "evidence_blocked");
    assert_eq!(codes(&report), ["EVIDENCE_LOG_UNREADABLE"]);
    assert_eq!(
        task_evidence(&report, &task.id),
        &json!({"status": "unknown", "code": "EVIDENCE_LOG_UNREADABLE"})
    );
}

#[test]
fn optional_task_evidence_is_reported_without_blocking() {
    let mut f = Fixture::new();
    let task = f.verified_task(|record| record.passed = false);
    f.state.links.last_mut().unwrap().required = Some(false);
    let report = f.report();
    assert_eq!(task_evidence(&report, &task.id)["code"], "EVIDENCE_FAILED");
    assert!(!codes(&report).contains(&"EVIDENCE_FAILED"), "{report}");
    assert_ne!(report["assessment"], "evidence_blocked");
}

#[test]
fn completion_evidence_checks_do_not_write_state_or_task_records() {
    let mut f = Fixture::new();
    let task = f.verified_task(|_| {});
    PlanningService::new(f.workspace.path()).state().unwrap();
    let state_path = f.workspace.path().join(PLANNING_RELATIVE_PATH);
    let state_before = fs::read(&state_path).unwrap();
    let revision = f.state.revision;
    let ledger = serde_json::to_value(&f.state.execution).unwrap();
    let task_before = serde_json::to_value(f.harness.task(&task.id).unwrap()).unwrap();
    let events = f.event_count(&task.id);
    for _ in 0..2 {
        let report = f.report();
        assert_eq!(report["state_changed"], false);
        assert_eq!(report["planning_revision"], revision);
    }
    assert_eq!(fs::read(&state_path).unwrap(), state_before);
    let stored = PlanningService::new(f.workspace.path()).state().unwrap();
    assert_eq!(stored.revision, revision);
    assert_eq!(serde_json::to_value(&stored.execution).unwrap(), ledger);
    assert_eq!(
        serde_json::to_value(f.harness.task(&task.id).unwrap()).unwrap(),
        task_before
    );
    assert_eq!(f.event_count(&task.id), events);
}

#[test]
fn check_evidence_matches_command_text_against_linked_task_records() {
    let mut f = Fixture::new();
    f.verified_task(|_| {});
    let plan_id = f.state.plans[0].id.clone();
    let goal_id = f.state.goals[0].id.clone();
    let matching = check_link(&plan_id, Some("  git --version "));
    let mut on_goal = check_link(&plan_id, Some("git --version"));
    on_goal.target = PlanningLinkTarget {
        plan_id: None,
        goal_id: Some(goal_id),
        criterion_id: None,
    };
    let other = check_link(&plan_id, Some("cargo test"));
    let ids = [matching.id.clone(), on_goal.id.clone(), other.id.clone()];
    f.state.links.extend([matching, on_goal, other]);
    let report = f.report();
    for id in &ids[..2] {
        let evidence = requirement_evidence(&report, id);
        assert_eq!(evidence["status"], "pass", "{report}");
        assert_eq!(evidence["command"], "git --version");
    }
    assert_eq!(
        requirement_evidence(&report, &ids[2]),
        &json!({"status": "not_run", "code": "CHECK_NOT_RUN"})
    );
    assert_eq!(codes(&report), ["CHECK_NOT_RUN"]);
    assert_eq!(report["assessment"], "evidence_blocked");

    fs::write(f.workspace.path().join("after.txt"), "changed later").unwrap();
    let report = f.report();
    assert_eq!(requirement_evidence(&report, &ids[0])["status"], "fail");
    assert_eq!(
        requirement_evidence(&report, &ids[0])["code"],
        "EVIDENCE_STALE"
    );
}

#[test]
fn checks_without_commands_or_with_failed_records_do_not_pass() {
    let mut f = Fixture::new();
    f.verified_task(|record| record.passed = false);
    let plan_id = f.state.plans[0].id.clone();
    f.state.links.last_mut().unwrap().required = Some(false);
    let title_only = check_link(&plan_id, None);
    let failed = check_link(&plan_id, Some("git --version"));
    let mut optional = check_link(&plan_id, Some("cargo test"));
    optional.required = Some(false);
    let ids = [
        title_only.id.clone(),
        failed.id.clone(),
        optional.id.clone(),
    ];
    f.state.links.extend([title_only, failed, optional]);
    let report = f.report();
    assert_eq!(
        requirement_evidence(&report, &ids[0]),
        &json!({"status": "unknown", "code": "CHECK_COMMAND_UNDECLARED"})
    );
    assert_eq!(requirement_evidence(&report, &ids[1])["status"], "fail");
    assert_eq!(
        requirement_evidence(&report, &ids[1])["code"],
        "EVIDENCE_FAILED"
    );
    assert_eq!(
        requirement_evidence(&report, &ids[2])["code"],
        "CHECK_NOT_RUN"
    );
    assert_eq!(
        codes(&report),
        ["CHECK_COMMAND_UNDECLARED", "EVIDENCE_FAILED"],
        "{report}"
    );
}

#[test]
fn check_evidence_is_unknown_when_a_task_log_is_unreadable() {
    let mut f = Fixture::new();
    let task = f.verified_task(|_| {});
    let plan_id = f.state.plans[0].id.clone();
    let check = check_link(&plan_id, Some("git --version"));
    let id = check.id.clone();
    f.state.links.push(check);
    let log = find_file(f.harness.store_root(), &format!("{}.jsonl", task.id)).unwrap();
    let mut bytes = fs::read(&log).unwrap();
    bytes.extend_from_slice(b"not json\n");
    fs::write(&log, bytes).unwrap();
    assert_eq!(
        requirement_evidence(&f.report(), &id),
        &json!({"status": "unknown", "code": "EVIDENCE_LOG_UNREADABLE"})
    );
}

#[test]
fn artifact_evidence_requires_a_regular_file_in_the_workspace() {
    let mut f = Fixture::new();
    f.verified_task(|_| {});
    let plan_id = f.state.plans[0].id.clone();
    let root = f.workspace.path();
    fs::create_dir_all(root.join("dist/site")).unwrap();
    fs::write(root.join("dist/report.html"), "<html></html>").unwrap();
    let present = artifact_link(&plan_id, "dist/report.html");
    let missing = artifact_link(&plan_id, "dist/missing.html");
    let directory = artifact_link(&plan_id, "dist/site");
    let mut optional = artifact_link(&plan_id, "dist/optional.html");
    optional.required = Some(false);
    let ids = [
        present.id.clone(),
        missing.id.clone(),
        directory.id.clone(),
        optional.id.clone(),
    ];
    f.state
        .links
        .extend([present, missing, directory, optional]);
    let report = f.report();
    assert_eq!(requirement_evidence(&report, &ids[0])["status"], "pass");
    assert_eq!(
        requirement_evidence(&report, &ids[1]),
        &json!({"status": "fail", "code": "ARTIFACT_MISSING"})
    );
    assert_eq!(
        requirement_evidence(&report, &ids[2]),
        &json!({"status": "fail", "code": "ARTIFACT_NOT_FILE"})
    );
    assert_eq!(
        requirement_evidence(&report, &ids[3])["code"],
        "ARTIFACT_MISSING"
    );
    assert_eq!(
        codes(&report),
        ["ARTIFACT_MISSING", "ARTIFACT_NOT_FILE"],
        "{report}"
    );

    fs::remove_file(root.join("dist/report.html")).unwrap();
    assert_eq!(
        requirement_evidence(&f.report(), &ids[0])["code"],
        "ARTIFACT_MISSING"
    );
}

#[cfg(unix)]
#[test]
fn artifact_evidence_rejects_symlinks_out_of_the_workspace() {
    let mut f = Fixture::new();
    f.verified_task(|_| {});
    let plan_id = f.state.plans[0].id.clone();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("report.html"), "outside").unwrap();
    let root = f.workspace.path();
    std::os::unix::fs::symlink(outside.path().join("report.html"), root.join("report.html"))
        .unwrap();
    std::os::unix::fs::symlink(outside.path(), root.join("linked")).unwrap();
    fs::create_dir(root.join("inner")).unwrap();
    fs::write(root.join("inner/report.html"), "inside").unwrap();
    std::os::unix::fs::symlink(root.join("inner"), root.join("inner-link")).unwrap();
    // 工作区外存在与不存在的路径必须得到同一个结论，否则 completion 能用来探测工作区外的文件；
    // 链接不跟随，指回工作区内的也一样拒。
    let links = [
        "report.html",
        "linked/report.html",
        "linked/missing.html",
        "linked/missing/deeper.html",
        "inner-link/report.html",
    ]
    .map(|path| artifact_link(&plan_id, path));
    let ids = links.clone().map(|link| link.id);
    f.state.links.extend(links);
    let report = f.report();
    for id in &ids {
        assert_eq!(
            requirement_evidence(&report, id),
            &json!({"status": "fail", "code": "ARTIFACT_OUTSIDE_WORKSPACE"}),
            "{report}"
        );
    }
}

#[test]
fn artifact_evidence_rejects_paths_that_are_not_plain_relative_segments() {
    let mut f = Fixture::new();
    f.verified_task(|_| {});
    let plan_id = f.state.plans[0].id.clone();
    // state.json 可能被手改或来自旧版本；在 Windows 上中间一段 `C:` 会让 push 换掉整条路径，
    // 所以不管在哪个平台，带盘符、反斜杠、`.`/`..` 或空段的路径一律按工作区外处理。
    let links = [
        "a/C:/report.html",
        "C:report.html",
        "a\\..\\report.html",
        "/report.html",
        "../report.html",
        "a/./report.html",
        "a//report.html",
    ]
    .map(|path| artifact_link(&plan_id, path));
    let ids = links.clone().map(|link| link.id);
    f.state.links.extend(links);
    let report = f.report();
    for id in &ids {
        assert_eq!(
            requirement_evidence(&report, id),
            &json!({"status": "fail", "code": "ARTIFACT_OUTSIDE_WORKSPACE"}),
            "{report}"
        );
    }
}

#[test]
fn reviews_are_not_assessable_and_waivers_never_satisfy_them() {
    let mut f = Fixture::new();
    f.verified_task(|_| {});
    let plan_id = f.state.plans[0].id.clone();
    let review = requirement_link(&plan_id, PlanningLinkKind::Review);
    let mut optional = requirement_link(&plan_id, PlanningLinkKind::Review);
    optional.required = Some(false);
    let mut waiver = requirement_link(&plan_id, PlanningLinkKind::Waiver);
    waiver.title = None;
    waiver.required = None;
    waiver.requirement_id = Some(review.id.clone());
    waiver.reason = Some("accepted risk".into());
    let ids = [review.id.clone(), optional.id.clone(), waiver.id.clone()];
    f.state.links.extend([review, optional, waiver]);
    let report = f.report();
    for id in &ids[..2] {
        assert_eq!(
            requirement_evidence(&report, id),
            &json!({"status": "unknown", "code": "REVIEW_NOT_ASSESSABLE"})
        );
    }
    let waiver = report["requirements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["link_id"] == ids[2])
        .unwrap();
    assert_eq!(waiver["approved"], false);
    assert_eq!(codes(&report), ["REVIEW_NOT_ASSESSABLE"], "{report}");
    assert_eq!(report["assessment"], "evidence_blocked");
    assert_eq!(report["evidence_assessment"]["status"], "blocked");
    let gaps = report["evidence_assessment"]["gaps"].as_array().unwrap();
    assert!(gaps.contains(&json!("review_not_assessed")));
    assert!(gaps.contains(&json!("waivers_not_approved")));
}

#[test]
fn satisfied_evidence_is_still_not_formal_completion() {
    let mut f = Fixture::new();
    f.verified_task(|_| {});
    let report = f.report();
    assert_eq!(report["assessment"], "evidence_satisfied", "{report}");
    assert_eq!(report["evidence_assessment"]["status"], "satisfied");
    assert_eq!(report["formal_completion"], false);
    assert!(report["formal_completion_note"].is_string());
    assert_eq!(
        report["evidence_assessment"]["gaps"],
        json!(["required_checks_not_declared"])
    );
}
