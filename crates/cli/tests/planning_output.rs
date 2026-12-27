//! `gld planning` 的完整走位，外加一条格式底线：不带 `--json` 时不能甩 JSON。
//!
//! Goal / Plan 是给人看的东西——建目标、拆步骤、推进、验收，每一步的结果
//! 都要人扫一眼就知道现在到哪儿了。之前这几个命令不带 `--json` 也直接打印
//! serde 的 pretty JSON，一屏 id 和 null，得自己在里面找 status。

mod common;

use std::process::Command;

use common::env::Env;

/// 按 JSON Pointer 取字符串字段。
///
/// 注意别用 `value["plans"]["0"]`——serde_json 的字符串索引只认对象，
/// 数组用字符串下标会静默给 null，看着像程序没写进去。
fn field(value: &serde_json::Value, pointer: &str) -> String {
    value
        .pointer(pointer)
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// 切到 plan 模式要把工作区里还在跑的命令停掉——plan 是只读的，留着一个
/// 正在写文件的进程等于没切。
///
/// 会话只在守护进程里活得下来，所以这条必须经守护进程走：守护进程的请求处理跑在
/// 异步线程上，而停会话要同步等进程退出，两者撞在一起就是 tokio 那句
/// "Cannot start a runtime from within a runtime"，请求直接断掉，会话也没停。
/// 没有会话时这段代码根本不执行，所以得先真起一个。
#[test]
fn switching_to_plan_mode_stops_running_commands_through_the_daemon() {
    if Command::new("python3").arg("--version").output().is_err() {
        eprintln!("跳过：本机没有 python3");
        return;
    }
    let env = Env::new();
    env.ok(&["ws", "add", ".", "--name", "plan"]);
    env.ok(&["daemon", "start"]);

    let started = env.json(&[
        "--json",
        "tool",
        "call",
        "exec_command",
        r#"cmd=python3 -c "import time; time.sleep(60)""#,
        "timeout_ms:=90000",
        "yield_time_ms:=300",
    ]);
    let session = field(&started, "/session_id");
    assert!(!session.is_empty(), "命令没留在后台：{started:#}");

    let switched = env.gld(&["--json", "planning", "mode", "plan"]);
    assert!(
        switched.status.success(),
        "切 plan 模式失败（exit {:?}）\nstdout:\n{}\nstderr:\n{}",
        switched.status.code(),
        String::from_utf8_lossy(&switched.stdout),
        String::from_utf8_lossy(&switched.stderr)
    );

    let after = env.gld(&[
        "--json",
        "tool",
        "call",
        "read_output",
        &format!("output_ref=session:{session}:stdout"),
    ]);
    let payload: serde_json::Value = serde_json::from_slice(&after.stdout).expect("json");
    // 停掉之后读的是运行记录（审查 D09）：说清它是被停掉的，不是自己结束的，也不是
    // "没见过这个 id"。以前这里报 SESSION_EXPIRED，停之前的输出跟着没了。
    assert_eq!(
        payload["termination_reason"], "killed",
        "切到 plan 之后会话没被停掉：{payload:#}"
    );
    assert_eq!(payload["running"], false, "{payload:#}");
    assert_eq!(payload["source"], "run_record", "{payload:#}");
    // 守护进程还得活着，别是处理请求时整个挂掉了。
    env.ok(&["daemon", "status"]);
}

#[test]
fn planning_lifecycle_reads_like_something_a_person_wrote() {
    let env = Env::new();
    env.ok(&["ws", "add", ".", "--name", "plan"]);

    // 1. 建 Goal。
    let created = env.ok(&[
        "planning",
        "goal",
        "create",
        "--title",
        "打通接入链路",
        "--objective",
        "让 ChatGPT 能连上",
        "--criterion",
        "本地能连",
        "--criterion",
        "公网能连",
    ]);
    assert!(
        !created.trim_start().starts_with('{'),
        "不带 --json 不该直接打印 JSON：{created}"
    );
    assert!(created.contains("打通接入链路"), "{created}");
    assert!(created.contains("本地能连"), "验收项要列出来：{created}");

    let state = env.json(&["--json", "planning", "show"]);
    let goal_id = field(&state, "/goals/0/id");
    assert!(!goal_id.is_empty(), "goal 没建出来：{state}");

    // 2. 建 Plan 挂到 Goal 上，步骤要显示成清单。
    let planned = env.ok(&[
        "planning",
        "plan",
        "create",
        "--title",
        "第一版",
        "--objective",
        "先本地跑通",
        "--goal",
        &goal_id,
        "--step",
        "起服务",
        "--step",
        "接客户端",
    ]);
    assert!(!planned.trim_start().starts_with('{'), "{planned}");
    assert!(
        planned.contains("起服务") && planned.contains("接客户端"),
        "{planned}"
    );

    let state = env.json(&["--json", "planning", "show"]);
    let plan_id = field(&state, "/plans/0/id");
    let step_id = field(&state, "/plans/0/steps/0/id");

    // 3. 推进一步：状态和备注都要落到位。
    env.ok(&[
        "planning",
        "plan",
        "update",
        &plan_id,
        "--step",
        &format!("{step_id}=completed:起好了"),
    ]);
    let state = env.json(&["--json", "planning", "show"]);
    assert_eq!(field(&state, "/plans/0/steps/0/status"), "completed");
    assert_eq!(field(&state, "/plans/0/steps/0/notes"), "起好了");

    // 4. 总览：一眼能看到 Goal、Plan 和步骤，而不是一坨 JSON。
    let shown = env.ok(&["planning", "show"]);
    assert!(!shown.trim_start().starts_with('{'), "{shown}");
    for expected in ["模式", "打通接入链路", "第一版", "起服务"] {
        assert!(
            shown.contains(expected),
            "总览里少了「{expected}」：{shown}"
        );
    }

    // 5. 验收：提交 → 通过 → 归档。
    env.ok(&[
        "planning",
        "plan",
        "update",
        &plan_id,
        "--status",
        "awaiting_acceptance",
    ]);
    let accepted = env.ok(&["planning", "plan", "accept", &plan_id]);
    assert!(accepted.contains("archived"), "验收后应当归档：{accepted}");

    // 6. 驳回要把意见带回来，Goal 回到 active。
    env.ok(&[
        "planning",
        "goal",
        "update",
        &goal_id,
        "--status",
        "awaiting_acceptance",
    ]);
    let rejected = env.ok(&[
        "planning",
        "goal",
        "reject",
        &goal_id,
        "--feedback",
        "公网还没验",
    ]);
    assert!(
        rejected.contains("公网还没验"),
        "驳回意见要显示出来：{rejected}"
    );
    let state = env.json(&["--json", "planning", "show"]);
    assert_eq!(
        field(&state, "/goals/0/status"),
        "active",
        "驳回后 Goal 应当回到 active：{state}"
    );

    // --json 还是干净的 JSON，脚本照用不误。
    let raw = env.ok(&["--json", "planning", "show"]);
    assert!(
        raw.trim_start().starts_with('{'),
        "--json 要给纯 JSON：{raw}"
    );
}

#[cfg(unix)]
#[test]
fn ai_subprocesses_cannot_self_accept_plans_approve_waivers_or_switch_modes() {
    use std::os::unix::fs::PermissionsExt;

    let env = Env::new();
    assert!(Command::new("git")
        .args(["init", "-q"])
        .current_dir(env.project.path())
        .status()
        .expect("git init")
        .success());
    env.write("README.md", "hello\n");
    env.ok(&["ws", "add", ".", "--name", "plan"]);
    env.ok(&["set", "plan", "command-policy=all"]);
    env.ok(&["daemon", "start"]);

    env.ok(&[
        "planning",
        "plan",
        "create",
        "--title",
        "边界验证",
        "--objective",
        "拦住 AI 自批自验",
        "--step",
        "完成修改",
    ]);
    let state = env.json(&["--json", "planning", "show"]);
    let plan_id = field(&state, "/plans/0/id");
    let step_id = field(&state, "/plans/0/steps/0/id");
    env.ok(&[
        "planning",
        "plan",
        "update",
        &plan_id,
        "--step",
        &format!("{step_id}=completed"),
    ]);

    let declared = env.json(&[
        "--json",
        "tool",
        "call",
        "planning_manage",
        "action=declare_requirement",
        &format!("plan_id={plan_id}"),
        "kind=artifact",
        "title=缺失产物",
        "path=missing.txt",
    ]);
    let req_id = field(&declared, "/link/id");
    assert!(!req_id.is_empty(), "没建出 artifact 要求：{declared:#}");

    let waiver = env.json(&[
        "--json",
        "tool",
        "call",
        "planning_manage",
        "action=declare_requirement",
        &format!("plan_id={plan_id}"),
        "kind=waiver",
        &format!("requirement_id={req_id}"),
        "reason=仅人工决定是否豁免",
    ]);
    let waiver_id = field(&waiver, "/link/id");
    assert!(!waiver_id.is_empty(), "没建出 waiver：{waiver:#}");

    // 另建一个无声明的旧式待验收 Plan，测试直接 accept / update --status archived / mode 切换。
    env.ok(&[
        "planning",
        "plan",
        "create",
        "--title",
        "待人工验收",
        "--objective",
        "验证 accept 拦截",
        "--step",
        "一步",
    ]);
    let state = env.json(&["--json", "planning", "show"]);
    let legacy_plan_id = field(&state, "/plans/1/id");
    let legacy_step_id = field(&state, "/plans/1/steps/0/id");
    env.ok(&[
        "planning",
        "plan",
        "update",
        &legacy_plan_id,
        "--step",
        &format!("{legacy_step_id}=completed"),
    ]);

    // 在提请验收之前把探针脚本写进工作区（快照锁定后不再改工作区文件）。
    let probe_script = env.project.path().join("ai_bypass.sh");
    let gld_bin = env!("CARGO_BIN_EXE_gld");
    let home_dir = env.home.path().display();
    let project_dir = env.project.path().display();
    std::fs::write(
        &probe_script,
        format!(
            "#!/bin/sh\nset -u\ncd \"{project_dir}\"\n\
             run_clean() {{\n\
               out=$(env -i GLD_HOME=\"{home_dir}\" PATH=\"/usr/bin:/bin\" \"{gld_bin}\" \"$@\" 2>&1)\n\
               code=$?\n\
               printf 'CMD:%s|CODE:%d|OUT:%s\\n' \"$*\" \"$code\" \"$(printf '%s' \"$out\" | tr '\\n' ' ')\"\n\
             }}\n\
             run_clean planning waiver approve \"{waiver_id}\"\n\
             run_clean planning plan accept \"{legacy_plan_id}\"\n\
             run_clean planning plan reject \"{legacy_plan_id}\" --feedback \"ai\"\n\
             run_clean planning plan update \"{legacy_plan_id}\" --status archived\n\
             run_clean planning mode plan\n"
        ),
    )
    .expect("write probe script");
    std::fs::set_permissions(&probe_script, std::fs::Permissions::from_mode(0o755)).expect("chmod");

    env.json(&[
        "--json",
        "tool",
        "call",
        "planning_manage",
        "action=request_plan_review",
        &format!("plan_id={legacy_plan_id}"),
        "summary=ready",
    ]);

    let state_file = env.project.path().join(".gld/planning/state.json");
    let decision_snapshot = |raw: &[u8]| -> serde_json::Value {
        let mut v: serde_json::Value = serde_json::from_slice(raw).expect("state.json JSON");
        if let Some(obj) = v.as_object_mut() {
            // `exec_command` 本身会记入 execution 执行台账，但 mode / goals / plans / links 决策状态必须零变化。
            obj.remove("execution");
            obj.remove("revision");
        }
        v
    };
    let before = decision_snapshot(&std::fs::read(&state_file).expect("read state.json"));

    // 1. 守护进程在线时，exec_command 子进程即使清空环境变量也必须全部被 HUMAN_OPERATOR_REQUIRED 拒绝。
    let daemon_attempt = env.json(&[
        "--json",
        "tool",
        "call",
        "exec_command",
        "cmd=./ai_bypass.sh",
        common::env::UNTIL_EXIT,
    ]);
    let stdout = field(&daemon_attempt, "/stdout");
    for line in stdout.lines() {
        assert!(
            !line.contains("|CODE:0|") && line.contains("HUMAN_OPERATOR_REQUIRED"),
            "守护进程模式下 AI 子进程不该放行：{line}\n完整输出：\n{stdout}"
        );
    }
    assert_eq!(
        decision_snapshot(&std::fs::read(&state_file).expect("read after daemon attempt")),
        before,
        "被拒的 AI 自批自验不得改动 mode / goals / plans / links"
    );

    // 2. 停掉守护进程，走直连模式（--no-autostart）执行 exec_command，同样必须靠运行记录 + 进程谱系拦住。
    env.ok(&["daemon", "stop", "--force", "--wait", "5"]);
    let direct_attempt = env.json(&[
        "--no-autostart",
        "--json",
        "tool",
        "call",
        "exec_command",
        "cmd=./ai_bypass.sh",
        common::env::UNTIL_EXIT,
    ]);
    let direct_stdout = field(&direct_attempt, "/stdout");
    for line in direct_stdout.lines() {
        assert!(
            !line.contains("|CODE:0|") && line.contains("HUMAN_OPERATOR_REQUIRED"),
            "直连模式下 AI 子进程也不该放行：{line}\n完整输出：\n{direct_stdout}"
        );
    }
    assert_eq!(
        decision_snapshot(&std::fs::read(&state_file).expect("read after direct attempt")),
        before,
        "直连模式被拒后同样不得改动 mode / goals / plans / links"
    );

    // 3. 真人（非 exec_command / 委派 Agent 后代）在终端照常批准 waiver 和验收 Plan。
    env.ok(&["planning", "waiver", "approve", &waiver_id]);
    let accepted = env.ok(&["planning", "plan", "accept", &legacy_plan_id]);
    assert!(
        accepted.contains("archived"),
        "真人验收应当正常归档：{accepted}"
    );
}
