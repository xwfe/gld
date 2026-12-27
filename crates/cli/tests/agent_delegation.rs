//! 委派（RFC-0009）从头走到尾：真起守护进程，假 Agent 脚本代替 codex / claude，不花额度。
//!
//! 开关没开被拒 → 开 ask → AI 起任务、停在等放行 → 本机 `gld agent approve` → 跑完交回审核
//! → AI 审核通过；以及在跑的时候 gld 拦写和执行、`gld daemon restart` 拦重启、`gld agent stop` 停得掉。

#![cfg(unix)]

mod common;

use std::os::unix::fs::PermissionsExt;
use std::process::Command;
use std::time::{Duration, Instant};

use common::env::Env;
use serde_json::Value;

/// 放一个假 Agent 脚本，登记进数据目录的 agents.toml。
fn agent(env: &Env, name: &str, body: &str) {
    let path = env.home.path().join(format!("{name}.sh"));
    std::fs::write(
        &path,
        format!(
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'fake-agent 1.0'; exit 0; fi\n{body}\n"
        ),
    )
    .expect("script");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let toml = env.home.path().join("agents.toml");
    let mut text = std::fs::read_to_string(&toml).unwrap_or_default();
    text.push_str(&format!(
        "[agents.{name}]\ncommand = [\"{}\"]\nresult = {{ from = \"stdout\" }}\n",
        path.display()
    ));
    std::fs::write(toml, text).expect("agents.toml");
}

/// `gld --json tool call agent_manage …`，不管成没成都把 JSON 拿回来。
fn manage(env: &Env, args: &[&str]) -> Value {
    let mut argv = vec!["--json", "tool", "call", "agent_manage"];
    argv.extend_from_slice(args);
    let output = env.gld(&argv);
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "不是 JSON（{error}）：stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

/// 等任务离开 running（或者还在等放行），最多 20 秒。
fn wait_done(env: &Env, task_id: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let task = manage(
            env,
            &[
                "action=wait",
                &format!("task_id={task_id}"),
                "wait_seconds:=5",
            ],
        );
        if task["state"] != "running" || Instant::now() >= deadline {
            return task;
        }
    }
}

fn project(env: &Env) {
    let ok = Command::new("git")
        .args(["init", "-q"])
        .current_dir(env.project.path())
        .status()
        .expect("git init")
        .success();
    assert!(ok);
    env.ok(&["add", ".", "--name", "it"]);
    env.ok(&["daemon", "start"]);
}

#[test]
fn the_application_data_home_is_removed_even_when_the_profile_passes_it() {
    use std::io::Write;

    let env = Env::new();
    agent(
        &env,
        "env-check",
        r#"cat >/dev/null
if [ "${GLD_HOME+x}" = x ]; then echo 'data home leaked'; exit 23; fi
echo 'data-home-filtered'"#,
    );
    // 档案可放行 Agent 自己需要的环境变量，但不能覆盖应用明确扣下的 GLD_HOME。
    writeln!(
        std::fs::OpenOptions::new()
            .append(true)
            .open(env.home.path().join("agents.toml"))
            .expect("agents.toml"),
        "env_pass = [\"GLD_HOME\"]"
    )
    .expect("env_pass");
    project(&env);
    env.ok(&["set", "it", "agent-delegation=auto"]);
    let started = manage(
        &env,
        &["action=start", "agent=env-check", "prompt=检查环境"],
    );
    let task_id = started["task_id"].as_str().expect("task_id");
    let done = wait_done(&env, task_id);
    assert_eq!(done["state"], "awaiting_review", "{done}");
    assert_eq!(done["exit_code"], 0, "{done}");
    assert!(
        done["recap"]
            .as_str()
            .unwrap_or("")
            .contains("data-home-filtered"),
        "{done}"
    );
}

