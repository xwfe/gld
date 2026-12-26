//! 另外两条"接客户端"的路：GPT Actions 和全局入口。
//!
//! MCP 服务那条路有 oauth_connector_flow 盯着，这两条之前只有单元测试。
//! 它们的失败方式都很难查：
//!
//! - Actions（RFC-0004 之后唯一还按项目起的线路）：自定义 GPT 是照着
//!   `/openapi.json` 生成调用的。文档里少一个 security、servers 写的是 127.0.0.1，
//!   GPT 那边只会说"调用失败"，本机 curl 却一切正常，因为 curl 不看文档。
//! - 全局入口（旧的共享入口）：按 `/w/<id>` 和 `/hub` 分流。路由错了就是把请求
//!   转给了别人的项目——这种错误不会报错，只会读到别人的文件。

mod common;

use std::time::Duration;

use common::env::{free_port, Env};
use common::http::{get, post_json};

/// Actions 服务：文档能被 GPT 导入，接口按 API Key 认证。
#[test]
fn actions_service_serves_an_importable_openapi_and_enforces_the_api_key() {
    let env = Env::new();
    env.write("note.txt", "actions-e2e-marker\n");
    let port = free_port();
    env.ok(&["add", ".", "--name", "act"]);
    env.ok(&["set", "act", &format!("actions.port={port}")]);
    env.ok(&["start", "-s", "actions"]);

    let health = get(port, "/health").json();
    assert_eq!(health["ok"], true);
    assert_eq!(
        health["auth_type"], "api_key",
        "新项目的 Actions 默认用 API Key"
    );
    let tools_loaded = health["tools_loaded"].as_u64().unwrap_or(0);
    assert!(tools_loaded > 0, "一个工具都没装上：{health}");

    let doc = get(port, "/openapi.json").json();
    assert_eq!(doc["openapi"], "3.1.0");
    assert_eq!(
        doc["servers"][0]["url"],
        format!("http://127.0.0.1:{port}"),
        "没配公网时，文档里的 servers 应当就是本机地址"
    );

    let paths = doc["paths"].as_object().expect("paths");
    assert_eq!(
        paths.len() as u64,
        tools_loaded,
        "/health 报的工具数应当就是文档里的接口数"
    );
    for (path, item) in paths {
        let operation = &item["post"];
        assert!(
            operation["operationId"].is_string(),
            "{path} 缺 operationId，GPT 靠它给函数命名"
        );
        assert_eq!(
            operation["security"][0]["bearerAuth"],
            serde_json::json!([]),
            "{path} 没声明 security，GPT 就不会带 Authorization 头"
        );
        assert!(
            operation["x-openai-isConsequential"].is_boolean(),
            "{path} 缺 x-openai-isConsequential，GPT 会对每次调用都弹确认"
        );
    }
    assert!(
        doc["components"]["securitySchemes"]["bearerAuth"]["scheme"] == "bearer",
        "securitySchemes 对不上：{}",
        doc["components"]["securitySchemes"]
    );

    // 自定义 GPT 要求填一个隐私政策地址，服务自带一页。
    assert_eq!(get(port, "/privacy").status, 200);

    // 认证：没 Key、错 Key 都得挡住，对的 Key 才真的执行工具。
    let key = env.json(&[
        "--json",
        "secret",
        "ls",
        "actions_api_key",
        "--reveal",
        "-w",
        "act",
    ])["value"]
        .as_str()
        .expect("actions_api_key")
        .to_string();
    let body = r#"{"path":"note.txt"}"#;
    assert_eq!(
        post_json(port, "/actions/read_file", body, None).status,
        401
    );
    assert_eq!(
        post_json(port, "/actions/read_file", body, Some("wrong-key")).status,
        401
    );
    let called = post_json(port, "/actions/read_file", body, Some(&key));
    assert_eq!(called.status, 200, "带对 Key 也调不通：{}", called.body);
    assert!(
        called.body.contains("actions-e2e-marker"),
        "没读到项目里的文件：{}",
        called.body
    );

    // 换成 OAuth：文档也得跟着换，否则 GPT 不知道要走授权流程，一样次次 401。
    env.ok(&["set", "actions.auth=oauth"]);
    env.ok(&["restart", "-s", "actions"]);
    let doc = get(port, "/openapi.json").json();
    let flow = &doc["components"]["securitySchemes"]["oauthAuth"]["flows"]["authorizationCode"];
    assert_eq!(
        flow["authorizationUrl"],
        format!("http://127.0.0.1:{port}/oauth/authorize"),
        "OAuth 模式下文档要给出授权端点：{}",
        doc["components"]["securitySchemes"]
    );
    assert_eq!(
        doc["paths"]["/actions/read_file"]["post"]["security"],
        serde_json::json!([{ "oauthAuth": [] }])
    );
    // 服务端也确实换成要 OAuth token 了：原来的 API Key 不再好使。
    assert_eq!(
        post_json(port, "/actions/read_file", body, Some(&key)).status,
        401,
        "换成 OAuth 后旧的 API Key 不该还能用"
    );

    env.ok(&["stop"]);
}

