//! completion 在当前快照上核对真实命令证据（RFC-0017 D20-A1.3）。
//!
//! 全走 `call_tool`：命令、验收、关联、completion 都是客户端那条路。

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use gld_core::harness::Harness;
use gld_core::planning::{PlanStatus, PlanStepStatus, PlanningMode, PlanningService};
use gld_core::tools::{call_tool, ToolContext};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// 一定退出 0、会真起一个子进程（有 session_id）的命令。
const PASSING: &str = "git --version";
/// 不在任何 Git 仓库里跑也一定退出 128 的命令。
const FAILING: &str = "git rev-parse --verify refs/heads/no-such-branch-for-gld-test";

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

fn declare_check(fx: &Fixture, command: &str) -> String {
    planning(
        fx,
        json!({"action": "declare_requirement", "kind": "check", "plan_id": fx.plan_id,
            "title": "check", "command": command}),
    )["link"]["id"]
        .as_str()
        .expect("link id")
        .to_string()
}

fn requirement_evidence<'a>(report: &'a Value, link_id: &str) -> &'a Value {
    &report["requirements"]
        .as_array()
        .expect("requirements")
        .iter()
        .find(|item| item["link_id"] == link_id)
        .unwrap_or_else(|| panic!("no requirement {link_id}: {report}"))["evidence"]
}

fn rejected_codes(output: &Value) -> Vec<String> {
    output["error"]["details"]["rejected"]
        .as_array()
        .unwrap_or_else(|| panic!("没有 rejected：{output}"))
        .iter()
        .map(|item| item["code"].as_str().unwrap_or_default().to_string())
        .collect()
}