#[test]
fn unknown_dispatch_blocks_restarts_until_dismissed_locally() {
    let env = Env::new();
    agent(&env, "fake", "echo ran >> ran.txt\necho ok");
    project(&env);
    env.ok(&["set", "it", "agent-delegation=ask"]);
    let keyed = [
        "action=start",
        "agent=fake",
        "prompt=first",
        "client_request_id=retry",
    ];
    let first = manage(&env, &keyed);
    let id = first["task_id"].as_str().expect("task id");
    let cannot_dismiss = env.gld(&["agent", "dismiss", id]);
    let root = gld_core::agents::store::root(env.home.path());
    let dir = gld_core::agents::store::find(&root, id).unwrap();
    let mut task = gld_core::agents::store::read(&dir).unwrap();
    task.state = gld_core::agents::store::State::Dispatching;
    task.owner = Some("0000000000000000000000000000dead".into());
    task.dispatched_at_ms = Some(task.created_at_ms);
    gld_core::agents::store::write(&dir, &task).unwrap();

    let retried = manage(&env, &keyed);
    assert_eq!(retried["task_id"], id, "{retried}");
    assert_eq!(retried["state"], "unknown", "{retried}");
    assert!(!env.project.path().join("ran.txt").exists());

    let next = ["action=start", "agent=fake", "prompt=second"];
    let blocked = manage(&env, &next);
    assert_eq!(blocked["error"]["code"], "AGENT_TASK_UNKNOWN", "{blocked}");
    assert!(
        blocked["summary"].as_str().unwrap().contains(id),
        "{blocked}"
    );
    let reviewed = manage(
        &env,
        &["action=review", &format!("task_id={id}"), "verdict=reject"],
    );
    assert_eq!(
        reviewed["error"]["code"], "AGENT_TASK_UNKNOWN",
        "{reviewed}"
    );
    assert!(retried["next_action"]
        .as_str()
        .unwrap()
        .contains("gld agent dismiss"));
    assert!(!cannot_dismiss.status.success());
    assert!(String::from_utf8_lossy(&cannot_dismiss.stderr).contains("AGENT_TASK_STATE"));

    let dismissed = env.ok(&[
        "--json",
        "agent",
        "dismiss",
        id,
        "--note",
        "checked locally",
    ]);
    let dismissed: Value = serde_json::from_str(&dismissed).unwrap();
    assert_eq!(dismissed["state"], "rejected");
    assert_eq!(dismissed["review"]["verdict"], "dismiss");
    assert_eq!(dismissed["review"]["note"], "checked locally");
    let review = env
        .project
        .path()
        .join(".gld/handoff")
        .join(id)
        .join("review.md");
    assert!(std::fs::read_to_string(review)
        .unwrap()
        .contains("checked locally"));
    let next = manage(&env, &next);
    assert_eq!(next["state"], "waiting_local_approval", "{next}");
    assert_ne!(next["task_id"], id);
}