/// GPT Actions 有自己的 `actions.command-policy`：默认仍拦白名单外命令，
/// 设成 all 后同一条命令能跑，并在回包里注明绕过了哪道关。
#[cfg(unix)]
#[test]
fn actions_command_policy_all_runs_commands_the_default_policy_would_deny() {
    let env = Env::new();
    let port = free_port();
    env.ok(&["add", ".", "--name", "act-all"]);
    env.ok(&["set", "act-all", &format!("actions.port={port}")]);
    env.ok(&["start", "-s", "actions"]);
    let key = env.json(&[
        "--json",
        "secret",
        "ls",
        "actions_api_key",
        "--reveal",
        "-w",
        "act-all",
    ])["value"]
        .as_str()
        .expect("actions_api_key")
        .to_string();
    let command = r#"{"argv":["sh","-c","echo actions-all"],"yield_time_ms":30000}"#;

    let denied = post_json(port, "/actions/exec_command", command, Some(&key));
    assert_eq!(denied.status, 422, "默认关卡该拦 sh：{}", denied.body);
    assert!(
        denied.body.contains("command_not_allowlisted"),
        "{}",
        denied.body
    );

    // 字段名大小写不敏感、`_` 当 `-`：别名也要照样放行并打风险提示。
    let warned = env.ok(&["set", "act-all", "ACTIONS.COMMAND_POLICY=all"]);
    assert!(
        warned.contains("GPT Actions") && warned.contains("actions.command-policy=guarded"),
        "打开时要说风险和怎么改回来：{warned}"
    );
    env.ok(&["restart", "-s", "actions"]);

    let ran = post_json(port, "/actions/exec_command", command, Some(&key));
    assert_eq!(ran.status, 200, "放开后该能跑：{}", ran.body);
    let result = ran.json();
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(
        result["structured_content"]["policy_bypassed"]["rule"], "command_not_allowlisted",
        "{result}"
    );
    assert!(result.to_string().contains("actions-all"), "{result}");

    env.ok(&["stop", "-s", "actions"]);
}

/// 工作区 MCP 走全局入口时，OAuth 发现链接同样跟当前入口地址走，不能停在监听器启动时的旧地址。
#[test]
fn workspace_oauth_discovery_follows_the_current_gateway_address() {
    let env = Env::new();
    create_oauth_grant(&env);
    let gateway_port = free_port();
    let id = env.json(&["--json", "add", ".", "--name", "gw"])[0]["id"]
        .as_str()
        .expect("project id")
        .to_string();
    env.ok(&[
        "gateway",
        "set",
        "--enabled",
        "true",
        "--tunnel",
        "off",
        "--public-url",
        "https://gw-one.example.com",
        "--port",
        &gateway_port.to_string(),
    ]);
    // 工作区走全局入口的字段已从 `gld set` 退役（D18 只有服务有公网入口），
    // 老配置里还在用：停掉守护进程直接改数据文件，造一份老配置。
    env.ok(&["daemon", "stop"]);
    route_workspace_through_gateway(&env, &id);
    env.ok(&["gateway", "start"]);

    assert_workspace_discovery(gateway_port, &id, "https://gw-one.example.com");

    // 只重启入口、不重启工作区服务：发现地址必须已经是 gw-two。
    env.ok(&[
        "gateway",
        "set",
        "--public-url",
        "https://gw-two.example.com",
    ]);
    env.ok(&["gateway", "start"]);
    assert_workspace_discovery(gateway_port, &id, "https://gw-two.example.com");
}

