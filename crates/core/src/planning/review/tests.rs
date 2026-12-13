use super::*;
use crate::planning::{
    GoalStatus, PlanStepStatus, PlanningLinkKind, PlanningLinkTarget, PlanningService,
    WaiverApproval,
};

fn state_with_links() -> (tempfile::TempDir, PlanningState) {
    let workspace = tempfile::tempdir().unwrap();
    let service = PlanningService::new(workspace.path());
    let goal = service
        .create_goal("Goal", "Ship", vec!["Done".into()], Vec::new())
        .unwrap();
    let plan = service
        .create_plan(Some(goal.id.clone()), "Plan", "Build", vec!["Step".into()])
        .unwrap();
    let target = PlanningLinkTarget {
        plan_id: Some(plan.id.clone()),
        goal_id: None,
        criterion_id: None,
    };
    let check = service
        .declare_requirement(
            PlanningLinkKind::Check,
            target.clone(),
            None,
            Some("Tests".into()),
            Some("cargo test".into()),
            None,
            None,
            None,
            json!({"authority": "mcp"}),
        )
        .unwrap();
    service
        .declare_requirement(
            PlanningLinkKind::Waiver,
            target,
            None,
            Some("Waive tests".into()),
            None,
            None,
            Some(check.id),
            Some("flaky on CI".into()),
            json!({"authority": "mcp"}),
        )
        .unwrap();
    let state = service.state().unwrap();
    (workspace, state)
}

fn goal_digest(state: &PlanningState) -> String {
    requirements_digest(state, CompletionTarget::Goal(&state.goals[0]))
}

fn plan_digest(state: &PlanningState) -> String {
    requirements_digest(state, CompletionTarget::Plan(&state.plans[0]))
}

#[test]
fn digest_is_stable_hex_and_differs_between_targets() {
    let (_dir, state) = state_with_links();
    let digest = goal_digest(&state);
    assert_eq!(digest.len(), 64);
    assert!(digest.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert_eq!(digest, goal_digest(&state.clone()));
    assert_ne!(digest, plan_digest(&state));
}

#[test]
fn goal_constraints_change_the_digest_in_order() {
    let (_dir, mut state) = state_with_links();
    let original_goal = goal_digest(&state);
    let original_plan = plan_digest(&state);
    state.goals[0].constraints = vec!["No new dependencies".into(), "Keep API stable".into()];
    let with_constraints = goal_digest(&state);
    assert_ne!(with_constraints, original_goal);
    state.goals[0].constraints.reverse();
    assert_ne!(goal_digest(&state), with_constraints);
    assert_eq!(plan_digest(&state), original_plan);
}

#[test]
fn digest_ignores_ledger_review_status_revision_and_waiver_approval() {
    let (_dir, state) = state_with_links();
    let goal = goal_digest(&state);
    let plan = plan_digest(&state);
    let mut changed = state.clone();
    changed.revision += 9;
    changed.execution.last_tool = Some("exec".into());
    changed.execution.changed_files.push("README.md".into());
    changed.goals[0].status = GoalStatus::AwaitingAcceptance;
    changed.goals[0].review_summary = Some("ready".into());
    changed.goals[0].review_feedback = Some("again".into());
    changed.goals[0].review_requested_at = Some("9".into());
    changed.goals[0].updated_at = "9".into();
    changed.plans[0].revision += 3;
    changed.plans[0].updated_at = "9".into();
    let waiver = changed
        .links
        .iter_mut()
        .find(|link| link.kind == PlanningLinkKind::Waiver)
        .unwrap();
    waiver.approval = Some(WaiverApproval {
        source: json!({"authority": "operator"}),
        approved_at: "9".into(),
        requirements_digest: plan.clone(),
    });
    assert_eq!(goal_digest(&changed), goal);
    assert_eq!(plan_digest(&changed), plan);
}

#[test]
fn digest_changes_with_steps_links_criteria_and_plan_membership() {
    let (_dir, state) = state_with_links();
    let goal = goal_digest(&state);
    let plan = plan_digest(&state);

    let mut step = state.clone();
    step.plans[0].steps[0].status = PlanStepStatus::Completed;
    assert_ne!(plan_digest(&step), plan, "step status");
    assert_ne!(goal_digest(&step), goal, "step status through the goal");

    let mut revoked = state.clone();
    revoked.links[0].status = PlanningLinkStatus::Revoked;
    assert_ne!(plan_digest(&revoked), plan, "revoked link");

    let mut declared = state.clone();
    let mut extra = declared.links[0].clone();
    extra.id = "zzzz".into();
    extra.command = Some("cargo clippy".into());
    declared.links.push(extra);
    assert_ne!(plan_digest(&declared), plan, "new link");

    let mut criterion = state.clone();
    criterion.goals[0].success_criteria[0].text = "Done twice".into();
    assert_ne!(goal_digest(&criterion), goal, "criterion text");

    let mut membership = state.clone();
    membership.goals[0].plan_ids.clear();
    assert_ne!(goal_digest(&membership), goal, "plan_ids");
}