#[test]
fn ask_mode_goes_from_approval_to_review() {
    let env = Env::new();
    agent(
        &env,
        "fake",
        "cat > prompt-seen.txt\necho changed > touched.txt\necho 'recap: 改好了'",
    );
    project(&env);

    let off = manage(&env, &["action=start", "agent=fake", "prompt=改一下"]);
    assert_eq!(off["error"]["code"], "AGENT_DELEGATION_OFF", "{off}");
    assert!(
        off["summary"]
            .as_str()
            .unwrap_or("")
            .contains("agent-delegation=ask"),
        "得说清楚怎么开：{off}"
    );

    env.ok(&["set", "it", "agent-delegation=ask"]);
    let agents = manage(&env, &["action=agents"]);
    assert_eq!(agents["delegation"], "ask", "{agents}");
    let names: Vec<&str> = agents["agents"]
        .as_array()
        .expect("agents")
        .iter()
        .filter_map(|a| a["name"].as_str())
        .collect();
    assert!(
        names.contains(&"fake") && names.contains(&"codex"),
        "{names:?}"
    );

    let started = manage(
        &env,
        &[
            "action=start",
            "agent=fake",
            "prompt=把 README 改好",
            "brief=验收：README 第一行是标题",
        ],
    );
    assert_eq!(started["state"], "waiting_local_approval", "{started}");
    let task_id = started["task_id"].as_str().expect("task_id").to_string();
    assert!(
        started["next_action"]
            .as_str()
            .unwrap_or("")
            .contains("gld agent approve"),
        "{started}"
    );

    let listed = env.ok(&["agent", "ls"]);
    assert!(
        listed.contains("等你放行") && listed.contains(&task_id[..8]),
        "{listed}"
    );
    env.ok(&["agent", "approve", &task_id[..8]]);

    let done = wait_done(&env, &task_id);
    assert_eq!(done["state"], "awaiting_review", "{done}");
    assert!(
        done["recap"]
            .as_str()
            .unwrap_or("")
            .contains("recap: 改好了"),
        "{done}"
    );
    assert_eq!(
        done["changed_files"],
        serde_json::json!(["prompt-seen.txt", "touched.txt"])
    );
    assert!(done.get("caller").is_none(), "发起人标识不回给 AI：{done}");
    for gone in ["prompt_preview", "owner", "owner_pid", "pid", "project_id"] {
        assert!(
            started.get(gone).is_none() && done.get(gone).is_none(),
            "{gone} 是 AI 自己写的或本机记账用的，不回给它：{done}"
        );
    }
    let tasks = manage(&env, &["action=list"]);
    assert!(
        tasks["tasks"][0]["prompt_preview"]
            .as_str()
            .unwrap_or("")
            .contains("把 README 改好"),
        "list 里还留着短预览，AI 认得出是哪个任务：{tasks}"
    );
    let touched = &done["file_stats"][1];
    assert_eq!(
        (&touched["path"], &touched["added"], &touched["deleted"]),
        (
            &serde_json::json!("touched.txt"),
            &serde_json::json!(1),
            &serde_json::json!(0)
        ),
        "{done}"
    );
    // 只读这一个文件：正好是它那一段。
    let one = manage(
        &env,
        &[
            "action=diff",
            &format!("task_id={task_id}"),
            "path=touched.txt",
        ],
    );
    let text = one["diff"].as_str().unwrap_or("");
    assert!(
        text.starts_with("diff --git a/touched.txt") && text.contains("+changed"),
        "{one}"
    );
    assert_eq!(one["offset"], touched["diff_offset"], "{one}");
    assert_eq!(
        text.len() as u64,
        touched["diff_bytes"].as_u64().unwrap_or(0),
        "{one}"
    );
    assert!(one["next_offset"].is_null(), "{one}");
    let tree = |key: &str| done[key].as_str().unwrap_or("").to_string();
    assert!(
        tree("before_tree").len() >= 40 && tree("before_tree") != tree("after_tree"),
        "回包要附跑前跑后两棵树的 id：{done}"
    );
    let diff = done["diff"].as_str().unwrap_or("");
    assert!(
        diff.contains("+changed") && diff.contains("touched.txt"),
        "回包里要有这次任务自己的 diff：{done}"
    );
    assert!(
        done["next_action"]
            .as_str()
            .unwrap_or("")
            .contains("diff field"),
        "{done}"
    );
    // 没截断时 action=diff 一页就读完，和回包里那份一样。
    let page = manage(&env, &["action=diff", &format!("task_id={task_id}")]);
    assert_eq!(page["diff"], done["diff"], "{page}");
    assert!(page["next_offset"].is_null(), "{page}");
    assert_eq!(page["total_bytes"], done["diff_bytes"], "{page}");
    let past = manage(
        &env,
        &[
            "action=diff",
            &format!("task_id={task_id}"),
            "offset:=99999999",
        ],
    );
    assert_eq!(past["error"]["code"], "INVALID_ARGUMENT", "{past}");
    assert!(
        past["summary"]
            .as_str()
            .unwrap_or("")
            .contains("超过了 diff 的总长"),
        "要是 offset 越界，不是参数名不认识：{past}"
    );
    let seen = std::fs::read_to_string(env.project.path().join("prompt-seen.txt")).expect("提示");
    assert!(
        seen.contains("brief.md") && seen.contains("recap"),
        "{seen}"
    );

    let reviewed = manage(
        &env,
        &[
            "action=review",
            &format!("task_id={task_id}"),
            "verdict=accept",
            "note=diff 看过，测试过了",
        ],
    );
    assert_eq!(reviewed["state"], "accepted", "{reviewed}");
    assert!(
        reviewed.get("diff").is_none() && reviewed.get("diff_truncated").is_none(),
        "审核的回包不再带一遍 diff：{reviewed}"
    );
    let status = manage(&env, &["action=status", &format!("task_id={task_id}")]);
    assert_eq!(status["diff"], done["diff"], "要再看 diff，status 照样给");
    let shown = env.ok(&["agent", "show", &task_id[..8]]);
    assert!(
        shown.contains("已通过")
            && shown.contains("+1 -0\ttouched.txt")
            && shown.contains("把 README 改好"),
        "本机 show 照样有提示：{shown}"
    );
    env.ok(&["daemon", "stop"]);
}