/// `/w/<id>` 的 401 发现指针、issuer、resource 都按入口公网地址拼。
fn assert_workspace_discovery(gateway_port: u16, id: &str, gateway_base: &str) {
    let base = format!("{gateway_base}/w/{id}");
    // 工作区监听器是刚起的，先等它应答再打 POST，免得撞上 502 的启动窗口。
    let issuer_path = format!("/.well-known/oauth-authorization-server/w/{id}");
    let issuer = wait_for_get(gateway_port, &issuer_path);
    assert_eq!(issuer.status, 200, "{}", issuer.body);
    assert_eq!(
        issuer.json()["issuer"],
        serde_json::json!(base),
        "{}",
        issuer.body
    );

    let challenge = post_json(
        gateway_port,
        &format!("/w/{id}/mcp"),
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#,
        None,
    );
    assert_eq!(challenge.status, 401, "{}", challenge.body);
    let expected_metadata =
        format!("{gateway_base}/.well-known/oauth-protected-resource/w/{id}/mcp");
    assert!(
        challenge
            .header("www-authenticate")
            .is_some_and(|value| value.contains(&expected_metadata)),
        "401 的 resource_metadata 应指向 {expected_metadata}：{}",
        challenge.header("www-authenticate").unwrap_or("")
    );

    let resource = get(
        gateway_port,
        &format!("/.well-known/oauth-protected-resource/w/{id}/mcp"),
    );
    assert_eq!(resource.status, 200, "{}", resource.body);
    assert_eq!(
        resource.json()["resource"],
        serde_json::json!(format!("{base}/mcp")),
        "{}",
        resource.body
    );
}

/// 把项目的 MCP 服务标成走全局入口（老配置形状），并让守护进程启动时把它恢复起来——
/// D18 之后 `gld set`/`gld start` 都不再管工作区 MCP 服务，只剩这条老路还在。
/// 必须在守护进程停着时改：它内存里拿着整份数据，起来后会整份覆盖回去。
fn route_workspace_through_gateway(env: &Env, id: &str) {
    let path = env.home.path().join("data").join("profiles.json");
    let raw = std::fs::read_to_string(&path).expect("read profiles.json");
    let mut data: serde_json::Value = serde_json::from_str(&raw).expect("parse profiles.json");
    let profile = data["profiles"]
        .as_array_mut()
        .expect("profiles array")
        .iter_mut()
        .find(|profile| profile["id"].as_str() == Some(id))
        .expect("workspace profile");
    profile["tunnel"]["use_global_gateway"] = serde_json::json!(true);
    data["restore_runtime_state_on_launch"] = serde_json::json!(true);
    data["restore_mcp_workspace_ids"] = serde_json::json!([id]);
    std::fs::write(
        &path,
        serde_json::to_string_pretty(&data).expect("serialize"),
    )
    .expect("write profiles.json");
}

/// 没有任何 grant 时网络授权是 503 而不是 401；建一条 OAuth grant 才能走到发现流程。
fn create_oauth_grant(env: &Env) {
    use gld_core::auth::{
        AccessStore, CredentialKind, GrantCreation, GrantPermissions, ProjectScope,
    };
    let store = AccessStore::open_in(env.home.path()).expect("access store");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_secs();
    store
        .create_grant(
            GrantCreation {
                name: "chat-client".into(),
                scope: ProjectScope::AllProjects,
                permissions: GrantPermissions::default(),
                kind: CredentialKind::OAuth,
                ttl: None,
                allowed_origins: vec![],
            },
            now,
        )
        .expect("create grant");
}

