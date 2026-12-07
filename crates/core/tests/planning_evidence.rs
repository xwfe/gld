//! completion 在当前快照上核对真实命令证据（RFC-0017 D20-A1.3）。
//!
//! 全走 `call_tool`：命令、验收、关联、completion 都是客户端那条路。

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use gld_core::planning::{PlanStepStatus, PlanningService};
use gld_core::tools::{call_tool, ToolContext};
use serde_json::{json, Value};

/// 一定退出 0、会真起一个子进程（有 session_id）的命令。
const PASSING: &str = "git --version";

struct Fixture {
    ctx: ToolContext,
    workspace: PathBuf,
    plan_id: String,
    _temp: tempfile::TempDir,
}

fn fixture() -> Fixture {
    common::isolate_data_home();
    let temp = tempfile::tempdir().expect("tempdir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("workspace");
    fs::write(workspace.join("README.md"), "初始内容\n").expect("file");
    let ctx = ToolContext::for_test(workspace.clone(), temp.path().join("harness")).expect("ctx");
    let service = PlanningService::new(&workspace);
    let goal = service
        .create_goal("Goal", "Ship", vec!["Done".into()], Vec::new())
        .expect("goal");
    let plan = service
        .create_plan(Some(goal.id.clone()), "Plan", "Build", vec!["Step".into()])
        .expect("plan");
    let criteria = goal.success_criteria.iter().map(|c| c.id.clone()).collect();
    service
        .update_goal(&goal.id, None, None, None, None, Some(criteria), None)
        .expect("criteria");
    service
        .update_plan(
            &plan.id,
            None,
            vec![(plan.steps[0].id.clone(), PlanStepStatus::Completed, None)],
            None,
        )
        .expect("steps");
    Fixture {
        ctx,
        workspace,
        plan_id: plan.id,
        _temp: temp,
    }
}

fn git_fixture() -> Fixture {
    let fx = fixture();
    for args in [
        &["init", "-q"][..],
        &["config", "user.email", "test@example.com"],
        &["config", "user.name", "test"],
        &["config", "commit.gpgsign", "false"],
        &["add", "README.md"],
        &["commit", "-q", "-m", "init"],
    ] {
        git(&fx.workspace, args);
    }
    fx
}

fn git(workspace: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(workspace)
        .args(args)
        .output()
        .expect("git");
    assert!(output.status.success(), "git {args:?}：{output:?}");
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn exec(ctx: &ToolContext, cmd: &str) -> Value {
    call_tool(
        ctx,
        "exec_command",
        &json!({"cmd": cmd, "yield_time_ms": common::UNTIL_EXIT_MS}),
    )
}

fn session_id(output: &Value) -> String {
    output["session_id"]
        .as_str()
        .unwrap_or_else(|| panic!("没有 session_id：{output}"))
        .to_string()
}

fn start_task(ctx: &ToolContext) -> String {
    let started = call_tool(
        ctx,
        "task_manage",
        &json!({"action": "start", "objective": "验收"}),
    );
    assert_eq!(started["ok"], true, "{started}");
    started["task"]["id"].as_str().expect("task id").to_string()
}

fn finish(ctx: &ToolContext, task_id: &str, evidence: &[&str]) -> Value {
    call_tool(
        ctx,
        "task_manage",
        &json!({"action": "finish", "task_id": task_id, "evidence_session_ids": evidence}),
    )
}

fn planning(fx: &Fixture, args: Value) -> Value {
    let output = call_tool(&fx.ctx, "planning_manage", &args);
    assert_eq!(output["ok"], true, "{output}");
    output
}

fn link_task(fx: &Fixture, task_id: &str) {
    planning(
        fx,
        json!({"action": "link_task", "plan_id": fx.plan_id, "task_id": task_id}),
    );
}

fn completion(fx: &Fixture) -> Value {
    planning(fx, json!({"action": "completion", "plan_id": fx.plan_id}))["completion"].clone()
}

fn task_evidence(report: &Value) -> &Value {
    &report["tasks"][0]["evidence"]
}

/// 在当前内容上跑通过的命令收尾任务，并把任务关联到 Plan。
fn verified_task(fx: &Fixture) -> String {
    let task_id = start_task(&fx.ctx);
    let passed = session_id(&exec(&fx.ctx, PASSING));
    let done = finish(&fx.ctx, &task_id, &[&passed]);
    assert_eq!(done["task"]["status"], "completed", "{done}");
    link_task(fx, &task_id);
    task_id
}

#[test]
fn real_command_evidence_passes_until_the_workspace_changes() {
    let fx = fixture();
    verified_task(&fx);
    let report = completion(&fx);
    assert_eq!(report["blockers"], json!([]), "{report}");
    assert_eq!(task_evidence(&report)["status"], "pass", "{report}");
    assert_eq!(task_evidence(&report)["command"], PASSING);
    assert_eq!(task_evidence(&report)["exit_code"], 0);

    fs::write(fx.workspace.join("README.md"), "之后又改了\n").expect("edit");
    let report = completion(&fx);
    assert_eq!(report["assessment"], "evidence_blocked", "{report}");
    assert_eq!(task_evidence(&report)["status"], "fail");
    assert_eq!(task_evidence(&report)["code"], "EVIDENCE_STALE");
}

#[test]
fn a_commit_without_content_changes_keeps_task_evidence() {
    let fx = git_fixture();
    verified_task(&fx);
    git(
        &fx.workspace,
        &["commit", "-q", "--allow-empty", "-m", "later"],
    );
    let report = completion(&fx);
    assert_eq!(task_evidence(&report)["status"], "pass", "{report}");
    assert_eq!(report["blockers"], json!([]));
}

#[test]
fn branch_changes_and_head_rollbacks_make_task_evidence_stale() {
    let fx = git_fixture();
    let task_id = start_task(&fx.ctx);
    let patched = call_tool(
        &fx.ctx,
        "apply_patch",
        &json!({"patch": "--- a/README.md\n+++ b/README.md\n@@\n-初始内容\n+改过\n"}),
    );
    assert_eq!(patched["ok"], true, "{patched}");
    assert_eq!(exec(&fx.ctx, "git add README.md")["command_ok"], true);
    assert_eq!(exec(&fx.ctx, "git commit -q -m edit")["command_ok"], true);
    let passed = session_id(&exec(&fx.ctx, PASSING));
    let done = finish(&fx.ctx, &task_id, &[&passed]);
    assert_eq!(done["task"]["status"], "completed", "{done}");
    link_task(&fx, &task_id);
    assert_eq!(task_evidence(&completion(&fx))["status"], "pass");

    let branch = git(&fx.workspace, &["rev-parse", "--abbrev-ref", "HEAD"]);
    git(&fx.workspace, &["checkout", "-q", "-b", "other"]);
    let report = completion(&fx);
    assert_eq!(task_evidence(&report)["code"], "EVIDENCE_STALE", "{report}");

    git(&fx.workspace, &["checkout", "-q", &branch]);
    assert_eq!(task_evidence(&completion(&fx))["status"], "pass");
    git(&fx.workspace, &["reset", "-q", "--soft", "HEAD~1"]);
    let report = completion(&fx);
    assert_eq!(task_evidence(&report)["code"], "EVIDENCE_STALE", "{report}");
}