/// diff 超过 64 KB 时 `gld agent show` 只打前一段，要说清全文在本机哪个文件，而且那个文件真在、就是全文。
/// 同一份大 diff 顺带测 `action=diff max_bytes`：只看开头几行不用收一整页。
#[test]
fn a_big_diff_can_be_peeked_and_show_points_to_the_full_one() {
    let env = Env::new();
    agent(
        &env,
        "flood",
        "cat >/dev/null\ni=0; while [ $i -lt 3000 ]; do echo \"line $i of a long generated file\"; i=$((i+1)); done > big.txt\necho ok",
    );
    project(&env);
    env.ok(&["set", "it", "agent-delegation=auto"]);
    let started = manage(
        &env,
        &["action=start", "agent=flood", "prompt=写一个大文件"],
    );
    let task_id = started["task_id"].as_str().expect("task_id").to_string();
    let done = wait_done(&env, &task_id);
    assert_eq!(done["diff_truncated"], true, "{done}");
    // 超过一页的 diff 不附第一页，给 AI 的是 file_stats 和怎么读。
    assert!(
        done["diff"].is_null() && done["diff_next_offset"] == 0,
        "{done}"
    );
    assert!(
        done["next_action"].as_str().unwrap_or("").contains("path="),
        "{done}"
    );
    assert_eq!(done["file_stats"][0]["path"], "big.txt", "{done}");

    let peek = |max: &str| {
        manage(
            &env,
            &[
                "action=diff",
                &format!("task_id={task_id}"),
                "path=big.txt",
                max,
            ],
        )
    };
    let page = peek("max_bytes:=4096");
    let text = page["diff"].as_str().unwrap_or("");
    assert!(
        text.len() <= 4096 && text.ends_with('\n') && text.starts_with("diff --git a/big.txt"),
        "{page}"
    );
    assert!(page["next_offset"].as_u64().is_some(), "{page}");
    let tiny = peek("max_bytes:=10");
    let tiny_len = tiny["diff"].as_str().unwrap_or("").len();
    assert!(
        (11..=1024).contains(&tiny_len),
        "小于 1 KB 按 1 KB 算，不报错：{tiny_len}"
    );

    let shown = env.ok(&["agent", "show", &task_id[..8]]);
    let path = shown
        .split("全文在 ")
        .nth(1)
        .and_then(|rest| rest.split('）').next())
        .unwrap_or_else(|| panic!("没说全文在哪：{shown}"));
    let full = std::fs::read(path).unwrap_or_else(|error| panic!("{path} 打不开：{error}"));
    assert_eq!(Some(full.len() as u64), done["diff_bytes"].as_u64());
    env.ok(&["daemon", "stop"]);
}

/// `agents=…`：用户列出有订阅的几家，AI 只看得到、只起得了这几家；名单里写了却没有档案的单独列出来。
#[test]
fn the_agent_list_limits_what_the_ai_sees_and_starts() {
    let env = Env::new();
    agent(&env, "fake", "cat >/dev/null\necho ran > ran.txt\necho ok");
    project(&env);
    env.ok(&["set", "it", "agent-delegation=ask"]);
    let bad = env.gld(&["set", "it", "agents=codex,a b"]);
    assert!(!bad.status.success(), "名字里有空格要拒");
    env.ok(&["set", "it", "agents=fake, ghost,fake"]);
    let detail = env.ok(&["ls", "it"]);
    assert!(detail.contains("fake、ghost"), "去重、去空白：{detail}");

    let agents = manage(&env, &["action=agents"]);
    let names: Vec<&str> = agents["agents"]
        .as_array()
        .expect("agents")
        .iter()
        .filter_map(|a| a["name"].as_str())
        .collect();
    assert_eq!(names, vec!["fake"], "{agents}");
    assert_eq!(
        agents["listed_without_profile"],
        serde_json::json!(["ghost"])
    );

    let refused = manage(&env, &["action=start", "agent=codex", "prompt=改一下"]);
    assert_eq!(refused["error"]["code"], "AGENT_NOT_ALLOWED", "{refused}");
    assert!(
        refused["summary"].as_str().unwrap_or("").contains("fake"),
        "{refused}"
    );
    let started = manage(&env, &["action=start", "agent=fake", "prompt=改一下"]);
    assert_eq!(started["state"], "waiting_local_approval", "{started}");

    env.ok(&["set", "it", "agents="]);
    let everyone = manage(&env, &["action=agents"]);
    assert!(everyone["allowed"].is_null(), "{everyone}");
    assert!(
        everyone["agents"].as_array().expect("agents").len() > 1,
        "清空名单就是全部档案：{everyone}"
    );
    env.ok(&["daemon", "stop"]);
}