/// 全局入口：按 `/w/<项目 id>/actions` 和 `/hub` 分流，没接入的不该被转发。
#[test]
fn global_gateway_routes_only_what_opted_in() {
    let env = Env::new();
    let service_port = free_port();
    let actions_port = free_port();
    let gateway_port = free_port();
    let id = env.json(&["--json", "add", ".", "--name", "gw"])[0]["id"]
        .as_str()
        .expect("project id")
        .to_string();
    env.ok(&["set", "gw", &format!("actions.port={actions_port}")]);
    env.ok(&[
        "upgrade",
        "--port",
        &service_port.to_string(),
        "--auth",
        "oauth",
    ]);
    env.ok(&["start"]);

    env.ok(&[
        "gateway",
        "set",
        "--enabled",
        "true",
        "--port",
        &gateway_port.to_string(),
        // 公网地址在测试里填一个假的就够：要验的是 gld 拼给用户的路径对不对，
        // 不是这个域名真的能解析。
        "--public-url",
        "https://gw.example.com",
    ]);
    env.ok(&["gateway", "start"]);
    assert_eq!(get(gateway_port, "/health").json()["ok"], true);

    // 服务还没接入全局入口：`/hub` 存在，但不该把请求转过去。
    let list_tools = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;
    let not_routed = post_json(gateway_port, "/hub/mcp", list_tools, None);
    assert_eq!(not_routed.status, 404, "{}", not_routed.body);
    assert!(
        not_routed.body.contains("not routed"),
        "拒绝的理由应当是没接入，实际：{}",
        not_routed.body
    );

    // 项目的 Actions 也一样：没接入就不转，理由要分清是"没接入"还是"找不到"。
    let actions_path = format!("/w/{id}/actions/openapi.json");
    env.ok(&["start", "-s", "actions"]);
    let not_routed = get(gateway_port, &actions_path);
    assert_eq!(not_routed.status, 404, "{}", not_routed.body);
    assert!(
        not_routed.body.contains("not routed"),
        "{}",
        not_routed.body
    );

    // 接入后文档里的 servers 必须换成公网路径——否则 GPT 导入的是
    // http://127.0.0.1:<port>，它根本打不到。
    env.ok(&["set", "gw", "actions.global-gateway=true"]);
    let routed = wait_for_get(gateway_port, &actions_path);
    assert_eq!(routed.status, 200, "接入后应当能路由：{}", routed.body);
    assert_eq!(
        routed.json()["servers"][0]["url"],
        format!("https://gw.example.com/w/{id}/actions")
    );
    assert_eq!(
        connect_openapi_url(&env),
        format!("https://gw.example.com/w/{id}/actions/openapi.json")
    );

    // 不存在的项目不能穿透。
    let unknown = get(
        gateway_port,
        "/w/00000000000000000000000000000000/actions/openapi.json",
    );
    assert_eq!(unknown.status, 404, "未知项目必须 404：{}", unknown.body);
    assert!(
        unknown.body.contains("workspace not found"),
        "未知项目的理由应当是找不到，实际：{}",
        unknown.body
    );

    env.ok(&["gateway", "stop"]);
    env.ok(&["stop"]);
}

/// `gateway set --frp-profile` 收的写法要和别处一模一样。
///
/// 用户在 `gld frp add --name 公司` 里给的是名字，`gld share --tunnel frp:公司`
/// 也认名字。网关这边以前只认 32 位 id：同一个名字在一处能用、在另一处报
/// "没有名为「公司」的 FRP 配置"，而报错还建议你去 `gld frp add` 再建一个。
#[test]
fn the_gateway_takes_an_frp_profile_by_name_just_like_a_workspace_does() {
    let env = Env::new();
    env.ok(&[
        "frp",
        "add",
        "--name",
        "公司",
        "--server",
        "frp.example.com",
        "--port",
        "7000",
    ]);
    let id = env.json(&["--json", "frp", "list"])[0]["id"]
        .as_str()
        .expect("frp profile id")
        .to_string();

    // 名称。
    env.ok(&["gateway", "set", "--tunnel", "frp", "--frp-profile", "公司"]);
    assert_eq!(
        gateway_frp_profile(&env),
        id,
        "按名称给的时候，存下来的应当是解析后的 id"
    );

    // id 前缀（≥4 位，和项目 selector 同一个口径）。
    env.ok(&["gateway", "set", "--frp-profile", &id[..4]]);
    assert_eq!(gateway_frp_profile(&env), id);

    // 完整 id 当然也认。
    env.ok(&["gateway", "set", "--frp-profile", &id]);
    assert_eq!(gateway_frp_profile(&env), id);

    // 填错的名字必须当场拒，并且把有哪些可选直接列出来——否则要等到
    // `gateway start` 才发现，那时的报错只说隧道起不来。
    let rejected = env.gld(&["gateway", "set", "--frp-profile", "不存在"]);
    assert!(
        !rejected.status.success(),
        "不存在的 FRP 配置不该被静默接受"
    );
    let message = String::from_utf8_lossy(&rejected.stderr);
    assert!(
        message.contains("没有名为「不存在」"),
        "报错要点名是哪个值不对：{message}"
    );
    assert!(
        message.contains("公司") && message.contains(&id),
        "报错里要能直接看到已有的配置，不用再跑 gld frp list：{message}"
    );
    assert_eq!(
        gateway_frp_profile(&env),
        id,
        "被拒的那次不能把原来的值改掉"
    );

    // 改别的字段不受牵连：命令行是"读旧配置→改给出的项→整体发回"，
    // frp_profile_id 每次都原样带上。要是每次都重新校验，一个已经失效的
    // FRP 配置会连改端口都失败，而用户根本没碰那个字段。
    //
    // 失效是真会发生的：`frp remove` 平时会拦住还被引用的配置（报错里就点名
    // 全局入口），但 `--force` 是它自己给的出路，走完就留下一个悬空引用。
    env.ok(&["frp", "remove", &id, "--force"]);
    env.ok(&["gateway", "set", "--port", "28999"]);
    assert_eq!(
        env.json(&["--json", "gateway", "ls"])["config"]["localPort"],
        28999,
        "一个失效的 frp-profile 不该拖累无关字段"
    );
}