#[cfg(unix)]
fn wait_until_finished(ctx: &ToolContext, session: &str) -> Value {
    for _ in 0..100 {
        let read = call_tool(
            ctx,
            "read_output",
            &json!({"output_ref": format!("session:{session}:stdout")}),
        );
        assert_eq!(read["ok"], true, "{read}");
        if read["running"] == false {
            return read;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!("命令 5 秒还没结束");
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

#[test]
fn a_rejected_nonzero_exit_is_not_check_evidence() {
    let fx = fixture();
    let task_id = start_task(&fx.ctx);
    let failed = session_id(&exec(&fx.ctx, FAILING));
    let rejected = finish(&fx.ctx, &task_id, &[&failed]);
    assert_eq!(rejected_codes(&rejected), ["EVIDENCE_FAILED"], "{rejected}");
    let passed = session_id(&exec(&fx.ctx, PASSING));
    assert_eq!(
        finish(&fx.ctx, &task_id, &[&passed])["task"]["status"],
        "completed"
    );
    link_task(&fx, &task_id);
    let failing_check = declare_check(&fx, FAILING);
    let passing_check = declare_check(&fx, PASSING);
    let unrun_check = declare_check(&fx, "cargo test --locked");

    let report = completion(&fx);
    assert_eq!(
        requirement_evidence(&report, &failing_check),
        &json!({"status": "not_run", "code": "CHECK_NOT_RUN"}),
        "{report}"
    );
    assert_eq!(
        requirement_evidence(&report, &passing_check)["status"],
        "pass"
    );
    assert_eq!(
        requirement_evidence(&report, &unrun_check)["code"],
        "CHECK_NOT_RUN"
    );
    assert_eq!(report["assessment"], "evidence_blocked");
}

/// 命令运行期间 gld 往工作区写过：finish 照旧拒收，completion 也不会把它当成通过。
#[cfg(unix)]
#[test]
fn a_command_with_writes_during_its_run_stays_rejected() {
    let fx = fixture();
    let task_id = start_task(&fx.ctx);
    let slow = "python3 -c \"import time; time.sleep(0.5)\"";
    let output = call_tool(
        &fx.ctx,
        "exec_command",
        &json!({"cmd": slow, "yield_time_ms": 0}),
    );
    let session = session_id(&output);
    let patched = call_tool(
        &fx.ctx,
        "apply_patch",
        &json!({"patch": "--- a/README.md\n+++ b/README.md\n@@\n-初始内容\n+改过\n"}),
    );
    assert_eq!(patched["ok"], true, "{patched}");
    wait_until_finished(&fx.ctx, &session);
    let rejected = finish(&fx.ctx, &task_id, &[&session]);
    assert_eq!(rejected_codes(&rejected), ["EVIDENCE_STALE"], "{rejected}");
    let passed = session_id(&exec(&fx.ctx, PASSING));
    assert_eq!(
        finish(&fx.ctx, &task_id, &[&passed])["task"]["status"],
        "completed"
    );
    link_task(&fx, &task_id);
    let check = declare_check(&fx, slow);

    let report = completion(&fx);
    assert_eq!(
        requirement_evidence(&report, &check)["code"],
        "CHECK_NOT_RUN",
        "{report}"
    );
}

/// 一个能通过的真实案例：命令真跑过、check 原文匹配、产物在工作区里。仍不是正式完成。
#[test]
fn real_evidence_satisfies_the_plan_without_formal_completion() {
    let fx = fixture();
    let task_id = start_task(&fx.ctx);
    let passed = session_id(&exec(&fx.ctx, PASSING));
    assert_eq!(
        finish(&fx.ctx, &task_id, &[&passed])["task"]["status"],
        "completed"
    );
    link_task(&fx, &task_id);
    let check = declare_check(&fx, PASSING);
    let artifact = planning(
        &fx,
        json!({"action": "declare_requirement", "kind": "artifact", "plan_id": fx.plan_id,
            "title": "readme", "path": "README.md"}),
    )["link"]["id"]
        .as_str()
        .expect("link id")
        .to_string();
    let state_path = fx.workspace.join(".gld/planning/state.json");
    let before = fs::read(&state_path).expect("state");

    let report = completion(&fx);
    assert_eq!(report["assessment"], "evidence_satisfied", "{report}");
    assert_eq!(report["evidence_assessment"]["status"], "satisfied");
    assert_eq!(report["formal_completion"], false);
    assert_eq!(report["blockers"], json!([]));
    assert_eq!(task_evidence(&report)["status"], "pass");
    assert_eq!(requirement_evidence(&report, &check)["status"], "pass");
    assert_eq!(requirement_evidence(&report, &artifact)["status"], "pass");
    assert_eq!(fs::read(&state_path).expect("state"), before);
}

/// 验收记录里的命令原文是脱敏过的；声明的 check 照写原命令也要能匹配上。
#[test]
fn a_check_matches_a_command_whose_record_was_redacted() {
    let fx = fixture();
    let command = "git -c user.password=abc123 --version";
    let task_id = start_task(&fx.ctx);
    let passed = session_id(&exec(&fx.ctx, command));
    assert_eq!(
        finish(&fx.ctx, &task_id, &[&passed])["task"]["status"],
        "completed"
    );
    link_task(&fx, &task_id);
    let check = declare_check(&fx, command);

    let report = completion(&fx);
    let evidence = requirement_evidence(&report, &check);
    assert_eq!(evidence["status"], "pass", "{report}");
    assert!(!evidence.to_string().contains("abc123"), "{evidence}");
}

const CHECK_SECRETS: [(&str, &str); 4] = [
    ("--token abc123secretvalue", "abc123secretvalue"),
    ("Authorization: Bearer abcdef123456", "abcdef123456"),
    ("PASSWORD=hunter2xyz", "hunter2xyz"),
    ("https://u:pw123@host/x", "pw123"),
];

#[test]
fn quoted_check_assignment_redacts_whitespace_in_the_value() {
    let fx = fixture();
    let command = r#"git -c "PASSWORD=fixture private tail" --version"#;
    let id = declare_check(&fx, command);
    let state = planning(&fx, json!({"action": "state", "plan_id": fx.plan_id}));
    let link = state["state"]["links"]
        .as_array()
        .unwrap()
        .iter()
        .find(|link| link["id"] == id)
        .unwrap();
    assert_eq!(link["command"], r#"git -c "PASSWORD=[REDACTED]" --version"#);
}

#[test]
fn combined_check_redaction_matches_verification_and_deduplicates() {
    let fx = fixture();
    let command = r#"git -c "example.value=Bearer --pwd fixturepass" --version"#;
    let task = start_task(&fx.ctx);
    let session = session_id(&exec(&fx.ctx, command));
    assert_eq!(
        finish(&fx.ctx, &task, &[&session])["task"]["status"],
        "completed"
    );
    link_task(&fx, &task);
    let id = declare_check(&fx, command);
    let duplicate = declare_check(&fx, command);
    let report = completion(&fx);
    assert_eq!(
        (
            duplicate.as_str(),
            requirement_evidence(&report, &id)["status"].as_str()
        ),
        (id.as_str(), Some("pass")),
        "{report}"
    );
}

#[cfg(unix)]
#[test]
fn nested_quoted_check_matches_verification_and_deduplicates() {
    let mut fx = fixture();
    fx.ctx.policy.allowed_commands.insert("sh".into());
    let command = r#"sh -c "TOKEN="fixturevalue" && true""#;
    let task = start_task(&fx.ctx);
    let session = session_id(&exec(&fx.ctx, command));
    assert_eq!(
        finish(&fx.ctx, &task, &[&session])["task"]["status"],
        "completed"
    );
    link_task(&fx, &task);
    let id = declare_check(&fx, command);
    let duplicate = declare_check(&fx, command);
    let report = completion(&fx);
    assert_eq!(
        (
            duplicate.as_str(),
            requirement_evidence(&report, &id)["status"].as_str()
        ),
        (id.as_str(), Some("pass")),
        "{report}"
    );
}

#[cfg(unix)]
#[test]
fn shell_scripts_with_different_commands_do_not_share_check_evidence() {
    let mut fx = fixture();
    fx.ctx.policy.allowed_commands.insert("sh".into());
    let passing = r#"sh -c "TOKEN=x && true""#;
    let not_run = r#"sh -c "TOKEN=x && false""#;
    let task = start_task(&fx.ctx);
    let session = session_id(&exec(&fx.ctx, passing));
    assert_eq!(
        finish(&fx.ctx, &task, &[&session])["task"]["status"],
        "completed"
    );
    link_task(&fx, &task);

    let passing_id = declare_check(&fx, passing);
    let not_run_id = declare_check(&fx, not_run);
    let report = completion(&fx);
    assert_eq!(
        requirement_evidence(&report, &passing_id)["status"],
        "pass",
        "{report}"
    );
    assert_ne!(passing_id, not_run_id, "{report}");
    assert_eq!(
        requirement_evidence(&report, &not_run_id),
        &json!({"status":"not_run", "code":"CHECK_NOT_RUN"})
    );
}

#[test]
#[cfg(unix)]
fn quote_segments_in_check_evidence_redact_the_entire_password() {
    let mut fx = fixture();
    fx.ctx.policy.allowed_commands.insert("sh".into());
    let commands = [
        r#"sh -c true ignored PASSWORD='a'"'"'b'"#,
        r#"sh -c true ignored 'PASSWORD=a'\''b'"#,
    ];
    let task = start_task(&fx.ctx);
    let sessions = commands.map(|command| session_id(&exec(&fx.ctx, command)));
    let done = finish(&fx.ctx, &task, &[&sessions[0], &sessions[1]]);
    assert_eq!(done["task"]["status"], "completed", "{done}");
    let events = fx
        .ctx
        .harness
        .list_events(&task, 0, usize::MAX)
        .unwrap()
        .into_items();
    let records = events
        .iter()
        .filter(|event| event.kind == "verification_recorded")
        .map(|event| {
            event.result_summary["verification"]["command"]
                .as_str()
                .unwrap()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        records,
        [
            "sh -c true ignored PASSWORD=[REDACTED]",
            "sh -c true ignored 'PASSWORD=[REDACTED]'",
        ]
    );
}

#[test]
fn check_declarations_store_and_return_redacted_commands_that_match_evidence() {
    let fx = fixture();
    let state_path = fx.workspace.join(".gld/planning/state.json");
    let plain_id = declare_check(&fx, PASSING);
    let task = start_task(&fx.ctx);
    let mut sessions = Vec::new();
    let mut checks = Vec::new();
    let long_command = format!(
        "git -c \"example.value=PASSWORD=x {}\" --version",
        "a".repeat(456)
    );
    assert_eq!(long_command.len(), 500);
    let commands = CHECK_SECRETS.map(|(argument, secret)| {
        (
            format!("git -c \"example.value={argument}\" --version"),
            secret,
        )
    });
    for (command, secret) in commands.into_iter().chain([(long_command, "PASSWORD=x")]) {
        sessions.push(session_id(&exec(&fx.ctx, &command)));
        let args = json!({"action": "declare_requirement", "kind": "check",
            "plan_id": fx.plan_id, "title": "check", "command": command});
        let declared = planning(&fx, args.clone());
        assert!(
            !declared.to_string().contains(secret),
            "declaration leaked {secret}"
        );
        assert!(declared["link"]["command"]
            .as_str()
            .unwrap()
            .contains("[REDACTED]"));
        let before = fs::read(&state_path).expect("state");
        assert_eq!(planning(&fx, args)["link"], declared["link"]);
        assert_eq!(fs::read(&state_path).expect("state"), before);
        checks.push((declared["link"]["id"].as_str().unwrap().to_string(), secret));
    }
    let sessions = sessions.iter().map(String::as_str).collect::<Vec<_>>();
    assert_eq!(
        finish(&fx.ctx, &task, &sessions)["task"]["status"],
        "completed"
    );
    link_task(&fx, &task);

    let stored = fs::read_to_string(&state_path).expect("state");
    let state = planning(&fx, json!({"action": "state", "plan_id": fx.plan_id}));
    let report = completion(&fx);
    for (id, secret) in checks {
        assert!(!stored.contains(secret), "state.json leaked {secret}");
        assert!(
            !state.to_string().contains(secret),
            "state response leaked {secret}"
        );
        assert!(
            !report.to_string().contains(secret),
            "completion leaked {secret}"
        );
        assert_eq!(
            requirement_evidence(&report, &id)["status"],
            "pass",
            "{report}"
        );
    }
    let stored_state: Value = serde_json::from_str(&stored).expect("state JSON");
    let plain = stored_state["links"]
        .as_array()
        .unwrap()
        .iter()
        .find(|link| link["id"] == plain_id)
        .unwrap();
    assert_eq!(
        serde_json::to_vec(&plain["command"]).unwrap(),
        b"\"git --version\""
    );
}

#[test]
fn legacy_check_commands_are_redacted_in_reads_and_rewritten_on_an_unrelated_write() {
    let fx = fixture();
    let path = fx.workspace.join(".gld/planning/state.json");
    for (argument, _) in CHECK_SECRETS {
        declare_check(&fx, &format!("echo {argument}"));
    }
    let mut legacy: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    // 模拟升级前的文件，包括已撤销的关联。
    for (link, (argument, _)) in legacy["links"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .zip(CHECK_SECRETS)
    {
        link["command"] = json!(format!("echo {argument}"));
    }
    legacy["links"][3]["status"] = json!("revoked");
    let before = serde_json::to_vec_pretty(&legacy).unwrap();
    fs::write(&path, &before).unwrap();

    let state = planning(&fx, json!({"action": "state", "plan_id": fx.plan_id}));
    let standalone = call_tool(&fx.ctx, "planning_state", &json!({}));
    assert_eq!(standalone["ok"], true, "{standalone}");
    let report = completion(&fx);
    for (_, secret) in CHECK_SECRETS {
        assert!(
            !state.to_string().contains(secret),
            "state response leaked {secret}"
        );
        assert!(
            !standalone.to_string().contains(secret),
            "standalone state leaked {secret}"
        );
        assert!(
            !report.to_string().contains(secret),
            "completion leaked {secret}"
        );
    }
    assert_eq!(state["state"]["revision"], legacy["revision"]);
    assert_eq!(report["planning_revision"], legacy["revision"]);
    assert_eq!(fs::read(&path).unwrap(), before);

    let updated = PlanningService::new(&fx.workspace)
        .set_mode(PlanningMode::Plan)
        .expect("set mode");
    let updated_response = serde_json::to_string(&updated).unwrap();
    let stored = fs::read_to_string(&path).unwrap();
    for (_, secret) in CHECK_SECRETS {
        assert!(
            !updated_response.contains(secret),
            "write response leaked {secret}"
        );
        assert!(!stored.contains(secret), "rewritten state leaked {secret}");
    }
    assert_eq!(updated.revision, legacy["revision"].as_u64().unwrap() + 1);
}

#[test]
fn legacy_plaintext_check_digests_invalidate_pending_reviews_waivers_and_formal_completion() {
    const RAW_COMMAND: &str = "git -c example.value=PASSWORD=hunter2xyz --version";
    let mut fx = git_fixture();
    let path = fx.workspace.join(".gld/planning/state.json");
    let mut state: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    fx.plan_id = "plan".into();
    state["plans"][0]["id"] = json!(fx.plan_id);
    state["plans"][0]["steps"][0]["id"] = json!("step");
    state["goals"][0]["plan_ids"] = json!([fx.plan_id]);
    state["focus_plan_id"] = json!(fx.plan_id);
    fs::write(&path, serde_json::to_vec(&state).unwrap()).unwrap();
    let check = planning(
        &fx,
        json!({"action": "declare_requirement", "kind": "check",
        "plan_id": fx.plan_id, "title": "check", "command": PASSING, "required": false}),
    );
    planning(
        &fx,
        json!({"action": "declare_requirement", "kind": "waiver",
        "plan_id": fx.plan_id, "requirement_id": check["link"]["id"], "reason": "test"}),
    );
    let task = start_task(&fx.ctx);
    let session = session_id(&exec(&fx.ctx, PASSING));
    assert_eq!(
        finish(&fx.ctx, &task, &[&session])["task"]["status"],
        "completed"
    );
    link_task(&fx, &task);
    state = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    state["links"][0]["id"] = json!("check");
    state["links"][1]["id"] = json!("waiver");
    state["links"][1]["requirement_id"] = json!("check");
    state["links"][2]["id"] = json!("task");
    fs::write(&path, serde_json::to_vec(&state).unwrap()).unwrap();

    let old_digest = |command: &str| {
        let value = json!({
            "target": {"id": "plan", "type": "plan"},
            "plans": [{"id": "plan", "objective": "Build",
                "steps": [{"id": "step", "title": "Step", "status": "completed"}]}],
            "links": [
                {"id": "check", "kind": "check", "target": {"plan_id": "plan"},
                    "required": false, "task_id": null, "command": command,
                    "path": null, "requirement_id": null, "reason": null},
                {"id": "task", "kind": "task", "target": {"plan_id": "plan"},
                    "required": true, "task_id": task, "command": null,
                    "path": null, "requirement_id": null, "reason": null},
                {"id": "waiver", "kind": "waiver", "target": {"plan_id": "plan"},
                    "required": null, "task_id": null, "command": null,
                    "path": null, "requirement_id": "check", "reason": "test"}
            ]
        });
        format!("{:x}", Sha256::digest(serde_json::to_vec(&value).unwrap()))
    };
    let plaintext_digest = old_digest(RAW_COMMAND);
    let operator = json!({"authority": "operator"});
    let harness =
        Harness::new(fx.workspace.clone(), fx._temp.path().join("harness")).expect("harness");
    let service = PlanningService::new(&fx.workspace);
    service
        .approve_waiver("waiver", operator.clone())
        .expect("approve");
    let request = planning(
        &fx,
        json!({"action": "request_plan_review", "plan_id": fx.plan_id, "summary": "done"}),
    );
    assert_eq!(
        request["review_request"]["requirements_digest"],
        old_digest(PASSING)
    );
    let pending = fs::read(&path).unwrap();
    service
        .accept_plan_review(&fx.plan_id, operator.clone(), &harness, &|_| true)
        .expect("accept unchanged non-secret digest");
    assert_eq!(completion(&fx)["formal_completion"], true);
    let mut archived: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();

    let make_legacy = |state: &mut Value| {
        state["links"][0]["command"] = json!(RAW_COMMAND);
        state["links"][1]["approval"]["requirements_digest"] = json!(plaintext_digest);
    };
    let mut legacy: Value = serde_json::from_slice(&pending).unwrap();
    make_legacy(&mut legacy);
    legacy["plans"][0]["review_request"]["requirements_digest"] = json!(plaintext_digest);
    let before = serde_json::to_vec(&legacy).unwrap();
    fs::write(&path, &before).unwrap();
    let error = service
        .accept_plan_review(&fx.plan_id, operator, &harness, &|_| true)
        .expect_err("the old plaintext digest must not be accepted");
    assert!(
        error
            .to_string()
            .starts_with("REVIEW_REQUIREMENTS_CHANGED:"),
        "{error}"
    );
    let report = completion(&fx);
    assert_eq!(
        report["acceptance"]["current"]["codes"],
        json!(["REVIEW_REQUIREMENTS_CHANGED"])
    );
    assert_eq!(report["requirements"][1]["approval_status"], "stale");
    assert_eq!(fs::read(&path).unwrap(), before);

    make_legacy(&mut archived);
    let acceptance = &mut archived["plans"][0]["acceptance"];
    acceptance["requirements_digest"] = json!(plaintext_digest);
    acceptance["review_request"]["requirements_digest"] = json!(plaintext_digest);
    let before = serde_json::to_vec(&archived).unwrap();
    fs::write(&path, &before).unwrap();
    let report = completion(&fx);
    assert_eq!(report["formal_completion"], false);
    assert_eq!(
        report["acceptance"]["accepted"]["requirements_digest"],
        plaintext_digest
    );
    assert_eq!(fs::read(&path).unwrap(), before);
}

/// 快照没扫全时，本来会通过的证据不能算数：读不到的文件可能正好被改过。
#[cfg(unix)]
#[test]
fn an_incomplete_snapshot_turns_passing_evidence_into_unknown() {
    use std::os::unix::fs::PermissionsExt;

    let fx = fixture();
    let secret = fx.workspace.join("secret.txt");
    fs::write(&secret, "x").expect("file");
    fs::set_permissions(&secret, fs::Permissions::from_mode(0o000)).expect("chmod");
    // root 跑测试时权限挡不住，这条用例没法说明问题。
    if fs::File::open(&secret).is_ok() {
        return;
    }
    let task_id = start_task(&fx.ctx);
    let passed = session_id(&exec(&fx.ctx, PASSING));
    let done = finish(&fx.ctx, &task_id, &[&passed]);
    assert_eq!(done["task"]["status"], "completed", "{done}");
    assert!(done.to_string().contains("secret.txt"), "{done}");
    link_task(&fx, &task_id);
    let check = declare_check(&fx, PASSING);
    let optional = planning(
        &fx,
        json!({"action": "declare_requirement", "kind": "check", "plan_id": fx.plan_id,
            "title": "optional", "command": PASSING, "required": false}),
    )["link"]["id"]
        .as_str()
        .expect("link id")
        .to_string();

    let report = completion(&fx);
    fs::set_permissions(&secret, fs::Permissions::from_mode(0o644)).expect("chmod back");
    let incomplete = json!("SNAPSHOT_INCOMPLETE");
    assert_eq!(task_evidence(&report)["status"], "unknown", "{report}");
    assert_eq!(task_evidence(&report)["code"], incomplete, "{report}");
    for id in [&check, &optional] {
        assert_eq!(
            requirement_evidence(&report, id)["status"],
            "unknown",
            "{report}"
        );
        assert_eq!(
            requirement_evidence(&report, id)["code"],
            incomplete,
            "{report}"
        );
    }
    assert_eq!(report["assessment"], "evidence_blocked", "{report}");
    assert_eq!(report["snapshot"]["complete"], false, "{report}");
    assert_eq!(report["snapshot"]["unreadable_count"], 1, "{report}");
    assert_eq!(
        report["snapshot"]["unreadable"],
        json!(["secret.txt"]),
        "{report}"
    );
    let blocked: Vec<&Value> = report["blockers"]
        .as_array()
        .expect("blockers")
        .iter()
        .map(|blocker| &blocker["id"])
        .collect();
    assert!(blocked.contains(&&json!(task_id)), "{report}");
    assert!(blocked.contains(&&json!(check)), "{report}");
    assert!(!blocked.contains(&&json!(optional)), "{report}");

    let report = completion(&fx);
    assert_eq!(report["snapshot"]["complete"], true, "{report}");
    assert_eq!(task_evidence(&report)["code"], "EVIDENCE_STALE", "{report}");
    assert_eq!(
        requirement_evidence(&report, &check)["code"],
        "EVIDENCE_STALE",
        "{report}"
    );
}

/// 声明了要求的 Plan 只有证据成立时才能提请；提请记下当时的门槛和快照。
#[test]
fn a_satisfied_plan_requests_review_with_its_snapshot() {
    let fx = git_fixture();
    let blocked_check = declare_check(&fx, PASSING);
    let refused = call_tool(
        &fx.ctx,
        "planning_manage",
        &json!({"action": "request_plan_review", "plan_id": fx.plan_id, "summary": "done"}),
    );
    assert_eq!(
        refused["error"]["code"], "REVIEW_EVIDENCE_NOT_SATISFIED",
        "{refused}"
    );
    assert!(!refused["error"]["details"]["blockers"]
        .as_array()
        .expect("blockers")
        .is_empty());
    assert_eq!(
        requirement_evidence(&completion(&fx), &blocked_check)["status"],
        "not_run"
    );

    verified_task(&fx);
    let report = completion(&fx);
    assert_eq!(report["assessment"], "evidence_satisfied", "{report}");
    let requested = planning(
        &fx,
        json!({"action": "request_plan_review", "plan_id": fx.plan_id, "summary": "done"}),
    );
    let request = &requested["review_request"];
    assert_eq!(request["gate"], "evidence_satisfied");
    assert_eq!(request["assessment"], "evidence_satisfied");
    assert_eq!(request["snapshot"]["head"], report["snapshot"]["head"]);
    assert_eq!(
        request["snapshot"]["fingerprint"],
        report["snapshot"]["fingerprint"]
    );
    assert_eq!(request["source"]["authority"], "operator");
    assert_eq!(requested["plan"]["status"], "awaiting_acceptance");
}

fn requested_plan(fx: &Fixture) -> (PlanningService, Harness) {
    declare_check(fx, PASSING);
    verified_task(fx);
    planning(
        fx,
        json!({"action": "request_plan_review", "plan_id": fx.plan_id, "summary": "done"}),
    );
    let harness =
        Harness::new(fx.workspace.clone(), fx._temp.path().join("harness")).expect("harness");
    (PlanningService::new(&fx.workspace), harness)
}

#[test]
fn acceptance_rechecks_real_evidence_on_the_current_snapshot() {
    let fx = git_fixture();
    let (service, harness) = requested_plan(&fx);
    let waiting = completion(&fx)["acceptance"].clone();
    assert_eq!(waiting["state"], "awaiting_human", "{waiting}");
    assert_eq!(waiting["current"]["digest_matches"], true);
    assert_eq!(waiting["current"]["evidence_matches"], true);
    assert_eq!(waiting["current"]["codes"], json!([]));
    assert_eq!(completion(&fx)["formal_completion"], false);
    let accepted = service
        .accept_plan_review(
            &fx.plan_id,
            json!({"authority": "operator"}),
            &harness,
            &|_| true,
        )
        .expect("accept");
    let acceptance = accepted.acceptance.expect("acceptance");
    let request = acceptance.review_request.as_ref().expect("request");
    assert_eq!(acceptance.assessment, "evidence_satisfied");
    assert_eq!(acceptance.snapshot, request.snapshot);
    assert_eq!(acceptance.requirements_digest, request.requirements_digest);
    let report = completion(&fx);
    assert_eq!(report["acceptance"]["state"], "accepted", "{report}");
    assert_eq!(report["formal_completion"], true);
}

#[test]
fn a_workspace_change_after_the_request_blocks_acceptance() {
    let fx = git_fixture();
    let (service, harness) = requested_plan(&fx);
    fs::write(fx.workspace.join("README.md"), "改过了\n").expect("edit");
    let error = service
        .accept_plan_review(
            &fx.plan_id,
            json!({"authority": "operator"}),
            &harness,
            &|_| true,
        )
        .unwrap_err()
        .to_string();
    assert!(error.starts_with("REVIEW_EVIDENCE_STALE:"), "{error}");
    assert!(error.contains("EVIDENCE_STALE"), "{error}");
    let plan = service.state().unwrap().plans.remove(0);
    assert_eq!(plan.status, PlanStatus::AwaitingAcceptance);
    assert!(plan.acceptance.is_none());
    let report = completion(&fx);
    assert_eq!(
        report["acceptance"]["current"]["codes"],
        json!(["REVIEW_EVIDENCE_STALE"]),
        "{report}"
    );
    assert_eq!(report["formal_completion"], false);

    service
        .reject_plan_review(&fx.plan_id, Some("文件变了".into()))
        .expect("reject");
    let rejected = completion(&fx)["acceptance"].clone();
    assert_eq!(rejected["state"], "rejected", "{rejected}");
    assert!(rejected["review_request"].is_null());
}