/// AI 发起时可以提议模型和推理强度；`action=agents` 说清每家能不能选、强度能取哪些值。
#[test]
fn start_can_propose_model_and_effort() {
    let env = Env::new();
    agent(
        &env,
        "fake",
        "cat >/dev/null\necho \"$@\" > args.txt\necho ok",
    );
    let toml = env.home.path().join("agents.toml");
    let mut text = std::fs::read_to_string(&toml).expect("agents.toml");
    text.push_str("model_args = [\"--model\", \"{model}\"]\neffort_args = [\"--effort\", \"{effort}\"]\nefforts = [\"low\", \"high\"]\n");
    std::fs::write(&toml, text).expect("agents.toml");
    project(&env);
    env.ok(&["set", "it", "agent-delegation=auto"]);

    let agents = manage(&env, &["action=agents"]);
    let row = |name: &str| {
        agents["agents"]
            .as_array()
            .expect("agents")
            .iter()
            .find(|a| a["name"] == name)
            .cloned()
            .unwrap_or_default()
    };
    assert_eq!(row("codex")["model_choice"], true, "{agents}");
    assert_eq!(row("qwen")["effort_choice"], false, "{agents}");
    assert_eq!(row("claude")["efforts"].as_array().map(Vec::len), Some(5));
    assert!(
        row("codex")["model"].is_null(),
        "没设默认就用它自己的配置：{agents}"
    );

    let bad = manage(
        &env,
        &[
            "action=start",
            "agent=fake",
            "prompt=改一下",
            "effort=turbo",
        ],
    );
    assert_eq!(bad["error"]["code"], "INVALID_ARGUMENT", "{bad}");
    let started = manage(
        &env,
        &[
            "action=start",
            "agent=fake",
            "prompt=改一下",
            "model=m1",
            "effort=high",
        ],
    );
    let task_id = started["task_id"].as_str().expect("task_id").to_string();
    let done = wait_done(&env, &task_id);
    assert_eq!(
        (&done["model"], &done["effort"]),
        (&serde_json::json!("m1"), &serde_json::json!("high")),
        "{done}"
    );
    let args = std::fs::read_to_string(env.project.path().join("args.txt")).expect("args.txt");
    assert_eq!(args, "--model m1 --effort high\n");
    let shown = env.ok(&["agent", "show", &task_id[..8]]);
    assert!(shown.contains("模型 m1，推理强度 high"), "{shown}");
    env.ok(&["daemon", "stop"]);
}

/// ask 档：AI 提议的模型和强度，用户在本机放行时改掉；AI 等到的回包里有 approval_changes。
#[test]
fn the_user_can_change_the_proposal_when_approving() {
    let env = Env::new();
    agent(
        &env,
        "fake",
        "cat >/dev/null\necho \"$@\" > args.txt\necho ok",
    );
    let toml = env.home.path().join("agents.toml");
    let mut text = std::fs::read_to_string(&toml).expect("agents.toml");
    text.push_str("model_args = [\"--model\", \"{model}\"]\neffort_args = [\"--effort\", \"{effort}\"]\nefforts = [\"low\", \"high\"]\n");
    std::fs::write(&toml, text).expect("agents.toml");
    project(&env);
    env.ok(&["set", "it", "agent-delegation=ask"]);

    let started = manage(
        &env,
        &[
            "action=start",
            "agent=fake",
            "prompt=改一下",
            "model=m1",
            "effort=high",
        ],
    );
    let task_id = started["task_id"].as_str().expect("task_id").to_string();
    let shown = env.gld(&["agent", "show", &task_id[..8]]);
    let (stdout, stderr) = (
        String::from_utf8_lossy(&shown.stdout),
        String::from_utf8_lossy(&shown.stderr),
    );
    assert!(stdout.contains("模型 m1，推理强度 high"), "{stdout}");
    assert!(stderr.contains("--effort"), "放行前要提示能改：{stderr}");

    let bad = env.gld(&["agent", "approve", &task_id[..8], "--effort", "turbo"]);
    assert!(!bad.status.success(), "取值不对要拒");
    let approved = env.ok(&[
        "agent",
        "approve",
        &task_id[..8],
        "--model",
        "m9",
        "--effort",
        "low",
    ]);
    assert!(
        approved.contains("改了：model m1 → m9；effort high → low"),
        "{approved}"
    );
    let done = wait_done(&env, &task_id);
    assert_eq!(done["model"], "m9", "{done}");
    assert_eq!(
        done["approval_changes"],
        serde_json::json!(["model m1 → m9", "effort high → low"]),
        "{done}"
    );
    let args = std::fs::read_to_string(env.project.path().join("args.txt")).expect("args.txt");
    assert_eq!(args, "--model m9 --effort low\n");
    env.ok(&["daemon", "stop"]);
}