/// 字段名取不到时直接把整段打出来：`unwrap_or_default()` 会把"字段改名了"
/// 变成一句"期望 abc 实际空字符串"，查起来要重跑一遍才知道是断言写错了。
fn gateway_frp_profile(env: &Env) -> String {
    let show = env.json(&["--json", "gateway", "ls"]);
    show["config"]["frpProfileId"]
        .as_str()
        .unwrap_or_else(|| panic!("gateway ls 里没有 config.frpProfileId：{show}"))
        .to_string()
}

fn connect_openapi_url(env: &Env) -> String {
    env.json(&["--json", "ls", "gw"])["actions"]["openapiUrl"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// 改配置到入口按新配置转发之间可能有一小段延迟，等它一会儿。
fn wait_for_get(port: u16, path: &str) -> common::http::Reply {
    let mut last = get(port, path);
    for _ in 0..50 {
        if last.status == 200 {
            return last;
        }
        std::thread::sleep(Duration::from_millis(100));
        last = get(port, path);
    }
    last
}

/// Actions 和本机命令行是两个主体：经 Actions 起的命令，`gld tool call list_runs` 列不到，
/// 反过来也一样；Actions 列得到自己的，给的 output_ref 读得回输出。
///
/// 以前 Actions 调工具不带身份，落到和命令行同一个 `local` 主体上，有了 list_runs 就能直接
/// 列出本机起过的全部命令（独立审查发现）。这条也顺带跑了一遍 Actions 线路上真起进程的工具：
/// 以前只测过 read_file，不经过工具内核里的 block_on。
#[cfg(unix)]
#[test]
fn actions_and_the_local_cli_do_not_see_each_others_runs() {
    use std::os::unix::fs::PermissionsExt;
    let env = Env::new();
    env.write("hello", "#!/bin/sh\necho from-actions\n");
    env.write("local", "#!/bin/sh\necho from-cli\n");
    for name in ["hello", "local"] {
        std::fs::set_permissions(
            env.project.path().join(name),
            std::fs::Permissions::from_mode(0o755),
        )
        .expect("chmod");
    }
    let port = free_port();
    env.ok(&["add", ".", "--name", "act"]);
    env.ok(&["set", "act", &format!("actions.port={port}")]);
    env.ok(&["start", "-s", "actions"]);
    let key = env.json(&[
        "--json",
        "secret",
        "ls",
        "actions_api_key",
        "--reveal",
        "-w",
        "act",
    ])["value"]
        .as_str()
        .expect("actions_api_key")
        .to_string();

    let ran = post_json(
        port,
        "/actions/exec_command",
        r#"{"cmd":"./hello","yield_time_ms":10000}"#,
        Some(&key),
    );
    assert_eq!(ran.status, 200, "经 Actions 跑命令失败：{}", ran.body);
    assert!(ran.body.contains("from-actions"), "{}", ran.body);
    let local = env.json(&[
        "--json",
        "tool",
        "call",
        "exec_command",
        "cmd=./local",
        common::env::UNTIL_EXIT,
    ]);
    assert_eq!(local["exit_code"], 0, "{local}");

    let from_cli = env.json(&["--json", "tool", "call", "list_runs"]);
    assert_eq!(
        from_cli["total"], 1,
        "命令行列到了 Actions 的命令：{from_cli}"
    );
    assert_eq!(from_cli["runs"][0]["command"], "./local", "{from_cli}");

    let listed = post_json(port, "/actions/list_runs", "{}", Some(&key));
    assert_eq!(listed.status, 200, "{}", listed.body);
    let listed: serde_json::Value = serde_json::from_str(&listed.body).expect("json");
    let runs = &listed["structured_content"];
    assert_eq!(runs["total"], 1, "Actions 列到了命令行的命令：{runs}");
    assert_eq!(runs["runs"][0]["command"], "./hello", "{runs}");

    // 身份隔离不能证明发生了转发：宿主在本地执行也能保留 Actions 身份。
    let status = env.json(&["--json", "daemon", "upgrade", "status"]);
    let generations = status["generations"].as_array().expect("执行代列表");
    assert_eq!(generations.len(), 1, "{status}");
    let generation_pid = generations[0]["pid"].as_u64().expect("执行代 PID");
    assert_eq!(
        runs["runs"][0]["started_by_gld_pid"].as_u64(),
        Some(generation_pid),
        "Actions 命令没有在执行代运行：{runs}"
    );
    assert_eq!(
        from_cli["runs"][0]["started_by_gld_pid"].as_u64(),
        Some(generation_pid),
        "CLI 命令没有在同一执行代运行：{from_cli}"
    );

    let output_ref = runs["runs"][0]["output_refs"]["stdout"]
        .as_str()
        .expect("output_ref");
    let read = post_json(
        port,
        "/actions/read_output",
        &format!(r#"{{"output_ref":"{output_ref}"}}"#),
        Some(&key),
    );
    assert!(read.body.contains("from-actions"), "{}", read.body);

    env.ok(&["stop"]);
}

/// Actions OAuth 发现地址（well-known、授权页）每次请求按当前配置重算，不重启监听器；
/// 换地址前签发的 access token 仍继续有效（受众按 workspace_id 绑定，与 URL 无关）。
#[test]
fn actions_oauth_discovery_follows_current_config_without_restart() {
    #[allow(unused_mut)]
    let mut env = Env::new();
    #[cfg(unix)]
    env.fake_binary("cloudflared", "#!/bin/sh\nexit 1\n");
    env.write("note.txt", "actions-oauth-refresh\n");
    let gateway_port = free_port();
    let actions_port = free_port();
    let id = env.json(&["--json", "add", ".", "--name", "act-oauth"])[0]["id"]
        .as_str()
        .expect("project id")
        .to_string();
    env.ok(&[
        "set",
        "act-oauth",
        &format!("actions.port={actions_port}"),
        "actions.auth=oauth",
        "actions.global-gateway=true",
    ]);
    env.ok(&[
        "gateway",
        "set",
        "--enabled",
        "true",
        "--tunnel",
        "off",
        "--public-url",
        "https://gw-one.example.com",
        "--port",
        &gateway_port.to_string(),
    ]);
    env.ok(&["gateway", "start"]);
    env.ok(&["start", "-s", "actions"]);

    let gw_one_base = format!("https://gw-one.example.com/w/{id}/actions");
    assert_actions_oauth_metadata(
        gateway_port,
        &format!("/.well-known/oauth-authorization-server/w/{id}/actions"),
        &gw_one_base,
    );

    // 在 gw-one 下走完整 PKCE 拿到 access token，核对换地址后仍可用。
    let password = env.json(&[
        "--json",
        "secret",
        "ls",
        "actions_oauth_password",
        "--reveal",
        "-w",
        "act-oauth",
    ])["value"]
        .as_str()
        .expect("actions_oauth_password")
        .to_string();
    let (client_id, old_token) = actions_oauth_token(actions_port, &password);
    let body = r#"{"path":"note.txt"}"#;
    let before = post_json(actions_port, "/actions/read_file", body, Some(&old_token));
    assert_eq!(before.status, 200, "{}", before.body);

    // 换全局入口地址，只重启网关、不重启 Actions 监听器。
    env.ok(&[
        "gateway",
        "set",
        "--public-url",
        "https://gw-two.example.com",
    ]);
    env.ok(&["gateway", "start"]);

    let gw_two_base = format!("https://gw-two.example.com/w/{id}/actions");
    assert_actions_oauth_metadata(
        gateway_port,
        &format!("/.well-known/oauth-authorization-server/w/{id}/actions"),
        &gw_two_base,
    );
    let (_, challenge) = common::oauth::pkce();
    let authorize_page = get(
        actions_port,
        &format!(
            "/oauth/authorize?response_type=code&client_id={}&redirect_uri={}&code_challenge={challenge}&code_challenge_method=S256&state=s",
            common::http::urlencode(&client_id),
            common::http::urlencode(common::oauth::REDIRECT),
        ),
    );
    assert_eq!(authorize_page.status, 200, "{}", authorize_page.body);
    assert!(
        authorize_page.body.contains(&gw_two_base),
        "授权页应显示新地址 {gw_two_base}：{}",
        authorize_page.body
    );

    // 换地址后未带凭据仍返回 401，旧地址签发的 access token 仍有效。
    assert_eq!(
        post_json(actions_port, "/actions/read_file", body, None).status,
        401
    );
    let after = post_json(actions_port, "/actions/read_file", body, Some(&old_token));
    assert_eq!(
        after.status, 200,
        "旧地址签发的 token 换地址后应继续有效：{}",
        after.body
    );

    // 关掉全局入口，不重启监听器：发现链接按请求 Host / 转发头生成，不再指旧网关。
    env.ok(&["gateway", "set", "--enabled", "false"]);
    assert_actions_oauth_metadata(
        actions_port,
        "/.well-known/oauth-authorization-server",
        &format!("http://127.0.0.1:{actions_port}"),
    );
    let forwarded = common::http::request(
        actions_port,
        "GET",
        "/.well-known/oauth-authorization-server",
        &[
            ("X-Forwarded-Proto", "https"),
            ("X-Forwarded-Host", "proxy.example.com"),
        ],
        "",
    );
    assert_eq!(forwarded.status, 200, "{}", forwarded.body);
    assert_eq!(forwarded.json()["issuer"], "https://proxy.example.com");

    // 临时隧道写回新的 actions.public_url 后，不重启监听器直接读到现值。
    env.ok(&[
        "set",
        "act-oauth",
        "actions.global-gateway=false",
        "actions.tunnel=cf",
        "actions.public-url=https://quick-new.trycloudflare.com",
    ]);
    assert_actions_oauth_metadata(
        actions_port,
        "/.well-known/oauth-authorization-server",
        "https://quick-new.trycloudflare.com",
    );

    env.ok(&["stop", "-s", "actions"]);
}

fn assert_actions_oauth_metadata(port: u16, path: &str, expected_base: &str) {
    let reply = wait_for_get(port, path);
    assert_eq!(reply.status, 200, "{}", reply.body);
    let meta = reply.json();
    assert_eq!(meta["issuer"], expected_base, "{}", reply.body);
    assert_eq!(
        meta["authorization_endpoint"],
        format!("{expected_base}/oauth/authorize"),
        "{}",
        reply.body
    );
    assert_eq!(
        meta["token_endpoint"],
        format!("{expected_base}/oauth/token"),
        "{}",
        reply.body
    );
    assert_eq!(
        meta["registration_endpoint"],
        format!("{expected_base}/register"),
        "{}",
        reply.body
    );
}

fn actions_oauth_token(actions_port: u16, password: &str) -> (String, String) {
    let registered = post_json(
        actions_port,
        "/register",
        &serde_json::json!({
            "redirect_uris": [common::oauth::REDIRECT],
            "client_name": "actions-test",
            "token_endpoint_auth_method": "none",
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
        })
        .to_string(),
        None,
    );
    assert_eq!(registered.status, 201, "{}", registered.body);
    let client_id = registered.json()["client_id"]
        .as_str()
        .expect("client_id")
        .to_string();
    let (verifier, challenge) = common::oauth::pkce();
    let granted = common::oauth::authorize(
        actions_port,
        "/oauth/authorize",
        &client_id,
        &challenge,
        password,
    );
    assert_eq!(granted.status, 303, "{}", granted.body);
    let code = common::http::query_param(granted.header("location").unwrap_or_default(), "code");
    let exchanged = common::http::post_form(
        actions_port,
        "/oauth/token",
        &[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", common::oauth::REDIRECT),
            ("client_id", &client_id),
            ("code_verifier", &verifier),
        ],
    );
    assert_eq!(exchanged.status, 200, "{}", exchanged.body);
    let access = exchanged.json()["access_token"]
        .as_str()
        .expect("access_token")
        .to_string();
    (client_id, access)
}

/// `/openapi.json` 的 `servers` 和 OAuth 端点每次请求按当前配置重算（不重启监听器）；
/// `api_key` 模式不出现 OAuth scheme，`servers` 同样跟随变化，`/health` 的 `tools_loaded` 不受影响。
#[test]
fn actions_openapi_follows_current_config_without_restart() {
    #[allow(unused_mut)]
    let mut env = Env::new();
    #[cfg(unix)]
    env.fake_binary("cloudflared", "#!/bin/sh\nexit 1\n");
    let gateway_port = free_port();
    let oauth_port = free_port();
    let api_key_port = free_port();

    let ws_oauth = env.project.path().join("ws-oauth");
    let ws_key = env.project.path().join("ws-key");
    std::fs::create_dir_all(&ws_oauth).expect("ws-oauth");
    std::fs::create_dir_all(&ws_key).expect("ws-key");

    let oauth_id = env.json(&[
        "--json",
        "add",
        ws_oauth.to_str().unwrap(),
        "--name",
        "oa-doc",
    ])[0]["id"]
        .as_str()
        .expect("oauth_id")
        .to_string();
    let key_id = env.json(&[
        "--json",
        "add",
        ws_key.to_str().unwrap(),
        "--name",
        "ak-doc",
    ])[0]["id"]
        .as_str()
        .expect("key_id")
        .to_string();

    env.ok(&[
        "set",
        "oa-doc",
        &format!("actions.port={oauth_port}"),
        "actions.auth=oauth",
        "actions.global-gateway=true",
    ]);
    env.ok(&[
        "set",
        "ak-doc",
        &format!("actions.port={api_key_port}"),
        "actions.auth=api_key",
        "actions.global-gateway=true",
    ]);
    env.ok(&[
        "gateway",
        "set",
        "--enabled",
        "true",
        "--tunnel",
        "off",
        "--public-url",
        "https://gw-one.example.com",
        "--port",
        &gateway_port.to_string(),
    ]);
    env.ok(&["gateway", "start"]);
    env.ok(&["start", "-w", "oa-doc", "-s", "actions"]);
    env.ok(&["start", "-w", "ak-doc", "-s", "actions"]);

    let initial_tools = get(oauth_port, "/health").json()["tools_loaded"]
        .as_u64()
        .expect("tools_loaded");
    assert!(initial_tools > 0);

    // gw-one 基线。
    assert_oauth_openapi(
        gateway_port,
        &format!("/w/{oauth_id}/actions/openapi.json"),
        &format!("https://gw-one.example.com/w/{oauth_id}/actions"),
    );
    assert_api_key_openapi(
        gateway_port,
        &format!("/w/{key_id}/actions/openapi.json"),
        &format!("https://gw-one.example.com/w/{key_id}/actions"),
    );

    // 换网关地址，只重启网关、不重启两个 Actions 监听器。
    env.ok(&[
        "gateway",
        "set",
        "--public-url",
        "https://gw-two.example.com",
    ]);
    env.ok(&["gateway", "start"]);
    assert_oauth_openapi(
        gateway_port,
        &format!("/w/{oauth_id}/actions/openapi.json"),
        &format!("https://gw-two.example.com/w/{oauth_id}/actions"),
    );
    assert_api_key_openapi(
        gateway_port,
        &format!("/w/{key_id}/actions/openapi.json"),
        &format!("https://gw-two.example.com/w/{key_id}/actions"),
    );

    // 停用全局入口，不重启监听器：OpenAPI 回落回环地址。
    env.ok(&["gateway", "set", "--enabled", "false"]);
    assert_oauth_openapi(
        oauth_port,
        "/openapi.json",
        &format!("http://127.0.0.1:{oauth_port}"),
    );
    assert_api_key_openapi(
        api_key_port,
        "/openapi.json",
        &format!("http://127.0.0.1:{api_key_port}"),
    );

    // 临时隧道写回新的 actions.public_url 后现读即现值。
    env.ok(&[
        "set",
        "oa-doc",
        "actions.global-gateway=false",
        "actions.tunnel=cf",
        "actions.public-url=https://quick-openapi.trycloudflare.com",
    ]);
    assert_oauth_openapi(
        oauth_port,
        "/openapi.json",
        "https://quick-openapi.trycloudflare.com",
    );

    assert_eq!(
        get(oauth_port, "/health").json()["tools_loaded"].as_u64(),
        Some(initial_tools)
    );

    env.ok(&["stop", "-w", "oa-doc", "-s", "actions"]);
    env.ok(&["stop", "-w", "ak-doc", "-s", "actions"]);
}

fn assert_oauth_openapi(port: u16, path: &str, expected_base: &str) {
    let reply = wait_for_get(port, path);
    assert_eq!(reply.status, 200, "{}", reply.body);
    let doc = reply.json();
    assert_eq!(doc["servers"][0]["url"], expected_base, "{}", reply.body);
    let flow = &doc["components"]["securitySchemes"]["oauthAuth"]["flows"]["authorizationCode"];
    assert_eq!(
        flow["authorizationUrl"],
        format!("{expected_base}/oauth/authorize"),
        "{}",
        reply.body
    );
    assert_eq!(
        flow["tokenUrl"],
        format!("{expected_base}/oauth/token"),
        "{}",
        reply.body
    );
}

fn assert_api_key_openapi(port: u16, path: &str, expected_base: &str) {
    let reply = wait_for_get(port, path);
    assert_eq!(reply.status, 200, "{}", reply.body);
    let doc = reply.json();
    assert_eq!(doc["servers"][0]["url"], expected_base, "{}", reply.body);
    assert_eq!(
        doc["components"]["securitySchemes"]["bearerAuth"]["scheme"], "bearer",
        "{}",
        reply.body
    );
    assert!(
        doc["components"]["securitySchemes"]["oauthAuth"].is_null(),
        "api_key 模式不应出现 OAuth scheme：{}",
        doc["components"]["securitySchemes"]
    );
}