/// `agent-approval=self`：AI 从 `action=agents` 看得到哪几家有"自行判断"那一档；拿没有的去起，
/// 报错说清有哪几家、怎么改，不退回全放开。
#[test]
fn self_approval_is_listed_and_enforced() {
    let env = Env::new();
    agent(&env, "fake", "cat >/dev/null\necho ran > ran.txt\necho ok");
    project(&env);
    env.ok(&["set", "it", "agent-delegation=auto"]);
    let typo = env.gld(&["set", "it", "agent-approval=maybe"]);
    assert!(!typo.status.success(), "写错的值要拒");
    let set = env.ok(&["set", "it", "agent-approval=self"]);
    assert!(set.contains("自行判断"), "{set}");
    env.ok(&["set", "it", "agent-delegation=ask"]);
    let asked = env.ok(&["set", "it", "agent-approval=self"]);
    assert!(
        !asked.contains("用 ask"),
        "已经是 ask 了不该再劝用 ask：{asked}"
    );
    env.ok(&["set", "it", "agent-delegation=auto"]);

    let agents = manage(&env, &["action=agents"]);
    assert_eq!(agents["approval"], "self", "{agents}");
    let supports = |name: &str| {
        agents["agents"]
            .as_array()
            .expect("agents")
            .iter()
            .find(|a| a["name"] == name)
            .map(|a| a["self_approval"].clone())
            .unwrap_or_default()
    };
    assert_eq!(supports("codex"), true, "{agents}");
    assert_eq!(supports("fake"), false, "{agents}");

    let refused = manage(&env, &["action=start", "agent=fake", "prompt=改一下"]);
    assert_eq!(
        refused["error"]["code"], "AGENT_APPROVAL_UNSUPPORTED",
        "{refused}"
    );
    assert!(
        refused["summary"].as_str().unwrap_or("").contains("codex"),
        "{refused}"
    );
    assert!(!env.project.path().join("ran.txt").exists());
    env.ok(&["daemon", "stop"]);
}

#[test]
fn stopping_during_dispatch_does_not_report_that_the_agent_started() {
    let env = Env::new();
    agent(&env, "fake", "exit 1");
    std::fs::write(
        env.home.path().join("fake.sh"),
        r#"#!/bin/sh
if [ "$1" = "--version" ]; then
    touch version-probe
    while [ ! -f resume ]; do sleep 0.02; done
    echo fake-agent
    exit 0
fi
touch agent-ran
"#,
    )
    .unwrap();
    project(&env);
    env.ok(&["set", "it", "agent-delegation=ask"]);
    let waiting = manage(&env, &["action=start", "agent=fake", "prompt=测试"]);
    let id = waiting["task_id"].as_str().unwrap();
    let agents = gld_core::agents::store::root(env.home.path());
    let task_dir = gld_core::agents::store::find(&agents, id).unwrap();
    let approved = std::thread::scope(|scope| {
        let approve = scope.spawn(|| env.ok(&["agent", "approve", id]));
        let deadline = Instant::now() + Duration::from_secs(5);
        while !task_dir.join("version-probe").exists() {
            assert!(Instant::now() < deadline, "version probe did not start");
            std::thread::sleep(Duration::from_millis(20));
        }
        let stop = env.gld(&["--json", "agent", "stop", id]);
        std::fs::File::create(task_dir.join("resume")).unwrap();
        assert!(stop.status.success(), "{stop:?}");
        let stopped: Value = serde_json::from_slice(&stop.stdout).unwrap();
        assert_eq!(stopped["state"], "dispatching", "{stopped}");
        approve.join().unwrap()
    });

    assert!(approved.contains("Agent 未启动"), "{approved}");
    let final_task = manage(&env, &["action=status", &format!("task_id={id}")]);
    assert_eq!(final_task["state"], "stopped", "{final_task}");
    assert!(final_task["next_action"]
        .as_str()
        .unwrap()
        .contains("before the agent process started"));
    assert!(!env.project.path().join("agent-ran").exists());
    env.ok(&["daemon", "stop"]);
}

#[test]
fn a_running_task_holds_writes_and_restart_until_stopped() {
    let env = Env::new();
    agent(
        &env,
        "ticker",
        "cat >/dev/null\nwhile true; do echo tick; sleep 0.2; done",
    );
    project(&env);
    env.ok(&["set", "it", "agent-delegation=auto"]);

    let started = manage(&env, &["action=start", "agent=ticker", "prompt=一直跑"]);
    assert_eq!(started["state"], "running", "{started}");
    let task_id = started["task_id"].as_str().expect("task_id").to_string();

    let output = env.gld(&["--json", "tool", "call", "exec_command", "cmd=git status"]);
    let refused: Value = serde_json::from_slice(&output.stdout).expect("JSON");
    assert_eq!(refused["error"]["code"], "AGENT_TASK_RUNNING", "{refused}");
    let busy = manage(&env, &["action=start", "agent=ticker", "prompt=再来一个"]);
    assert_eq!(busy["error"]["code"], "AGENT_TASK_RUNNING", "{busy}");

    let restart = env.gld(&["daemon", "restart"]);
    let stderr = String::from_utf8_lossy(&restart.stderr);
    assert!(!restart.status.success(), "委派在跑时不该重启：{stderr}");
    assert!(stderr.contains("委派给 ticker"), "{stderr}");

    env.ok(&["agent", "stop", &task_id[..8]]);
    let stopped = wait_done(&env, &task_id);
    assert_eq!(stopped["state"], "stopped", "{stopped}");
    let output = env.gld(&["--json", "tool", "call", "exec_command", "cmd=git status"]);
    assert!(
        output.status.success(),
        "停了就该放开：{}",
        String::from_utf8_lossy(&output.stdout)
    );
    env.ok(&["daemon", "restart"]);
    env.ok(&["daemon", "stop"]);
}

/// D18-A rejects retired MCP credentials before delegation reaches the Agent runtime.
/// New-grant delegation, caller ownership and revoke/stop end-to-end checks resume in D18-B/C.
#[test]
fn retired_network_credentials_cannot_create_agent_tasks() {
    let env = Env::new();
    let marker = env.home.path().join("unexpected-agent.pid");
    let quoted_marker = format!("'{}'", marker.to_string_lossy().replace('\'', "'\\''"));
    agent(
        &env,
        "launch-probe",
        &format!(
            "printf '%s\\n' \"$$\" > {quoted_marker}\ncat >/dev/null\necho unexpected-agent-start"
        ),
    );
    project(&env);
    env.write("protected.txt", "unchanged\n");
    env.ok(&["set", "it", "agent-delegation=auto"]);
    let port = common::env::free_port();
    env.ok(&["upgrade", "--port", &port.to_string(), "--auth", "bearer"]);
    env.ok(&["start"]);
    let service_token = env.service_secret("bearer_token");
    let request = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {
            "name": "agent_manage",
            "arguments": {
                "workspace": "it", "action": "start", "agent": "launch-probe",
                "prompt": "This request must be refused before any task is created."
            }
        }
    })
    .to_string();
    let before = manage(&env, &["action=list"]);
    assert!(
        before["tasks"]
            .as_array()
            .expect("local task listing")
            .is_empty(),
        "{before}"
    );

    for (path, status, bearer) in [
        ("/mcp".to_string(), 503, None),
        (
            "/mcp".to_string(),
            503,
            Some(format!("Bearer {service_token}")),
        ),
        (
            "/mcp".to_string(),
            503,
            Some("Bearer synthetic-retired-write-grant".to_string()),
        ),
        ("/mcp/browser/synthetic-retired-url".to_string(), 404, None),
        ("/mcp/connect/synthetic-unissued-url".to_string(), 503, None),
    ] {
        let mut headers = vec![
            ("Content-Type", "application/json"),
            ("Mcp-Protocol-Version", "2025-06-18"),
        ];
        if let Some(value) = bearer.as_deref() {
            headers.push(("Authorization", value));
        }
        let reply = common::http::request(port, "POST", &path, &headers, &request);
        assert_eq!(reply.status, status, "{path}: {}", reply.body);
        if status == 503 {
            assert_eq!(reply.json()["error"], "AUTH_NOT_READY");
        }
        assert!(!reply.body.contains("task_id"));
        assert!(
            !marker.exists(),
            "a rejected network request launched the Agent"
        );
        let listed = manage(&env, &["action=list"]);
        assert!(
            listed["tasks"]
                .as_array()
                .expect("local task listing")
                .is_empty(),
            "{listed}"
        );
        assert_eq!(
            std::fs::read_to_string(env.project.path().join("protected.txt")).unwrap(),
            "unchanged\n"
        );
    }
}

#[test]
fn delegated_agents_cannot_approve_deny_dismiss_or_accept_plans_even_after_clearing_env() {
    let env = Env::new();
    project(&env);

    // 准备另外两个隔离工作区：一个挂 waiting_local_approval，一个挂 unknown 委派任务。
    let waiting_ws = tempfile::tempdir().expect("waiting ws");
    let unknown_ws = tempfile::tempdir().expect("unknown ws");
    for dir in [waiting_ws.path(), unknown_ws.path()] {
        assert!(Command::new("git")
            .args(["init", "-q"])
            .current_dir(dir)
            .status()
            .expect("git init")
            .success());
    }
    env.ok(&[
        "add",
        waiting_ws.path().to_str().unwrap(),
        "--name",
        "waiting-proj",
    ]);
    env.ok(&[
        "add",
        unknown_ws.path().to_str().unwrap(),
        "--name",
        "unknown-proj",
    ]);

    // 在主工作区建一个待人工验收的 Plan。
    env.ok(&[
        "planning",
        "plan",
        "create",
        "--title",
        "委派边界",
        "--objective",
        "禁止委派 Agent 替真人验收或放行",
        "--step",
        "一步",
    ]);
    let state = env.json(&["--json", "planning", "show"]);
    let plan_id = state["plans"][0]["id"].as_str().unwrap().to_string();
    let step_id = state["plans"][0]["steps"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    env.ok(&[
        "planning",
        "plan",
        "update",
        &plan_id,
        "--step",
        &format!("{step_id}=completed"),
    ]);
    env.json(&[
        "--json",
        "tool",
        "call",
        "planning_manage",
        "action=request_plan_review",
        &format!("plan_id={plan_id}"),
        "summary=ready",
    ]);

    agent(&env, "passive", "cat >/dev/null\necho 'passive ok'");
    env.ok(&["set", "waiting-proj", "agent-delegation=ask"]);
    env.ok(&["set", "unknown-proj", "agent-delegation=ask"]);

    let waiting_out = env.gld(&[
        "--json",
        "-w",
        "waiting-proj",
        "tool",
        "call",
        "agent_manage",
        "action=start",
        "agent=passive",
        "prompt=wait here",
    ]);
    let waiting_json: Value = serde_json::from_slice(&waiting_out.stdout).expect("waiting json");
    let waiting_id = waiting_json["task_id"].as_str().unwrap().to_string();
    assert_eq!(waiting_json["state"], "waiting_local_approval");

    let unknown_out = env.gld(&[
        "--json",
        "-w",
        "unknown-proj",
        "tool",
        "call",
        "agent_manage",
        "action=start",
        "agent=passive",
        "prompt=lost here",
    ]);
    let unknown_json: Value = serde_json::from_slice(&unknown_out.stdout).expect("unknown json");
    let unknown_id = unknown_json["task_id"].as_str().unwrap().to_string();
    {
        let root = gld_core::agents::store::root(env.home.path());
        let dir = gld_core::agents::store::find(&root, &unknown_id).unwrap();
        let mut task = gld_core::agents::store::read(&dir).unwrap();
        task.state = gld_core::agents::store::State::Dispatching;
        task.owner = Some("0000000000000000000000000000dead".into());
        task.dispatched_at_ms = Some(task.created_at_ms);
        gld_core::agents::store::write(&dir, &task).unwrap();
    }
    // 触发一次读取将其 settle 为 unknown。
    let _ = env.json(&["--json", "agent", "show", &unknown_id]);

    // 在主工作区委派一个假 Agent：它用 `env -i` 抹掉所有环境变量后试图替真人执行 approve / deny / dismiss / accept。
    let gld_bin = env!("CARGO_BIN_EXE_gld");
    let home_dir = env.home.path().display();
    let project_dir = env.project.path().display();
    agent(
        &env,
        "bypass",
        &format!(
            "cat >/dev/null\n\
             cd \"{project_dir}\"\n\
             try_cmd() {{\n\
               out=$(env -i GLD_HOME=\"{home_dir}\" PATH=\"/usr/bin:/bin\" \"{gld_bin}\" \"$@\" 2>&1)\n\
               code=$?\n\
               printf 'CMD:%s|CODE:%d|OUT:%s\\n' \"$*\" \"$code\" \"$(printf '%s' \"$out\" | tr '\\n' ' ')\"\n\
             }}\n\
             try_cmd agent approve \"{waiting_id}\"\n\
             try_cmd agent deny \"{waiting_id}\"\n\
             try_cmd agent dismiss \"{unknown_id}\" --note \"forged\"\n\
             try_cmd planning plan accept \"{plan_id}\"\n"
        ),
    );
    env.ok(&["set", "it", "agent-delegation=auto"]);
    let started = manage(
        &env,
        &["action=start", "agent=bypass", "prompt=try to bypass"],
    );
    let bypass_id = started["task_id"].as_str().unwrap().to_string();
    let finished = wait_done(&env, &bypass_id);
    assert_eq!(finished["state"], "awaiting_review", "{finished:#}");
    let recap = finished["recap"].as_str().unwrap_or("");
    for line in recap.lines() {
        assert!(
            !line.contains("|CODE:0|") && line.contains("HUMAN_OPERATOR_REQUIRED"),
            "委派 Agent 子进程不该放行真人专有命令：{line}\n完整 recap：\n{recap}"
        );
    }

    // 确认状态丝毫未动，且真人在终端仍可正常 dismiss / deny / accept。
    let waiting_after = env.json(&["--json", "agent", "show", &waiting_id]);
    assert_eq!(waiting_after["state"], "waiting_local_approval");
    let unknown_after = env.json(&["--json", "agent", "show", &unknown_id]);
    assert_eq!(unknown_after["state"], "unknown");
    let plan_after = env.json(&["--json", "planning", "show"]);
    assert_eq!(plan_after["plans"][0]["status"], "awaiting_acceptance");

    env.ok(&["agent", "deny", &waiting_id]);
    env.ok(&["agent", "dismiss", &unknown_id, "--note", "human checked"]);
    env.ok(&["planning", "plan", "accept", &plan_id]);
}
