use super::*;
#[cfg(feature = "ccnm-bridge")]
use crate::auth::{AccessStore, GrantCreation, IssuedAccess};
use crate::planning::PlanningMode;
use gld_policy::{
    CredentialKind, Grant, GrantPermissions, GrantStatus, McpSubject, ProjectScope,
    ServiceCapabilities,
};

mod access_scope;
mod node_bridge;
mod routing;

struct Fixture {
    _dirs: Vec<tempfile::TempDir>,
    hub: Hub,
    api: WorkspaceProfile,
    web: WorkspaceProfile,
    outsider: WorkspaceProfile,
}

fn workspace(name: &str, files: &[(&str, &str)]) -> (tempfile::TempDir, WorkspaceProfile) {
    let dir = tempfile::tempdir().expect("workspace dir");
    for (path, content) in files {
        std::fs::write(dir.path().join(path), content).expect("fixture file");
    }
    let root = dir.path().canonicalize().expect("canonical root");
    let profile = WorkspaceProfile::new(root.display().to_string(), Some(name.into()));
    (dir, profile)
}

/// 宿主和执行代对这条请求的归属看法不一致时不执行，免得同一个目录有两代在写。
#[test]
fn a_routed_call_only_runs_when_both_sides_agree_on_the_owner() {
    let f = fixture();
    let body = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": "read_file", "arguments": { "workspace": "api", "path": "only-api.txt" } }
    });
    let auth = caller();
    let right = f.hub.execution_route(&auth, &body);
    assert!(matches!(right, ExecutionRoute::Owned(_)), "{right:?}");
    let (reply, _) = f.hub.handle_routed(&auth, &body, &right);
    assert!(reply.to_string().contains("api secret"), "{reply}");

    for wrong in [
        ExecutionRoute::Unbound,
        ExecutionRoute::Owned("/somewhere/else".into()),
    ] {
        let (reply, routed) = f.hub.handle_routed(&auth, &body, &wrong);
        let text = reply.to_string();
        assert!(text.contains("WORKSPACE_ROUTE_CHANGED"), "{text}");
        assert!(!text.contains("api secret"), "{text}");
        assert!(routed.is_none(), "没执行就不该记在成员头上");
    }
}

/// 编出来的 work_session id 不进路由表，否则谁都能把它撑大、让旧代永远退不了。
#[test]
fn a_made_up_managed_id_is_not_an_owned_workspace() {
    let f = fixture();
    let body = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": "read_file", "arguments": {
            "workspace": format!("work-{}", "a".repeat(32)), "path": "x"
        } }
    });
    assert_eq!(
        f.hub.execution_route(&caller(), &body),
        ExecutionRoute::Unbound
    );
}

/// 两个成员 api / web，外加一个登记了但没加进 hub 的 outsider。
fn fixture() -> Fixture {
    crate::home::isolate_for_tests();
    let (api_dir, api) = workspace("api", &[("only-api.txt", "api secret\n")]);
    let (web_dir, web) = workspace("web", &[("only-web.txt", "web page\n")]);
    let (outsider_dir, outsider) = workspace("outsider", &[]);
    let mut settings = AppSettings::default();
    settings.hub.members = vec![api.id.clone(), web.id.clone()];
    let config = settings.hub.clone();
    let hub = Hub::fixed(
        &config,
        Fixed {
            profiles: vec![api.clone(), web.clone(), outsider.clone()],
            remotes: Vec::new(),
            settings,
        },
    );
    Fixture {
        _dirs: vec![api_dir, web_dir, outsider_dir],
        hub,
        api,
        web,
        outsider,
    }
}

fn service_client(subject: McpSubject) -> AuthContext {
    let kind = if matches!(&subject, McpSubject::OAuth { .. }) {
        CredentialKind::OAuth
    } else {
        CredentialKind::Token
    };
    AuthContext::verified_mcp(
        HUB_SCOPE,
        Grant {
            id: "service-test".into(),
            name: "Explicit service test".into(),
            scope: ProjectScope::AllProjects,
            permissions: GrantPermissions {
                write: true,
                service: ServiceCapabilities {
                    user_prompts: true,
                    machine_mcp: true,
                    managed_workspaces: true,
                },
            },
            status: GrantStatus::Active,
        },
        kind,
        subject,
    )
    .unwrap()
}

fn caller() -> AuthContext {
    service_client(McpSubject::Token)
}

fn oauth_client(id: &str) -> AuthContext {
    service_client(McpSubject::OAuth {
        client_id: id.into(),
    })
}

fn operator_call(hub: &Hub, tool: &str, arguments: Value) -> Value {
    call_as(hub, &AuthContext::local_operator(), tool, arguments)
}

#[cfg(feature = "ccnm-bridge")]
fn operator_raw_call(hub: &Hub, tool: &str, arguments: Value) -> Value {
    let (response, _) = hub.handle_request(
        &AuthContext::local_operator(),
        &json!({
            "jsonrpc":"2.0", "id":1, "method":"tools/call",
            "params":{"name":tool,"arguments":arguments}
        }),
    );
    response["result"].clone()
}

fn call(hub: &Hub, tool: &str, arguments: Value) -> Value {
    call_as(hub, &caller(), tool, arguments)
}

/// 同上，但指定是谁在调。
fn call_as(hub: &Hub, auth: &AuthContext, tool: &str, arguments: Value) -> Value {
    let (response, _) = hub.handle_request(
        auth,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": tool, "arguments": arguments }
        }),
    );
    response["result"]["structuredContent"].clone()
}

/// 整个 MCP result，不只是 structuredContent——远端调用要看 content/isError。
#[cfg(feature = "ccnm-bridge")]
fn raw_call(hub: &Hub, tool: &str, arguments: Value) -> Value {
    let (response, _) = hub.handle_request(
        &caller(),
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": tool, "arguments": arguments }
        }),
    );
    response["result"].clone()
}

fn update_fixed(hub: &Hub, change: impl FnOnce(&mut Vec<WorkspaceProfile>, &mut AppSettings)) {
    let Members::Fixed(fixed) = &hub.members else {
        unreachable!("tests use fixed members")
    };
    let mut guard = fixed.lock().expect("fixed members");
    let fixed = &mut *guard;
    change(&mut fixed.profiles, &mut fixed.settings);
}

#[test]
fn public_base_url_follows_the_gateway_only_when_it_is_enabled() {
    let mut settings = AppSettings::default();
    settings.hub.public_url = "https://hub.example.com/".into();
    assert_eq!(public_base_url(&settings), "https://hub.example.com");

    settings.hub.use_global_gateway = true;
    settings.global_gateway.public_url = "https://gw.example.com".into();
    // 入口没启用：走它也没用，退回手动地址。
    assert_eq!(public_base_url(&settings), "https://hub.example.com");

    settings.global_gateway.enabled = true;
    assert_eq!(public_base_url(&settings), "https://gw.example.com/hub");
}

/// 服务自己的隧道优先于老路子（全局入口、手填地址）。临时地址推不出来，
/// 是空的——跑着的时候以运行时拿到的为准。
#[cfg(feature = "tunnels")]
#[test]
fn the_services_own_tunnel_decides_the_public_address() {
    let mut settings = AppSettings::default();
    settings.hub.public_url = "https://fixed.example.com".into();
    settings.hub.use_global_gateway = true;
    settings.global_gateway.enabled = true;
    settings.global_gateway.public_url = "https://gw.example.com".into();

    settings.hub.tunnel_type = "cloudflare".into();
    settings.hub.cloudflare_mode = "quick".into();
    assert_eq!(public_base_url(&settings), "");

    settings.hub.cloudflare_mode = "named".into();
    assert_eq!(public_base_url(&settings), "https://fixed.example.com");

    settings.hub.tunnel_type = "frp".into();
    settings.hub.frp_profile_id = "p1".into();
    settings.hub.frp_subdomain = "mcp".into();
    settings.frp_profiles.push(crate::settings::FrpProfile {
        id: "p1".into(),
        name: "公司".into(),
        server: "frp.example.com".into(),
        server_port: 7000,
    });
    assert_eq!(public_base_url(&settings), "https://mcp.frp.example.com");
}

#[test]
fn every_workspace_tool_requires_the_workspace_argument() {
    let fixture = fixture();
    let tools = fixture.hub.list_tools();
    let names: Vec<&str> = tools
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();

    assert!(names.contains(&LIST_WORKSPACES));
    assert!(names.contains(&"read_file"));
    // 改服务端共享状态的工具不进 hub，见模块说明第 1 条。
    assert!(!names.contains(&"set_default_cwd"));
    assert!(!names.contains(&"get_default_cwd"));
    for tool in &tools {
        if tool["name"] == LIST_WORKSPACES {
            continue;
        }
        let required = tool["inputSchema"]["required"]
            .as_array()
            .unwrap_or_else(|| panic!("{} 没有 required", tool["name"]));
        assert!(
            required.contains(&json!("workspace")),
            "{} 没把 workspace 设成必填",
            tool["name"]
        );
    }
}

/// 客户端拿到的工具表 = 注册表那一档，去掉 hub 隐藏的、每个加上 workspace，
/// 逐个工具、逐个参数对得上；server_info 报的指纹就是这一份（审查 D04）。
///
/// 审查时客户端看不到 check_command 等四个工具和几个参数，查下来服务端每一层
/// 都给了——是客户端缓存了旧表。这条把"服务端确实给了"钉住，再出现同样的
/// 现象，先怀疑客户端。
#[test]
fn the_served_tool_list_matches_the_registry_and_server_info_reports_it() {
    let fixture = fixture();
    let served = fixture.hub.list_tools();
    let params = |tool: &Value| {
        let mut names: Vec<String> = tool["inputSchema"]["properties"]
            .as_object()
            .map(|properties| properties.keys().cloned().collect())
            .unwrap_or_default();
        names.sort();
        names
    };
    for tool in list_tools_for_profile(&fixture.hub.tool_profile) {
        let name = tool["name"].as_str().expect("name");
        let offered = served.iter().find(|offered| offered["name"] == name);
        if HIDDEN_TOOLS.contains(&name) {
            assert!(offered.is_none(), "{name} 应该被 hub 隐藏");
            continue;
        }
        let offered = offered.unwrap_or_else(|| panic!("hub 没给 {name}"));
        let mut expected = params(&tool);
        expected.push("workspace".into());
        expected.sort();
        assert_eq!(params(offered), expected, "{name} 的参数和注册表对不上");
    }

    let digest = crate::tools::registry::surface_digest(&served);
    for (tool, param) in [
        ("check_command", "cmd"),
        ("list_skills", "workspace"),
        ("get_skill", "name"),
        ("read_notebook", "path"),
        ("read_file", "start_byte"),
        ("apply_patch", "expected_versions"),
        ("apply_patch", "notebook_edits"),
        ("exec_command", "argv"),
        ("exec_command", "stdin_mode"),
    ] {
        let listed = digest["tools"][tool]
            .as_array()
            .unwrap_or_else(|| panic!("服务端没给 {tool}"));
        assert!(listed.contains(&json!(param)), "{tool} 没有 {param}");
    }

    let info = call(&fixture.hub, "server_info", json!({ "workspace": "api" }));
    assert_eq!(info["ok"], true, "{info}");
    assert_eq!(
        info["connection"]["tools_fingerprint"], digest["tools_fingerprint"],
        "{info}"
    );
    assert_eq!(info["connection"]["tool_count"], served.len());
    assert!(info.get("build_commit").is_some(), "{info}");
}

/// 没带 workspace 就拒绝，并把能选的列出来——模型按报错重试一次就能对。
/// 绝不能退回到"上一次用的那个"或"第一个成员"。
#[test]
fn a_call_without_workspace_is_refused_instead_of_guessing() {
    let fixture = fixture();
    let first = call(
        &fixture.hub,
        "read_file",
        json!({ "workspace": "api", "path": "only-api.txt" }),
    );
    assert_eq!(first["ok"], true, "{first}");

    let refused = call(&fixture.hub, "read_file", json!({ "path": "only-api.txt" }));

    assert_eq!(refused["error"]["code"], "WORKSPACE_REQUIRED", "{refused}");
    let available = refused["error"]["details"]["available"].to_string();
    assert!(
        available.contains("api") && available.contains("web"),
        "{available}"
    );
}

#[test]
fn paths_resolve_inside_the_selected_workspace_only() {
    let fixture = fixture();

    let own = call(
        &fixture.hub,
        "read_file",
        json!({ "workspace": "api", "path": "only-api.txt" }),
    );
    assert_eq!(own["ok"], true, "{own}");
    assert_eq!(own["hub_workspace"]["id"], fixture.api.id.as_str());

    let other = call(
        &fixture.hub,
        "read_file",
        json!({ "workspace": "web", "path": "only-api.txt" }),
    );
    assert_eq!(other["ok"], false, "web 读到了 api 的文件：{other}");

    // 拿 api 的绝对路径从 web 读：默认 confine-reads 挡住。
    let absolute = format!("{}/only-api.txt", fixture.api.path);
    let escaped = call(
        &fixture.hub,
        "read_file",
        json!({ "workspace": "web", "path": absolute }),
    );
    assert_eq!(escaped["ok"], false, "{escaped}");
}

/// 不在 hub 里的工作区和根本不存在的，模型看到的要一模一样，
/// 候选列表里也不能出现它的名字。
#[test]
fn a_workspace_outside_the_hub_looks_the_same_as_a_missing_one() {
    let fixture = fixture();

    let outsider = call(
        &fixture.hub,
        "list_dir",
        json!({ "workspace": fixture.outsider.id, "path": "." }),
    );
    let missing = call(
        &fixture.hub,
        "list_dir",
        json!({ "workspace": "no-such-workspace", "path": "." }),
    );

    assert_eq!(outsider["error"]["code"], "WORKSPACE_NOT_IN_HUB");
    assert_eq!(outsider["error"]["code"], missing["error"]["code"]);
    assert!(!outsider.to_string().contains("outsider"), "{outsider}");
    assert!(!missing.to_string().contains("outsider"), "{missing}");
    let listed = call(&fixture.hub, LIST_WORKSPACES, json!({}));
    assert_eq!(listed["count"], 2, "{listed}");
    assert!(!listed.to_string().contains("outsider"), "{listed}");
}

#[test]
fn a_command_session_cannot_be_read_from_another_workspace() {
    let fixture = fixture();
    let started = call(
        &fixture.hub,
        "exec_command",
        json!({
            "workspace": "api",
            "cmd": "python3 -c \"import time; time.sleep(5)\"",
            "yield_time_ms": 0,
            "timeout_ms": 10_000
        }),
    );
    assert_eq!(started["ok"], true, "{started}");
    let output_ref = started["output_refs"]["stdout"]
        .as_str()
        .unwrap_or_else(|| panic!("没有 output_ref：{started}"))
        .to_string();
    let session_id = started["session_id"]
        .as_str()
        .expect("session id")
        .to_string();

    let from_web = call(
        &fixture.hub,
        "read_output",
        json!({ "workspace": "web", "output_ref": output_ref }),
    );
    assert_eq!(from_web["error"]["code"], "SESSION_NOT_FOUND", "{from_web}");

    let from_api = call(
        &fixture.hub,
        "read_output",
        json!({ "workspace": "api", "output_ref": output_ref }),
    );
    assert_eq!(from_api["ok"], true, "{from_api}");

    let killed = call(
        &fixture.hub,
        "kill_session",
        json!({ "workspace": "api", "session_id": session_id }),
    );
    assert_eq!(killed["ok"], true, "{killed}");
}

/// 同一个工作区上，另一个客户端拿着你的 `session_id` 什么也读不到。
///
/// hub 是所有对话、所有客户端共用的一条连接，成员上下文也是按成员 id 缓存
/// 的。会话表要是挂在上下文上，这里两个客户端看到的就是同一张表——B 拿到
/// A 的 `session_id`（它就在 A 的工具返回里，模型之间转述一句就有了）就能
/// 读 A 的命令输出。所以会话按目录 + 主体分表，这条钉的就是那件事。
#[test]
fn one_client_cannot_read_another_clients_command_session() {
    let fixture = fixture();
    let (alpha, beta) = (oauth_client("alpha"), oauth_client("beta"));

    let started = call_as(
        &fixture.hub,
        &alpha,
        "exec_command",
        json!({
            "workspace": "api",
            "cmd": "python3 -c \"import time; time.sleep(5)\"",
            "yield_time_ms": 0,
            "timeout_ms": 10_000
        }),
    );
    assert_eq!(started["ok"], true, "{started}");
    let output_ref = started["output_refs"]["stdout"]
        .as_str()
        .unwrap_or_else(|| panic!("没有 output_ref：{started}"))
        .to_string();
    let session_id = started["session_id"]
        .as_str()
        .expect("session id")
        .to_string();

    let stolen = call_as(
        &fixture.hub,
        &beta,
        "read_output",
        json!({ "workspace": "api", "output_ref": output_ref }),
    );
    // 报的是"查无此 id"而不是"不许读"：另一个客户端连"这条会话存在"
    // 都不该知道。
    assert_eq!(stolen["error"]["code"], "SESSION_NOT_FOUND", "{stolen}");

    let stolen_kill = call_as(
        &fixture.hub,
        &beta,
        "kill_session",
        json!({ "workspace": "api", "session_id": session_id }),
    );
    assert_eq!(
        stolen_kill["error"]["code"], "SESSION_NOT_FOUND",
        "别人的命令被停掉了：{stolen_kill}"
    );

    let mine = call_as(
        &fixture.hub,
        &alpha,
        "read_output",
        json!({ "workspace": "api", "output_ref": output_ref }),
    );
    assert_eq!(mine["ok"], true, "自己的会话读不到了：{mine}");

    let killed = call_as(
        &fixture.hub,
        &alpha,
        "kill_session",
        json!({ "workspace": "api", "session_id": session_id }),
    );
    assert_eq!(killed["ok"], true, "{killed}");
}

/// `command-policy=all`：不在白名单的命令照跑，回包注明绕过了哪道关；删 `.git` 照样拦；
/// AI 从连上、列项目、进项目三处都能读到风险提示，好转告用户（审查 §60）。别的项目不受影响。
#[cfg(unix)]
#[test]
fn allowing_all_commands_runs_them_and_tells_the_ai_everywhere() {
    let fixture = fixture();
    let run = |argv: Value| {
        call(
            &fixture.hub,
            "exec_command",
            json!({ "workspace": "api", "argv": argv, "yield_time_ms": 30_000 }),
        )
    };
    let refused = run(json!(["sh", "-c", "echo ran"]));
    assert_eq!(refused["ok"], false, "默认关卡下 sh 不在白名单：{refused}");

    let api_id = fixture.api.id.clone();
    update_fixed(&fixture.hub, |profiles, _| {
        for profile in profiles.iter_mut().filter(|p| p.id == api_id) {
            profile.runtime.command_policy = "all".into();
        }
    });
    let ran = run(json!(["sh", "-c", "echo ran"]));
    assert_eq!(ran["ok"], true, "{ran}");
    assert_eq!(
        ran["policy_bypassed"]["rule"], "command_not_allowlisted",
        "{ran}"
    );
    assert!(ran["policy_bypassed"]["note"]
        .as_str()
        .unwrap_or("")
        .contains("Tell the user"));
    let plain = run(json!(["python3", "-c", "print(1)"]));
    assert_eq!(plain["ok"], true, "{plain}");
    assert!(
        plain.get("policy_bypassed").is_none(),
        "默认也放行的不用提：{plain}"
    );
    let git = run(json!(["rm", "-rf", ".git"]));
    assert_eq!(git["ok"], false, "删 .git 照样拦：{git}");

    let listed = call(&fixture.hub, LIST_WORKSPACES, json!({}));
    let workspaces = listed["workspaces"].as_array().expect("workspaces");
    let entry = |name: &str| {
        workspaces
            .iter()
            .find(|w| w["name"] == name)
            .cloned()
            .expect("项目")
    };
    assert_eq!(entry("api")["command_policy"], "all", "{listed}");
    assert!(entry("api")["risk"].as_str().is_some(), "{listed}");
    assert!(entry("web").get("risk").is_none(), "{listed}");

    let api = call(
        &fixture.hub,
        WORKSPACE_CONTEXT,
        json!({ "workspace": "api" }),
    );
    assert_eq!(api["command_policy"], "all", "{api}");
    assert!(api["risk"]
        .as_str()
        .unwrap_or("")
        .contains("tell the user this is on"));
    let web = call(
        &fixture.hub,
        WORKSPACE_CONTEXT,
        json!({ "workspace": "web" }),
    );
    assert_eq!(web["command_policy"], "guarded", "{web}");
    assert!(web.get("risk").is_none(), "{web}");

    let (initialized, _) = fixture.hub.handle_request(
        &caller(),
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize" }),
    );
    let text = initialized["result"]["instructions"]
        .as_str()
        .expect("instructions");
    let api_line = text
        .lines()
        .find(|line| line.starts_with("- api "))
        .unwrap_or_default();
    assert!(api_line.contains("command-policy=all"), "{text}");
    let web_line = text
        .lines()
        .find(|line| line.starts_with("- web "))
        .unwrap_or_default();
    assert!(!web_line.contains("command-policy"), "{text}");
}

/// 配置一变，hub 就按新配置重建成员上下文。正在跑的命令不该被这件事顺手
/// 杀掉，`session_id` 也得还认。
///
/// 以前是杀的，理由是"会话表跟着旧上下文一起没了，不收就是孤儿进程"。
/// 现在表归目录 + 主体所有，那个理由不成立了，而代价一直都在：改一行全局
/// AI 说明就会重建上下文，正在跑的 `npm run dev` 跟着被杀。
#[test]
fn rebuilding_a_member_context_keeps_its_running_commands() {
    let fixture = fixture();
    let started = call(
        &fixture.hub,
        "exec_command",
        json!({
            "workspace": "api",
            "cmd": "python3 -c \"import time; time.sleep(5)\"",
            "yield_time_ms": 0,
            "timeout_ms": 10_000
        }),
    );
    assert_eq!(started["ok"], true, "{started}");
    let output_ref = started["output_refs"]["stdout"]
        .as_str()
        .unwrap_or_else(|| panic!("没有 output_ref：{started}"))
        .to_string();
    let session_id = started["session_id"]
        .as_str()
        .expect("session id")
        .to_string();
    let before = fixture
        .hub
        .contexts
        .lock()
        .expect("contexts")
        .get(&fixture.api.id)
        .map(|cached| Arc::as_ptr(&cached.context))
        .expect("api 的上下文");

    // 指纹里有全局 AI 说明，改它就会让下一次调用重建上下文。
    update_fixed(&fixture.hub, |_, settings| {
        settings.global_ai_instructions = "改了一行说明".into();
    });
    let after_change = call(
        &fixture.hub,
        "read_output",
        json!({ "workspace": "api", "output_ref": output_ref }),
    );
    assert_eq!(
        after_change["ok"], true,
        "重建上下文把正在跑的命令连输出一起弄没了：{after_change}"
    );
    let after = fixture
        .hub
        .contexts
        .lock()
        .expect("contexts")
        .get(&fixture.api.id)
        .map(|cached| Arc::as_ptr(&cached.context))
        .expect("api 的上下文");
    assert_ne!(
        before, after,
        "上下文根本没重建，这条测试没测到它该测的东西"
    );

    let killed = call(
        &fixture.hub,
        "kill_session",
        json!({ "workspace": "api", "session_id": session_id }),
    );
    assert_eq!(killed["ok"], true, "{killed}");
}

/// hub 的工具集是 compact（能写），成员 web 自己是 read-only：经 hub 也写不了。
#[test]
fn the_hub_never_widens_a_member_tool_profile() {
    let fixture = fixture();
    let web_id = fixture.web.id.clone();
    update_fixed(&fixture.hub, |profiles, _| {
        let web = profiles.iter_mut().find(|p| p.id == web_id).expect("web");
        web.runtime.tool_profile = "read-only".into();
    });

    let blocked = call(
        &fixture.hub,
        "exec_command",
        json!({ "workspace": "web", "cmd": "git --version" }),
    );
    assert_eq!(
        blocked["error"]["code"], "TOOL_NOT_ALLOWED_IN_WORKSPACE",
        "{blocked}"
    );

    let allowed = call(
        &fixture.hub,
        "exec_command",
        json!({ "workspace": "api", "cmd": "git --version" }),
    );
    assert_eq!(allowed["ok"], true, "{allowed}");
}

#[test]
fn planning_mode_only_gates_its_own_workspace() {
    let fixture = fixture();
    PlanningService::new(std::path::Path::new(&fixture.api.path))
        .set_mode(PlanningMode::Plan)
        .expect("plan mode");
    let patch =
        |file: &str| format!("*** Begin Patch\n*** Add File: {file}\n+hello\n*** End Patch\n");

    let in_api = call(
        &fixture.hub,
        "apply_patch",
        json!({ "workspace": "api", "patch": patch("new-in-api.txt") }),
    );
    assert_eq!(in_api["error"]["code"], "PLAN_MODE_READ_ONLY", "{in_api}");

    let in_web = call(
        &fixture.hub,
        "apply_patch",
        json!({ "workspace": "web", "patch": patch("new-in-web.txt") }),
    );
    assert_eq!(in_web["ok"], true, "{in_web}");
    assert!(std::path::Path::new(&fixture.web.path)
        .join("new-in-web.txt")
        .exists());
    assert!(!std::path::Path::new(&fixture.api.path)
        .join("new-in-web.txt")
        .exists());
}

#[test]
fn workspace_context_carries_only_that_workspace_instructions() {
    let fixture = fixture();
    let (api_id, web_id) = (fixture.api.id.clone(), fixture.web.id.clone());
    update_fixed(&fixture.hub, |profiles, _| {
        for profile in profiles.iter_mut() {
            if profile.id == api_id {
                profile.runtime.ai_instructions = "rule-for-api".into();
            } else if profile.id == web_id {
                profile.runtime.ai_instructions = "rule-for-web".into();
            }
        }
    });

    let api = call(
        &fixture.hub,
        WORKSPACE_CONTEXT,
        json!({ "workspace": "api" }),
    );

    let instructions = api["instructions"].as_str().expect("instructions");
    assert!(instructions.contains("rule-for-api"), "{api}");
    assert!(!api.to_string().contains("rule-for-web"), "{api}");

    let (initialized, _) = fixture.hub.handle_request(
        &caller(),
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize" }),
    );
    let text = initialized["result"]["instructions"]
        .as_str()
        .expect("instructions");
    assert!(
        !text.contains("rule-for-api") && !text.contains("rule-for-web"),
        "{text}"
    );
    assert!(text.contains("api") && text.contains("web"), "{text}");
}

/// 收紧成员配置必须下一次调用就生效；没变就复用，否则每次调用都丢 exec 会话。
#[test]
fn member_config_changes_rebuild_its_context_and_nothing_else() {
    let fixture = fixture();
    let (members, settings) = fixture.hub.snapshot().expect("snapshot");
    let local = |index: usize| match &members[index] {
        Member::Local(profile) => profile,
        Member::Remote(_) | Member::Native(_) => unreachable!("这个 fixture 里都是本地成员"),
    };
    let api = local(0);
    let web = local(1);
    let api_before = fixture.hub.context_for(api, &settings).expect("api");
    let web_before = fixture.hub.context_for(web, &settings).expect("web");
    assert!(Arc::ptr_eq(
        &api_before,
        &fixture.hub.context_for(api, &settings).expect("api again")
    ));

    let mut tightened = api.clone();
    tightened.runtime.allowed_commands = "only:git".into();
    let api_after = fixture
        .hub
        .context_for(&tightened, &settings)
        .expect("api after");
    assert!(!Arc::ptr_eq(&api_before, &api_after), "改了白名单却没重建");
    assert!(Arc::ptr_eq(
        &web_before,
        &fixture.hub.context_for(web, &settings).expect("web again")
    ));

    let mut global = settings.clone();
    global.global_ai_instructions = "new global rule".into();
    let web_after = fixture.hub.context_for(web, &global).expect("web after");
    assert!(
        !Arc::ptr_eq(&web_before, &web_after),
        "改了全局说明却没重建"
    );
}

#[test]
fn removing_a_member_cuts_access_on_the_next_call() {
    let fixture = fixture();
    let before = call(
        &fixture.hub,
        "read_file",
        json!({ "workspace": "web", "path": "only-web.txt" }),
    );
    assert_eq!(before["ok"], true, "{before}");

    let web_id = fixture.web.id.clone();
    update_fixed(&fixture.hub, |_, settings| {
        settings.hub.members.retain(|id| id != &web_id);
    });

    let after = call(
        &fixture.hub,
        "read_file",
        json!({ "workspace": "web", "path": "only-web.txt" }),
    );
    assert_eq!(after["error"]["code"], "WORKSPACE_NOT_IN_HUB", "{after}");
    assert!(!fixture
        .hub
        .contexts
        .lock()
        .expect("contexts")
        .contains_key(&fixture.web.id));
}

// ---- 远端成员 ----

#[cfg(feature = "ccnm-bridge")]
use ccnm_remote_tests::*;

#[cfg(feature = "ccnm-bridge")]
mod ccnm_remote_tests {
    use super::*;

    /// 合成的远端 ccnm：握手照答，工具调用把收到的东西原样记下来。
    ///
    /// 整套远端测试都不起子进程、不碰 SSH——验收项 H1 要的就是「用合成 stdio
    /// peer 验证」。
    #[derive(Clone)]
    pub(super) struct RemoteSpy {
        /// 每次 `tools/call` 收到的 params，用来验参数白名单真的生效了。
        calls: Arc<Mutex<Vec<Value>>>,
        opens: Arc<Mutex<usize>>,
        coding_opens: Arc<Mutex<usize>>,
        closes: Arc<Mutex<usize>>,
        /// 让远端工具自己说「这次没成」，验 `isError` 不被外层吞掉。
        tool_fails: bool,
        /// 连 bridge 都起不来，验错误分类。
        cannot_start: bool,
        /// 工具调用一律不回，验"断在半路"。
        black_hole: bool,
        /// 最多允许开几条 coding 连接，之后一律报远端写锁被占着。
        /// `usize::MAX` = 不限制。
        coding_opens_allowed: usize,
        /// 每次工具调用先睡这么久，用来制造"上一个还在跑"。
        call_delay_ms: u64,
        /// 这个远端报自己有哪些工具（gld 握手后问一次）。默认是和白名单
        /// 同代的那份；装老版本 ccnm 时把它删几项。
        offers: Arc<Mutex<Vec<Value>>>,
        /// 工具调用的结果。默认是一段文本；验图片透传时换成带 image 块的。
        tool_result: Arc<Mutex<Option<Value>>>,
    }

    impl RemoteSpy {
        pub(super) fn new() -> Self {
            RemoteSpy {
                calls: Arc::new(Mutex::new(Vec::new())),
                opens: Arc::new(Mutex::new(0)),
                coding_opens: Arc::new(Mutex::new(0)),
                closes: Arc::new(Mutex::new(0)),
                tool_fails: false,
                cannot_start: false,
                black_hole: false,
                coding_opens_allowed: usize::MAX,
                call_delay_ms: 0,
                offers: Arc::new(Mutex::new(crate::bridge::tools::offered_by_current_ccnm())),
                tool_result: Arc::new(Mutex::new(None)),
            }
        }

        /// 装一个老版本的远端：这些工具它没有。
        fn without_tools(self, missing: &[&str]) -> Self {
            {
                let mut offers = self.offers.lock().expect("offers");
                offers.retain(|tool| !missing.contains(&tool["name"].as_str().unwrap_or_default()));
            }
            self
        }

        /// 装一个老版本的远端：这个工具它不收这个参数。
        fn without_argument(self, tool: &str, argument: &str) -> Self {
            {
                let mut offers = self.offers.lock().expect("offers");
                for offered in offers.iter_mut() {
                    if offered["name"] == json!(tool) {
                        offered["inputSchema"]["properties"]
                            .as_object_mut()
                            .expect("properties")
                            .remove(argument);
                    }
                }
            }
            self
        }

        /// 远端这次回什么（验结果原样透传）。
        fn answering(self, result: Value) -> Self {
            *self.tool_result.lock().expect("tool result") = Some(result);
            self
        }
        pub(super) fn calls(&self) -> Vec<Value> {
            self.calls.lock().expect("calls").clone()
        }
        pub(super) fn opens(&self) -> usize {
            *self.opens.lock().expect("opens")
        }
        pub(super) fn closes(&self) -> usize {
            *self.closes.lock().expect("closes")
        }
    }

    /// 冒充一条起不来的 bridge：进程退了，stderr 上留下 ccnm 的诊断。
    ///
    /// 这正是真 ccnm 抢不到写锁时的样子——失败发生在 MCP 握手之前，所以它
    /// 是启动失败，不是工具结果（协议第 7 节）。
    struct RefusedTransport {
        stderr: &'static str,
    }

    impl crate::bridge::peer::Transport for RefusedTransport {
        fn send_line(&mut self, _line: &str) -> std::io::Result<()> {
            Ok(())
        }
        fn recv_line(
            &mut self,
            _timeout: std::time::Duration,
        ) -> Result<Option<String>, std::sync::mpsc::RecvTimeoutError> {
            Ok(None) // 管道关了
        }
        fn stderr_tail(&self) -> String {
            self.stderr.to_string()
        }
    }

    struct SpyTransport {
        spy: RemoteSpy,
        pending: Option<String>,
    }

    /// 合成通道等回复的最长睡眠。比调用预算短，测试不会真的等 60 秒。
    const SPY_WAIT: std::time::Duration = std::time::Duration::from_millis(20);

    impl crate::bridge::peer::Transport for SpyTransport {
        fn send_line(&mut self, line: &str) -> std::io::Result<()> {
            let request: Value = serde_json::from_str(line).expect("请求是 JSON");
            let Some(id) = request.get("id").cloned() else {
                return Ok(());
            };
            let result = match request["method"].as_str().unwrap_or("") {
                "initialize" => json!({
                    "protocolVersion": crate::bridge::peer::PROTOCOL_VERSION,
                    "serverInfo": { "name": "ccnm", "version": "0.7.0" }
                }),
                // 握手之后 gld 问一次远端有哪些工具。**不记进 calls**：
                // 那里数的是工具调用。
                "tools/list" => json!({ "tools": self.spy.offers.lock().expect("offers").clone() }),
                _ => {
                    self.spy
                        .calls
                        .lock()
                        .expect("calls")
                        .push(request["params"].clone());
                    if self.spy.call_delay_ms > 0 {
                        std::thread::sleep(std::time::Duration::from_millis(
                            self.spy.call_delay_ms,
                        ));
                    }
                    if self.spy.black_hole {
                        return Ok(()); // 什么都不回，让调用方超时
                    }
                    if let Some(answer) = self.spy.tool_result.lock().expect("tool result").clone()
                    {
                        answer
                    } else if self.spy.tool_fails {
                        json!({
                            "content": [{ "type": "text", "text": "CCNM_E_PATH_OUTSIDE_ROOT" }],
                            "isError": true
                        })
                    } else {
                        json!({
                            "content": [{ "type": "text", "text": "line 1 of the remote file" }],
                            "structuredContent": { "ok": true, "lines": 1 },
                            "isError": false
                        })
                    }
                }
            };
            self.pending =
                Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string());
            Ok(())
        }

        fn recv_line(
            &mut self,
            timeout: std::time::Duration,
        ) -> Result<Option<String>, std::sync::mpsc::RecvTimeoutError> {
            match self.pending.take() {
                Some(line) => Ok(Some(line)),
                None => {
                    std::thread::sleep(timeout.min(SPY_WAIT));
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                }
            }
        }

        fn shutdown(&mut self, _grace: std::time::Duration) {
            *self.spy.closes.lock().expect("closes") += 1;
        }
    }

    impl Open for RemoteSpy {
        fn open(
            &self,
            _member: &CcnmMember,
            _mode: Mode,
        ) -> Result<Box<dyn crate::bridge::peer::Transport>, PeerError> {
            if self.cannot_start {
                return Err(PeerError::Spawn {
                    program: "ccnm".into(),
                    source: std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        "no such file or directory",
                    ),
                });
            }
            if _mode == Mode::Coding {
                let mut opened = self.coding_opens.lock().expect("coding opens");
                if *opened >= self.coding_opens_allowed {
                    // 写锁被别人占着：进程起得来，但握手之前就退了。
                    return Ok(Box::new(RefusedTransport {
                        stderr: FIXTURE_GUARD_BUSY,
                    }));
                }
                *opened += 1;
            }
            *self.opens.lock().expect("opens") += 1;
            Ok(Box::new(SpyTransport {
                spy: self.clone(),
                pending: None,
            }))
        }
    }

    pub(super) struct RemoteFixture {
        pub(super) _dirs: Vec<tempfile::TempDir>,
        pub(super) hub: Hub,
        pub(super) api: WorkspaceProfile,
        pub(super) remote: CcnmMember,
        pub(super) spy: RemoteSpy,
    }

    /// 一个本地成员 api，一个远端成员 prod（只读）。
    pub(super) fn remote_fixture(spy: RemoteSpy) -> RemoteFixture {
        remote_fixture_with_mode(spy, Mode::Read)
    }

    /// 远端成员上限设成 coding。
    pub(super) fn coding_fixture(spy: RemoteSpy) -> RemoteFixture {
        remote_fixture_with_mode(spy, Mode::Coding)
    }

    fn remote_fixture_with_mode(spy: RemoteSpy, max_mode: Mode) -> RemoteFixture {
        crate::home::isolate_for_tests();
        let (api_dir, api) = workspace("api", &[("only-api.txt", "api secret\n")]);
        let remote = CcnmMember {
            id: "remote-prod".into(),
            name: "prod".into(),
            ccnm_bin: "ccnm".into(),
            node: "work".into(),
            workspace: "server".into(),
            max_mode,
        };
        let mut settings = AppSettings::default();
        settings.hub.members = vec![api.id.clone(), remote.id.clone()];
        let config = settings.hub.clone();
        let hub = Hub::fixed_with_opener(
            &config,
            Fixed {
                profiles: vec![api.clone()],
                remotes: vec![remote.clone()],
                settings,
            },
            Box::new(spy.clone()),
        );
        RemoteFixture {
            _dirs: vec![api_dir],
            hub,
            api,
            remote,
            spy,
        }
    }

    /// 远端工具只在 hub 真有远端成员时才列出来。
    #[test]
    fn the_remote_tools_show_up_only_when_a_remote_member_is_configured() {
        let names = |hub: &Hub| -> Vec<String> {
            hub.list_tools()
                .iter()
                .filter_map(|tool| tool["name"].as_str().map(str::to_string))
                .collect()
        };

        let only_local = fixture();
        assert!(
            !names(&only_local.hub)
                .iter()
                .any(|name| name.starts_with("remote_")),
            "没有远端成员却列了远端工具：{:?}",
            names(&only_local.hub)
        );

        let with_remote = remote_fixture(RemoteSpy::new());
        let listed = names(&with_remote.hub);
        for expected in remote_tool_names(false) {
            assert!(listed.contains(&expected.to_string()), "{listed:?}");
        }
        // 本地工具一个没少。
        assert!(listed.contains(&"read_file".to_string()), "{listed:?}");
    }

    /// 远端成员的调用经 bridge 转发，结果**原样**回来。
    #[test]
    fn a_remote_call_goes_through_the_bridge_and_comes_back_unchanged() {
        let fixture = remote_fixture(RemoteSpy::new());
        let result = raw_call(
            &fixture.hub,
            "remote_read_file",
            json!({ "workspace": "prod", "path": "src/main.rs", "max_lines": 20 }),
        );

        assert_eq!(fixture.spy.opens(), 1, "该开一条 bridge");
        let calls = fixture.spy.calls();
        assert_eq!(calls.len(), 1, "{calls:?}");
        // 转发的是 ccnm 的工具名，不是 hub 对外那个带前缀的。
        assert_eq!(calls[0]["name"], json!("read_file"));
        assert_eq!(
            calls[0]["arguments"],
            json!({ "path": "src/main.rs", "max_lines": 20 }),
            "路由字段 workspace 不该跟着出去"
        );

        // 远端说什么就是什么：content 和 structuredContent 一个字不改。
        assert_eq!(
            result["content"][0]["text"],
            json!("line 1 of the remote file")
        );
        assert_eq!(
            result["structuredContent"],
            json!({ "ok": true, "lines": 1 })
        );
        assert_eq!(result["isError"], json!(false));
        // 是谁答的放在 _meta，不塞进 ccnm 的结构化结果里。
        assert_eq!(result["_meta"]["gld/workspace"]["id"], json!("remote-prod"));
        assert_eq!(result["_meta"]["gld/mode"], json!("read"));
    }

    /// 远端工具自己报的错是工具的话，不是连接出问题，外层不能改写成成功，
    /// 也不能翻译成 hub 自己的错误码。
    #[test]
    fn an_error_from_the_remote_tool_itself_is_passed_through() {
        let mut spy = RemoteSpy::new();
        spy.tool_fails = true;
        let fixture = remote_fixture(spy);

        let result = raw_call(
            &fixture.hub,
            "remote_read_file",
            json!({ "workspace": "prod", "path": "../../etc/passwd" }),
        );
        assert_eq!(result["isError"], json!(true), "{result}");
        assert_eq!(
            result["content"][0]["text"],
            json!("CCNM_E_PATH_OUTSIDE_ROOT"),
            "远端的诊断被改写了：{result}"
        );
    }

    /// 本地工具用在远端成员上：明确拒绝，**不在本机执行**。
    ///
    /// gld 本机也有 `search_text`、`list_files`，跟 ccnm 的同名工具不是一个
    /// 契约——悄悄在本机跑一遍，模型拿到的是另一台机器的答案。
    #[test]
    fn a_local_tool_aimed_at_a_remote_member_is_refused_and_runs_nowhere() {
        let fixture = remote_fixture(RemoteSpy::new());
        for tool in ["read_file", "search_text", "list_files", "exec_command"] {
            let refused = call(
                &fixture.hub,
                tool,
                json!({ "workspace": "prod", "path": "only-api.txt", "query": "x", "cmd": "id" }),
            );
            assert_eq!(
                refused["error"]["code"], "TOOL_IS_LOCAL_ONLY",
                "{tool}: {refused}"
            );
            // 报错要告诉模型该用哪个。
            assert!(
                refused["error"]["details"]["remote_tools"]
                    .to_string()
                    .contains("remote_read_file"),
                "{refused}"
            );
        }
        assert_eq!(fixture.spy.opens(), 0, "既没本地跑，也不该往远端转");
        assert!(
            !fixture
                .hub
                .contexts
                .lock()
                .expect("contexts")
                .contains_key(&fixture.remote.id),
            "远端成员不该有本机工具上下文"
        );
    }

    /// 远端工具用在本地成员上：一样拒绝，不往任何 bridge 转。
    #[test]
    fn a_remote_tool_aimed_at_a_local_member_is_refused_and_not_forwarded() {
        let fixture = remote_fixture(RemoteSpy::new());
        let refused = call(
            &fixture.hub,
            "remote_read_file",
            json!({ "workspace": "api", "path": "only-api.txt" }),
        );
        assert_eq!(
            refused["error"]["code"], "TOOL_IS_FOR_REMOTE_WORKSPACES",
            "{refused}"
        );
        assert_eq!(fixture.spy.opens(), 0, "本地成员不该开 bridge");
        assert!(
            !refused.to_string().contains("api secret"),
            "不该读到文件内容：{refused}"
        );
    }

    /// 远端成员不产生任何本机工作区状态：没有 ToolContext，也没有 exec 会话表。
    /// 这是验收项 H01 的后半句。
    #[test]
    fn a_remote_member_leaves_no_local_workspace_state() {
        let fixture = remote_fixture(RemoteSpy::new());
        let (response, routed) = fixture.hub.handle_request(
            &caller(),
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "remote_workspace_info",
                    "arguments": { "workspace": "prod" }
                }
            }),
        );
        assert_eq!(response["result"]["isError"], json!(false), "{response}");
        let routed = routed.expect("该记下落到了哪个成员");
        assert_eq!(routed.workspace_id, "remote-prod");
        assert!(routed.context.is_none(), "远端不该带本机工具上下文");
        assert!(fixture.hub.contexts.lock().expect("contexts").is_empty());
    }

    /// 少了必填参数在 hub 这边就拦下，不白开一条 bridge。
    #[test]
    fn a_remote_call_missing_a_required_argument_never_reaches_the_bridge() {
        let fixture = remote_fixture(RemoteSpy::new());
        let refused = call(
            &fixture.hub,
            "remote_read_file",
            json!({ "workspace": "prod" }),
        );
        assert_eq!(refused["error"]["code"], "MISSING_ARGUMENT", "{refused}");
        assert!(refused["error"]["details"]["missing"]
            .to_string()
            .contains("path"));
        assert_eq!(fixture.spy.opens(), 0);
    }

    /// bridge 起不来要说清是哪一种失败：ccnm 没装和网络抖了一下，
    /// 操作员要去看的地方完全不同。
    #[test]
    fn a_bridge_that_cannot_start_is_reported_as_such() {
        let mut spy = RemoteSpy::new();
        spy.cannot_start = true;
        let fixture = remote_fixture(spy);

        let failed = call(
            &fixture.hub,
            "remote_read_file",
            json!({ "workspace": "prod", "path": "a.rs" }),
        );
        assert_eq!(
            failed["error"]["code"], "REMOTE_BRIDGE_NOT_STARTED",
            "{failed}"
        );
        assert_eq!(failed["error"]["retryable"], json!(false), "{failed}");
        assert!(
            failed["summary"].as_str().unwrap_or("").contains("ccnm"),
            "得说出是哪个程序没起来：{failed}"
        );
    }

    /// list_workspaces 要分清哪些在别的机器上，**不给远端编一个本机路径**。
    #[test]
    fn list_workspaces_marks_the_remote_ones_and_invents_no_path() {
        let fixture = remote_fixture(RemoteSpy::new());
        let listed = call(&fixture.hub, LIST_WORKSPACES, json!({}));
        let workspaces = listed["workspaces"].as_array().expect("workspaces");
        assert_eq!(workspaces.len(), 2, "{listed}");

        let local = &workspaces[0];
        assert_eq!(local["kind"], json!("local"));
        assert_eq!(local["path"], json!(fixture.api.path));

        let remote = &workspaces[1];
        assert_eq!(remote["kind"], json!("remote"));
        assert_eq!(remote["mode"], json!("read"));
        assert!(remote.get("path").is_none(), "远端不该有 path：{remote}");
        assert!(
            remote["tools"].to_string().contains("remote_read_file"),
            "{remote}"
        );
        // 对面机器上的节点名和 workspace 名不外报，模型路由只需要 id。
        assert!(!listed.to_string().contains("server"), "{listed}");
    }

    #[test]
    fn list_workspaces_reports_the_authenticated_grant_across_its_lifecycle() {
        let fixture = fixture();
        let home = tempfile::tempdir().unwrap();
        let store = AccessStore::open_in(home.path()).unwrap();
        let create = || {
            store
                .create_grant(
                    GrantCreation {
                        name: "Private client name".into(),
                        scope: ProjectScope::AllProjects,
                        permissions: GrantPermissions::default(),
                        kind: CredentialKind::Token,
                        ttl: None,
                        allowed_origins: Vec::new(),
                    },
                    100,
                )
                .unwrap()
        };
        let list = |issued: &IssuedAccess| {
            let credential_id = &issued.record.credential.id;
            let auth = store
                .reader()
                .authenticate_token(HUB_SCOPE, credential_id, issued.secret.as_str(), 100)
                .unwrap();
            assert!(auth.read_only());
            let listed = call_as(&fixture.hub, &auth, LIST_WORKSPACES, json!({}));
            let response = listed.to_string();
            assert!(!response.contains(credential_id));
            assert!(!response.contains(issued.secret.as_str()));
            assert_eq!(
                listed["caller"],
                json!({"kind": "mcp", "grant_id": issued.record.grant.id, "credential": "token"})
            );
            listed["caller"]["grant_id"].clone()
        };

        let first = create();
        let first_id = list(&first);
        let rotated = store
            .rotate_grant(&first.record.grant.id, None, 100)
            .unwrap();
        assert_eq!(list(&rotated), first_id);
        store.revoke(&first.record.grant.id).unwrap();
        assert_ne!(list(&create()), first_id);
    }

    #[test]
    fn list_workspaces_projects_only_the_caller_kind_and_grant_id() {
        let fixture = fixture();
        let listed = operator_call(&fixture.hub, LIST_WORKSPACES, json!({}));
        for (subject, credential) in [
            (
                McpSubject::OAuth {
                    client_id: "private-client-id".into(),
                },
                "oauth",
            ),
            (McpSubject::Url, "url"),
            (
                McpSubject::Tunnel {
                    binding_id: "private-binding-id".into(),
                },
                "tunnel",
            ),
        ] {
            let kind = match &subject {
                McpSubject::OAuth { .. } => CredentialKind::OAuth,
                McpSubject::Url => CredentialKind::Url,
                _ => CredentialKind::Token,
            };
            let auth = AuthContext::verified_mcp(
                HUB_SCOPE,
                bearer_grant("own-grant", &[]).grant().unwrap().clone(),
                kind,
                subject,
            )
            .unwrap();
            let listed = call_as(&fixture.hub, &auth, LIST_WORKSPACES, json!({}));
            assert_eq!(
                listed["caller"],
                json!({"kind": "mcp", "grant_id": auth.id().grant_id().unwrap(), "credential": credential})
            );
            assert!(!listed.to_string().contains("private-"));
        }
        assert_eq!(listed["caller"], json!({"kind": "local_operator"}));
    }

    /// 一条 bridge 属于某个主体，不属于某个工作区名字（RFC-0002 5.3）。
    /// 换个 OAuth 客户端来调同一个远端成员，拿到的是另一条连接。
    #[test]
    fn two_principals_do_not_share_one_bridge() {
        let fixture = remote_fixture(RemoteSpy::new());
        let as_client = |client: &str| {
            let auth = oauth_client(client);
            let (response, _) = fixture.hub.handle_request(
                &auth,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "tools/call",
                    "params": {
                        "name": "remote_workspace_info",
                        "arguments": { "workspace": "prod" }
                    }
                }),
            );
            assert_eq!(response["result"]["isError"], json!(false), "{response}");
        };

        as_client("chatgpt");
        assert_eq!(fixture.spy.opens(), 1);
        as_client("chatgpt");
        assert_eq!(fixture.spy.opens(), 1, "同一个客户端该复用");
        as_client("claude");
        assert_eq!(fixture.spy.opens(), 2, "另一个客户端复用了别人的 bridge");
    }

    /// 成员被移出 hub：下一次请求就断掉它的 bridge，不等空闲到期。
    #[test]
    fn removing_a_remote_member_closes_its_bridge() {
        let fixture = remote_fixture(RemoteSpy::new());
        let ok = raw_call(
            &fixture.hub,
            "remote_workspace_info",
            json!({ "workspace": "prod" }),
        );
        assert_eq!(ok["isError"], json!(false), "{ok}");
        assert_eq!(fixture.spy.opens(), 1);

        let remote_id = fixture.remote.id.clone();
        update_fixed(&fixture.hub, |_, settings| {
            settings.hub.members.retain(|id| id != &remote_id);
        });

        let after = call(
            &fixture.hub,
            "remote_workspace_info",
            json!({ "workspace": "prod" }),
        );
        assert_eq!(after["error"]["code"], "WORKSPACE_NOT_IN_HUB", "{after}");
        assert_eq!(fixture.spy.closes(), 1, "摘掉了成员却没断连接");
    }

    // ---- 远端 coding ----

    /// 开一个 coding 会话，返回句柄。
    fn begin(fixture: &RemoteFixture) -> String {
        let out = operator_call(
            &fixture.hub,
            "remote_coding_begin",
            json!({ "workspace": "prod" }),
        );
        assert_eq!(out["ok"], true, "{out}");
        out["coding_handle"].as_str().expect("句柄").to_string()
    }

    #[test]
    fn repeating_begin_returns_the_same_live_writer() {
        let fixture = coding_fixture(RemoteSpy::new());
        let first = begin(&fixture);
        assert_eq!(begin(&fixture), first, "重复 begin 不能发第二把钥匙");
        assert_eq!(fixture.spy.opens(), 1);
    }

    #[test]
    fn generation_revokes_all_ccnm_clients_of_one_grant_and_no_other_owner() {
        use crate::generation::{child::test_dispatch_with_hub, wire::Op};

        let fixture = coding_fixture(RemoteSpy::new());
        let hub = Arc::new(fixture.hub);
        let dispatch = test_dispatch_with_hub(hub.clone());
        let grant_id = "ccnm-revocation-fixture";
        let oauth = |client: &str| {
            AuthContext::verified_mcp(
                HUB_SCOPE,
                bearer_grant(grant_id, &[]).grant().unwrap().clone(),
                CredentialKind::OAuth,
                McpSubject::OAuth {
                    client_id: client.into(),
                },
            )
            .unwrap()
        };
        let first = oauth("first");
        let second = oauth("second");
        let survivor = bearer_grant(&format!("{grant_id}-other"), &[]);
        let operator = AuthContext::local_operator();
        let open = |id: &str, auth: &AuthContext| {
            let member = CcnmMember {
                id: id.into(),
                ..fixture.remote.clone()
            };
            let handle = hub.connections.begin_coding(auth.id(), &member).unwrap();
            (member, handle)
        };
        let revoked = [(&first, open("a", &first)), (&second, open("b", &second))];
        let kept = [
            (&survivor, open("c", &survivor)),
            (&operator, open("d", &operator)),
        ];

        let revoke = || {
            let reply = dispatch(Op::RevokeGrant {
                grant_id: grant_id.into(),
            })
            .unwrap();
            assert_eq!(
                reply,
                json!({"stopped_commands":0, "stopped_agent_tasks":0})
            );
        };
        revoke();
        for (auth, (member, handle)) in revoked {
            assert!(matches!(
                hub.connections
                    .call_coding(auth.id(), &member, &handle, "read_output", json!({})),
                Err(CodingError::NoSuchSession)
            ));
        }
        // 延迟复查按原 GrantId，而不是按上一次清理过的成员列表。
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while hub.holds_connection("a") {
            assert!(std::time::Instant::now() < deadline, "原写槽未释放");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let replacement = (&survivor, open("a", &survivor));
        revoke();
        for (auth, (member, handle)) in kept.into_iter().chain([replacement]) {
            assert_eq!(
                hub.connections.begin_coding(auth.id(), &member).unwrap(),
                handle
            );
            hub.connections
                .call_coding(auth.id(), &member, &handle, "read_output", json!({}))
                .unwrap();
        }
        assert_eq!(fixture.spy.opens(), 5);
    }

    #[test]
    fn lowering_a_members_mode_retires_its_lease_even_if_coding_is_later_restored() {
        let fixture = coding_fixture(RemoteSpy::new());
        let first = begin(&fixture);
        let Members::Fixed(members) = &fixture.hub.members else {
            unreachable!()
        };
        members.lock().unwrap().remotes[0].max_mode = Mode::Read;
        let refused = operator_call(
            &fixture.hub,
            remote_tools::CODING_BEGIN,
            json!({"workspace": "prod"}),
        );
        assert_eq!(refused["error"]["code"], "REMOTE_IS_READ_ONLY");
        assert!(!fixture.hub.holds_connection(&fixture.remote.id));
        members.lock().unwrap().remotes[0].max_mode = Mode::Coding;
        let next = begin(&fixture);
        assert_ne!(first, next);
        let stale = operator_call(
            &fixture.hub,
            "remote_read_output",
            json!({"workspace":"prod", "coding_handle":first, "output_ref":"old"}),
        );
        assert_eq!(stale["error"]["code"], "REMOTE_CODING_HANDLE_UNKNOWN");
        assert_eq!(fixture.spy.opens(), 2);
        assert!(fixture.spy.calls().is_empty());
    }

    /// 远端那台机器上的 ccnm 比这份名单老：**在 gld 这边就拒**，说清楚是
    /// 版本的事，而且调用一个字节都没发出去。
    #[test]
    fn a_remote_ccnm_that_is_too_old_is_named_not_guessed_at() {
        let fixture = coding_fixture(RemoteSpy::new().without_tools(&["stop_command"]));
        let handle = begin(&fixture);
        let refused = operator_raw_call(
            &fixture.hub,
            "remote_stop_command",
            json!({ "workspace": "prod", "coding_handle": handle, "output_ref": "r-0000" }),
        );
        let text = refused["content"][0]["text"].as_str().unwrap_or_default();
        assert_eq!(
            refused["structuredContent"]["error"]["code"], "REMOTE_TOOL_UNSUPPORTED",
            "{refused}"
        );
        assert_eq!(
            refused["structuredContent"]["error"]["retryable"],
            json!(false),
            "重试也没用，要升级远端的 ccnm：{refused}"
        );
        assert!(text.contains("Upgrade ccnm"), "{text}");
        assert!(
            fixture.spy.calls().is_empty(),
            "不该发出去：{:?}",
            fixture.spy.calls()
        );

        // 会话还在：被拒的那次调用没碰传输层，句柄不该跟着作废。
        let ok = operator_raw_call(
            &fixture.hub,
            "remote_exec_command",
            json!({ "workspace": "prod", "coding_handle": handle, "cmd": ["true"] }),
        );
        assert_eq!(ok["isError"], json!(false), "{ok}");
    }

    /// 老版本 ccnm 会**悄悄忽略**不认识的参数（它的参数结构体不拒绝未知字段），
    /// 于是 `run_in_background` 等于没写、命令在前台跑满 timeout，而模型以为
    /// 自己起了一个后台命令。所以这种参数也在这边拒，并且不能报成
    /// `REMOTE_OUTCOME_UNKNOWN`——远端什么都没做，没有半截状态要人去核对。
    #[test]
    fn an_argument_an_older_remote_would_ignore_is_refused_here() {
        let fixture =
            coding_fixture(RemoteSpy::new().without_argument("exec_command", "run_in_background"));
        let handle = begin(&fixture);
        let refused = operator_raw_call(
            &fixture.hub,
            "remote_exec_command",
            json!({ "workspace": "prod", "coding_handle": handle,
                "cmd": ["npm", "run", "dev"], "run_in_background": true }),
        );
        assert_eq!(
            refused["structuredContent"]["error"]["code"], "REMOTE_TOOL_UNSUPPORTED",
            "{refused}"
        );
        assert_ne!(
            refused["structuredContent"]["error"]["code"], "REMOTE_OUTCOME_UNKNOWN",
            "没发出去就不是'做没做不知道'"
        );
        assert!(fixture.spy.calls().is_empty());
    }

    /// `wait_ms` 超过 hub 自己的调用预算：在这边拒，不替它改小。
    ///
    /// 改小的话调用方会以为自己等满了；而真发出去的话，这次调用会在 60 秒
    /// 被当成传输层出问题，连接一丢，远端 ccnm 会把这个会话起的后台命令
    /// 一起停掉——模型等于自己把要等的那个命令弄没了。
    #[test]
    fn a_wait_longer_than_the_call_budget_is_refused_before_it_is_sent() {
        let fixture = coding_fixture(RemoteSpy::new());
        let handle = begin(&fixture);
        let refused = operator_raw_call(
            &fixture.hub,
            "remote_read_output",
            json!({ "workspace": "prod", "coding_handle": handle,
                "output_ref": "r-0000", "wait_ms": 600_000 }),
        );
        assert_eq!(
            refused["structuredContent"]["error"]["code"], "ARGUMENT_OUT_OF_RANGE",
            "{refused}"
        );
        assert_eq!(
            refused["structuredContent"]["error"]["details"]["max"],
            json!(crate::bridge::tools::MAX_WAIT_MS)
        );
        assert!(fixture.spy.calls().is_empty(), "不该发出去");

        // 预算之内的照常发，参数原样带过去。
        let ok = operator_raw_call(
            &fixture.hub,
            "remote_read_output",
            json!({ "workspace": "prod", "coding_handle": handle,
                "output_ref": "r-0000", "wait_ms": 5_000 }),
        );
        assert_eq!(ok["isError"], json!(false), "{ok}");
        let calls = fixture.spy.calls();
        assert_eq!(calls[0]["arguments"]["wait_ms"], json!(5_000), "{calls:?}");
    }

    /// 前台 `exec_command` 不给期限时，hub 替它填一个自己撑得住的。
    ///
    /// **这是唯一一处替调用方改参数**，因为不改必踩：ccnm 那边不给 `timeout_ms`
    /// 就是 120 秒，比 hub 的 60 秒调用预算长一倍。真让它跑满，这次调用会在
    /// 60 秒被当成传输层出问题，连接一丢，远端把这个会话起的**所有后台命令**
    /// 一起停掉——出事的是前台这条，陪葬的是后台那些，而模型只看到一句超时。
    #[test]
    fn a_foreground_command_gets_a_deadline_the_hub_can_wait_out() {
        let fixture = coding_fixture(RemoteSpy::new());
        let handle = begin(&fixture);

        let ok = operator_raw_call(
            &fixture.hub,
            "remote_exec_command",
            json!({ "workspace": "prod", "coding_handle": handle, "cmd": ["cargo", "test"] }),
        );
        assert_eq!(ok["isError"], json!(false), "{ok}");
        assert_eq!(
            fixture.spy.calls()[0]["arguments"]["timeout_ms"],
            json!(crate::bridge::tools::MAX_FOREGROUND_TIMEOUT_MS),
            "前台没给期限就该填上 hub 撑得住的那个"
        );

        // 自己给的、撑得住的期限原样带过去，一个字不改。
        let ok = operator_raw_call(
            &fixture.hub,
            "remote_exec_command",
            json!({ "workspace": "prod", "coding_handle": handle,
                "cmd": ["cargo", "test"], "timeout_ms": 3_000 }),
        );
        assert_eq!(ok["isError"], json!(false), "{ok}");
        assert_eq!(
            fixture.spy.calls()[1]["arguments"]["timeout_ms"],
            json!(3_000)
        );

        // 后台命令不管：调用立刻返回，期限是那条命令自己的事。
        let ok = operator_raw_call(
            &fixture.hub,
            "remote_exec_command",
            json!({ "workspace": "prod", "coding_handle": handle,
                "cmd": ["npm", "run", "dev"], "run_in_background": true }),
        );
        assert_eq!(ok["isError"], json!(false), "{ok}");
        assert_eq!(
            fixture.spy.calls()[2]["arguments"].get("timeout_ms"),
            None,
            "后台调用不该被塞一个期限进去"
        );
    }

    /// 前台要一个比 hub 调用预算还长的期限：在这边拒，并指路 `run_in_background`。
    ///
    /// 不替它改小——那和 `wait_ms` 一样，改小它会以为自己拿到了那么久。
    #[test]
    fn a_foreground_deadline_past_the_call_budget_is_refused_and_says_what_to_do() {
        let fixture = coding_fixture(RemoteSpy::new());
        let handle = begin(&fixture);
        let refused = operator_raw_call(
            &fixture.hub,
            "remote_exec_command",
            json!({ "workspace": "prod", "coding_handle": handle,
                "cmd": ["cargo", "build", "--release"], "timeout_ms": 600_000 }),
        );
        assert_eq!(
            refused["structuredContent"]["error"]["code"], "ARGUMENT_OUT_OF_RANGE",
            "{refused}"
        );
        assert_eq!(
            refused["structuredContent"]["error"]["details"]["max"],
            json!(crate::bridge::tools::MAX_FOREGROUND_TIMEOUT_MS)
        );
        let text = refused["structuredContent"]["error"]["message"]
            .as_str()
            .unwrap_or_default();
        assert!(text.contains("run_in_background"), "{text}");
        assert!(fixture.spy.calls().is_empty(), "不该发出去");

        // 同样长的期限，后台要就给：那条调用立刻返回，撞不上 hub 的预算。
        let ok = operator_raw_call(
            &fixture.hub,
            "remote_exec_command",
            json!({ "workspace": "prod", "coding_handle": handle,
                "cmd": ["cargo", "build", "--release"],
                "timeout_ms": 600_000, "run_in_background": true }),
        );
        assert_eq!(ok["isError"], json!(false), "{ok}");
        assert_eq!(
            fixture.spy.calls()[0]["arguments"]["timeout_ms"],
            json!(600_000)
        );
    }

    /// 远端返回的图片块原样回来：`remote_view_image` 和 `remote_read_notebook`
    /// 靠它，而 H04 要的就是 content 一个字不改。
    #[test]
    fn an_image_from_the_remote_comes_back_as_an_image() {
        let picture = json!({
            "content": [
                { "type": "text", "text": "shots/red.png: PNG, 73 bytes" },
                { "type": "image", "data": "iVBORw0KGgo=", "mimeType": "image/png" }
            ],
            "isError": false
        });
        let fixture = remote_fixture(RemoteSpy::new().answering(picture.clone()));
        let result = operator_raw_call(
            &fixture.hub,
            "remote_view_image",
            json!({ "workspace": "prod", "path": "shots/red.png" }),
        );
        assert_eq!(result["content"], picture["content"], "{result}");
        assert_eq!(fixture.spy.calls()[0]["name"], json!("view_image"));
    }

    /// 只读成员不该看到任何 coding 工具——列出来只会引着模型去试。
    #[test]
    fn a_read_only_remote_member_is_shown_no_coding_tool() {
        let names = |f: &RemoteFixture| -> Vec<String> {
            f.hub
                .list_tools()
                .iter()
                .filter_map(|t| t["name"].as_str().map(str::to_string))
                .collect()
        };

        let read_only = names(&remote_fixture(RemoteSpy::new()));
        assert!(
            read_only.contains(&"remote_read_file".into()),
            "{read_only:?}"
        );
        for forbidden in [
            "remote_coding_begin",
            "remote_apply_patch",
            "remote_exec_command",
        ] {
            assert!(
                !read_only.contains(&forbidden.into()),
                "{forbidden} 不该列出来"
            );
        }

        let coding = names(&coding_fixture(RemoteSpy::new()));
        for expected in [
            "remote_coding_begin",
            "remote_coding_end",
            "remote_apply_patch",
            "remote_exec_command",
            "remote_read_output",
            "remote_stop_command",
        ] {
            assert!(coding.contains(&expected.into()), "少了 {expected}");
        }
    }

    /// 只读成员上硬调 begin：拒绝，并告诉操作员怎么放开。
    #[test]
    fn a_read_only_member_refuses_to_open_a_writing_session() {
        let fixture = remote_fixture(RemoteSpy::new());
        let out = operator_call(
            &fixture.hub,
            "remote_coding_begin",
            json!({ "workspace": "prod" }),
        );
        assert_eq!(out["error"]["code"], "REMOTE_IS_READ_ONLY", "{out}");
        let summary = out["summary"].as_str().unwrap_or("");
        assert!(
            summary.contains("gld remote add") && summary.contains("--mode read"),
            "得说清楚操作员怎么放开：{out}"
        );
        assert_eq!(fixture.spy.opens(), 0, "连都不该连");

        // 拿不到句柄，写工具也就无从调起——句柄只能由 begin 发，而 begin
        // 在只读成员上过不去。这是"只收紧不放宽"在远端这一侧的样子。
        let forged = operator_call(
            &fixture.hub,
            "remote_apply_patch",
            json!({ "workspace": "prod", "coding_handle": "rc-whatever",
                "files": [{ "op": "delete", "path": "a.rs", "version": "1" }] }),
        );
        assert_eq!(forged["error"]["code"], "REMOTE_IS_READ_ONLY", "{forged}");
        assert_eq!(fixture.spy.opens(), 0, "还是一条都不该开");
    }

    /// 只读 grant 可以读已授权成员，但硬发 begin 不会打开写连接。
    #[test]
    fn a_read_only_grant_cannot_open_a_remote_writer() {
        let fixture = coding_fixture(RemoteSpy::new());
        let reader = granted(McpSubject::Token, &[&fixture.remote.id], true);
        let ask = |tool: &str, args: Value| -> Value {
            let (response, _) = fixture.hub.handle_request(
                &reader,
                &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                     "params": { "name": tool, "arguments": args } }),
            );
            response["result"]["structuredContent"].clone()
        };

        let refused = ask("remote_coding_begin", json!({ "workspace": "prod" }));
        assert_eq!(
            refused["error"]["code"], "GRANT_CANNOT_WRITE_REMOTE",
            "{refused}"
        );
        assert_eq!(fixture.spy.opens(), 0);

        // 范围内的只读仍可用，且不会创建写连接。
        let (response, _) = fixture.hub.handle_request(
            &reader,
            &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                 "params": { "name": "remote_read_file",
                             "arguments": { "workspace": "prod", "path": "a.rs" } } }),
        );
        assert_eq!(response["result"]["isError"], json!(false), "{response}");
    }

    /// 一轮完整的写：begin → patch → exec → 读输出 → end。
    #[test]
    fn a_writing_session_carries_the_handle_through_every_call() {
        let fixture = coding_fixture(RemoteSpy::new());
        let handle = begin(&fixture);
        assert!(handle.starts_with("rc-"), "{handle}");

        for (tool, args) in [
            (
                "remote_apply_patch",
                json!({ "files": [{ "op": "add", "path": "new.rs", "content": "x" }] }),
            ),
            ("remote_exec_command", json!({ "cmd": ["cargo", "test"] })),
            ("remote_read_output", json!({ "output_ref": "out-1" })),
        ] {
            let mut full = args.clone();
            full["workspace"] = json!("prod");
            full["coding_handle"] = json!(handle);
            let out = operator_raw_call(&fixture.hub, tool, full);
            assert_eq!(out["isError"], json!(false), "{tool}: {out}");
            assert_eq!(out["_meta"]["gld/mode"], json!("coding"), "{tool}");
        }

        // 转发的是 ccnm 的名字，句柄和 workspace 都没跟着出去。
        let calls = fixture.spy.calls();
        let names: Vec<&str> = calls.iter().filter_map(|c| c["name"].as_str()).collect();
        assert_eq!(
            names,
            vec!["apply_patch", "exec_command", "read_output"],
            "{names:?}"
        );
        for c in &calls {
            let args = &c["arguments"];
            assert!(args.get("coding_handle").is_none(), "句柄不该转发：{args}");
            assert!(args.get("workspace").is_none(), "路由字段不该转发：{args}");
        }
        // cmd 原样是数组，不会被拍成 shell 字符串。
        assert_eq!(calls[1]["arguments"]["cmd"], json!(["cargo", "test"]));

        let closed = operator_call(
            &fixture.hub,
            "remote_coding_end",
            json!({ "workspace": "prod", "coding_handle": handle }),
        );
        assert_eq!(closed["ok"], true, "{closed}");
        assert_eq!(fixture.spy.closes(), 1, "关了会话就该断连接，把写锁还回去");
    }

    /// 不带句柄、或者带一个编的句柄：都拒，而且不往远端发。
    #[test]
    fn a_write_without_a_valid_handle_never_reaches_the_remote() {
        let fixture = coding_fixture(RemoteSpy::new());
        let patch = json!({ "files": [{ "op": "delete", "path": "a.rs", "version": "1" }] });

        let mut no_handle = patch.clone();
        no_handle["workspace"] = json!("prod");
        let out = operator_call(&fixture.hub, "remote_apply_patch", no_handle);
        assert_eq!(out["error"]["code"], "MISSING_ARGUMENT", "{out}");
        assert!(
            out["summary"]
                .as_str()
                .unwrap_or("")
                .contains("remote_coding_begin"),
            "得告诉它先去哪儿拿句柄：{out}"
        );

        let mut made_up = patch;
        made_up["workspace"] = json!("prod");
        made_up["coding_handle"] = json!("rc-0000000000000000");
        let out = operator_call(&fixture.hub, "remote_apply_patch", made_up);
        assert_eq!(
            out["error"]["code"], "REMOTE_CODING_HANDLE_UNKNOWN",
            "{out}"
        );

        assert_eq!(fixture.spy.opens(), 0, "一条 bridge 都不该开");
        assert!(fixture.spy.calls().is_empty(), "什么都不该发出去");
    }

    /// 写到一半断了：报 outcome unknown，**不标可重试**。
    ///
    /// 重发一次 apply_patch 或 exec_command 可能是第二次执行（验收项 H07）。
    #[test]
    fn a_write_that_loses_the_connection_reports_an_unknown_outcome() {
        let mut spy = RemoteSpy::new();
        spy.black_hole = true;
        let fixture = coding_fixture(spy);
        let handle = begin(&fixture);

        let out = operator_call(
            &fixture.hub,
            "remote_exec_command",
            json!({ "workspace": "prod", "coding_handle": handle, "cmd": ["rm", "-rf", "build"] }),
        );
        assert_eq!(out["error"]["code"], "REMOTE_OUTCOME_UNKNOWN", "{out}");
        assert_eq!(
            out["error"]["retryable"],
            json!(false),
            "绝不能标可重试：{out}"
        );
        assert_eq!(out["error"]["details"]["outcome"], json!("unknown"));
        assert!(
            out["summary"]
                .as_str()
                .unwrap_or("")
                .contains("do not just resend"),
            "{out}"
        );
    }

    // ---- 写入互斥（验收项 H06）----

    /// ccnm 冻结协议的 `docs/protocol/fixtures-mcp/start-refused-busy.json`，
    /// 2026-09-16 逐字抄来。工作树被另一个会话占着时，bridge 在 MCP 握手之前
    /// 就退出，这段是它 stderr 上留下的全部内容。
    ///
    /// **后面那几行是给人的排查指引**，fixture 的 `$note` 写明措辞会变。
    /// 抄全了才测得出「只看消息第一行」这件事。
    const FIXTURE_GUARD_BUSY: &str = "CCNM_E_POLICY:\n\
     workspace write guard is busy; another session still owns this working tree\n\
     who holds it, on the Runtime Node: the `held <session> <workspace>` file in\n\
     ${XDG_STATE_HOME:-~/.local/state}/ccnm/write-guards/\n\
     `ccnm status` alone does not prove nobody is using it: a --print run holds\n\
     this guard and never appears there";

    /// 同上，`start-refused-guard-unknown.json`。
    const FIXTURE_GUARD_UNKNOWN: &str =
    "CCNM_E_POLICY:\nworkspace write guard state is unknown; refusing to transfer write authority";

    /// ccnm `write_guard.rs` 里第三种：上一个持有者被打断，留下了 `held` 标记。
    /// 它那句话的措辞被 ccnm 自己的 p12 dogfood 测试锁住，恢复步骤是追加在后面的。
    const FIXTURE_GUARD_LEFT_HELD: &str = "CCNM_E_POLICY:\n\
     workspace write guard was left held by an interrupted process; old children may still exist, so authority is not transferred automatically\n\
     recover on the Runtime Node, in this order:\n\
     1. prove the old ones are gone: `ccnm status <workspace>` AND a process list\n\
     never clear it just because time passed";

    /// 远端写锁被别人占着 vs 状态说不清，是两个错，给的指示相反。
    #[test]
    fn a_busy_lock_and_an_unknown_lock_are_not_the_same_error() {
        let busy = classify_startup_failure(FIXTURE_GUARD_BUSY);
        assert_eq!(busy.0, "REMOTE_WRITE_LOCK_BUSY");
        assert!(busy.2, "别人占着，等一会儿可以再试");

        for text in [FIXTURE_GUARD_UNKNOWN, FIXTURE_GUARD_LEFT_HELD] {
            let unknown = classify_startup_failure(text);
            assert_eq!(unknown.0, "REMOTE_WRITE_LOCK_UNKNOWN", "{text}");
            assert!(
            !unknown.2,
            "状态说不清绝不能标可重试：重试到它「好了」的另一种可能，是两个 Agent 同时改一棵树。{text}"
        );
        }

        // 认不出来就按老样子走，宁可少标一个 unknown。
        assert_eq!(
            classify_startup_failure("connection reset by peer").0,
            "REMOTE_BRIDGE_CLOSED"
        );
    }

    /// **只看消息的第一行**，不在整段 stderr 上做包含匹配。
    ///
    /// busy 那条的排查指引里带着 `held <session>`、`this guard` 这些词。
    /// 在整段上匹配的话，ccnm 哪天把指引改成带 "state is unknown" 的一句，
    /// 一个本来可以重试的 busy 就会被读成"要人工介入"。
    #[test]
    fn only_the_first_message_line_decides_which_failure_it_is() {
        assert!(
            FIXTURE_GUARD_BUSY.contains("held <session>"),
            "fixture 抄得不全，这条测试就没意义了"
        );
        assert_eq!(
            classify_startup_failure(FIXTURE_GUARD_BUSY).0,
            "REMOTE_WRITE_LOCK_BUSY"
        );

        // 指引里出现 unknown 的字样也不该改变判断。
        let noisy =
            format!("{FIXTURE_GUARD_BUSY}\nif the guard state is unknown, see docs/operations.md");
        assert_eq!(
            classify_startup_failure(&noisy).0,
            "REMOTE_WRITE_LOCK_BUSY",
            "被排查指引带偏了"
        );
    }

    /// 受限客户端在本机操作员持有写会话时被拒，原会话继续有效。
    #[test]
    fn a_client_cannot_replace_the_local_operators_remote_writer() {
        let fixture = coding_fixture(RemoteSpy::new());
        let handle = begin(&fixture);
        let refused = call_as(
            &fixture.hub,
            &oauth_client("another-client"),
            "remote_coding_begin",
            json!({ "workspace":"prod" }),
        );
        assert_eq!(
            refused["error"]["code"], "REMOTE_WRITE_LOCK_BUSY",
            "{refused}"
        );
        assert_eq!(refused["error"]["retryable"], true, "{refused}");
        assert_eq!(fixture.spy.opens(), 1);
        let result = operator_raw_call(
            &fixture.hub,
            "remote_apply_patch",
            json!({"workspace":"prod","coding_handle":handle,"files":[]}),
        );
        assert_eq!(result["isError"], false, "{result}");
    }

    /// 写锁被占着的时候，**只读照常**——ccnm 的 read 模式不碰这把锁（协议 4.4）。
    #[test]
    fn a_busy_writer_does_not_block_reading() {
        let mut spy = RemoteSpy::new();
        spy.coding_opens_allowed = 0; // coding 一律 busy
        let fixture = coding_fixture(spy);

        let refused = operator_call(
            &fixture.hub,
            "remote_coding_begin",
            json!({ "workspace": "prod" }),
        );
        assert_eq!(
            refused["error"]["code"], "REMOTE_WRITE_LOCK_BUSY",
            "{refused}"
        );

        let read = operator_raw_call(
            &fixture.hub,
            "remote_read_file",
            json!({ "workspace": "prod", "path": "src/main.rs" }),
        );
        assert_eq!(read["isError"], json!(false), "只读不该被写锁挡住：{read}");
    }

    /// 同一个会话上的两个调用串行，第二个拿到的是"忙"。
    ///
    /// **并发本身在 session 层测**（那儿能把等待宽限调短，不用真等两秒）：
    /// `bridge::session::a_second_call_on_one_session_waits_briefly_then_says_busy`。
    /// 这里只钉住它到了 hub 这一层长什么样——尤其是**可重试**：等前一个完事
    /// 就行，跟"远端做没做不知道"是两回事，后者绝不能标可重试。
    #[test]
    fn a_busy_session_is_retryable_unlike_an_unknown_outcome() {
        let member = CcnmMember {
            id: "m1".into(),
            name: "prod".into(),
            ccnm_bin: "ccnm".into(),
            node: "work".into(),
            workspace: "server".into(),
            max_mode: Mode::Coding,
        };
        let busy = coding_failure("remote_apply_patch", &member, CodingError::Busy);
        let writer = coding_failure(remote_tools::CODING_BEGIN, &member, CodingError::WriterBusy);
        assert_eq!(writer["error"]["code"], "REMOTE_WRITE_LOCK_BUSY");
        assert_eq!(writer["error"]["details"]["reason"], "writer_busy");
        assert_eq!(writer["error"]["retryable"], true);
        assert_eq!(busy["error"]["code"], "REMOTE_CODING_BUSY");
        assert_eq!(busy["error"]["retryable"], json!(true), "{busy}");
        assert!(
            busy["summary"]
                .as_str()
                .unwrap_or("")
                .contains("one call at a time"),
            "{busy}"
        );

        // 对照：断在半路的那个绝不可重试。
        let unknown = coding_failure(
            "remote_apply_patch",
            &member,
            CodingError::Peer(PeerError::Closed {
                method: "tools/call".into(),
                stderr: String::new(),
            }),
        );
        assert_eq!(unknown["error"]["code"], "REMOTE_OUTCOME_UNKNOWN");
        assert_eq!(unknown["error"]["retryable"], json!(false), "{unknown}");
        // 连接一丢，远端就把这个会话起的后台命令全停了（ccnm 协议第 6 节）。
        // 这件事是确定的，得说出来——不然模型只知道"这次调用结果未知"，会
        // 以为它起的那个构建还在跑。
        assert!(
            unknown["error"]["message"]
                .as_str()
                .unwrap_or("")
                .contains("running in the background"),
            "{unknown}"
        );
    }

    /// 前一个跑完之后，同一个句柄接着能用——"忙"是暂时的，不是会话作废了。
    #[test]
    fn the_session_still_works_after_the_busy_call_finishes() {
        let fixture = coding_fixture(RemoteSpy::new());
        let handle = begin(&fixture);

        for path in ["a.txt", "b.txt"] {
            let out = operator_raw_call(
                &fixture.hub,
                "remote_apply_patch",
                json!({ "workspace": "prod", "coding_handle": handle,
                    "files": [{ "op": "add", "path": path, "content": "1" }] }),
            );
            assert_eq!(out["isError"], json!(false), "串行跑完照样能用：{out}");
        }
    }

    #[test]
    fn duplicate_names_must_be_disambiguated_by_id() {
        let fixture = fixture();
        let web_id = fixture.web.id.clone();
        update_fixed(&fixture.hub, |profiles, _| {
            profiles
                .iter_mut()
                .find(|p| p.id == web_id)
                .expect("web")
                .name = "api".into();
        });

        let ambiguous = operator_call(
            &fixture.hub,
            "read_file",
            json!({ "workspace": "api", "path": "only-api.txt" }),
        );
        assert_eq!(
            ambiguous["error"]["code"], "WORKSPACE_AMBIGUOUS",
            "{ambiguous}"
        );

        let by_id = operator_call(
            &fixture.hub,
            "read_file",
            json!({ "workspace": fixture.web.id, "path": "only-web.txt" }),
        );
        assert_eq!(by_id["ok"], true, "{by_id}");
    }

    /// 远端那台机器上的 MCP server（ccnm P49）：跟 exec 一样要 coding 句柄，
    /// 参数原样转，`arguments` 是对象、不会被拍平。
    #[test]
    fn a_remote_mcp_call_goes_through_the_coding_session() {
        let fixture = coding_fixture(RemoteSpy::new());
        let without = operator_raw_call(
            &fixture.hub,
            "remote_call_mcp_tool",
            json!({ "workspace": "prod", "server": "db" }),
        );
        assert_eq!(
            without["structuredContent"]["error"]["code"],
            json!("MISSING_ARGUMENT"),
            "没有句柄就不起远端的 server：{without}"
        );
        let handle = begin(&fixture);
        let out = operator_raw_call(
            &fixture.hub,
            "remote_call_mcp_tool",
            json!({
                "workspace": "prod", "coding_handle": handle,
                "server": "db", "tool": "query", "arguments": { "sql": "select 1" }
            }),
        );
        assert_eq!(out["isError"], json!(false), "{out}");
        let calls = fixture.spy.calls();
        assert_eq!(calls[0]["name"], json!("call_mcp_tool"));
        assert_eq!(
            calls[0]["arguments"],
            json!({ "server": "db", "tool": "query", "arguments": { "sql": "select 1" } })
        );
    }

    /// 远端只在有 server 可转时才列这个工具。没列的时候，要说的是"那边没东西
    /// 可转"，不是"去升级 ccnm"。
    #[test]
    fn a_remote_with_nothing_to_relay_is_not_blamed_on_its_version() {
        let fixture = coding_fixture(RemoteSpy::new().without_tools(&["call_mcp_tool"]));
        let handle = begin(&fixture);
        let refused = operator_raw_call(
            &fixture.hub,
            "remote_call_mcp_tool",
            json!({ "workspace": "prod", "coding_handle": handle }),
        );
        assert_eq!(
            refused["structuredContent"]["error"]["code"],
            json!("REMOTE_TOOL_UNSUPPORTED")
        );
        let text = refused["content"][0]["text"].as_str().unwrap_or_default();
        assert!(text.contains("offers no MCP server to relay"), "{text}");
        assert!(!text.contains("Upgrade ccnm"), "{text}");
        assert!(fixture.spy.calls().is_empty());
    }
}

// ---- 本机装好的 MCP server（RFC-0006）----

#[cfg(feature = "machine-mcp")]
use relay_mcp_tests::*;

#[cfg(feature = "machine-mcp")]
mod relay_mcp_tests {
    use super::*;
    pub(super) use std::sync::atomic::{AtomicUsize, Ordering};

    /// 每开一条连接记一次数，连上的是内存里的 server（两个工具，调用回显参数）。
    struct Counting(Arc<AtomicUsize>);

    impl toexec_mcp::Open for Counting {
        fn open(
            &self,
            _server: &toexec_mcp::Server,
        ) -> Result<Box<dyn toexec_mcp::Transport>, toexec_mcp::Error> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(toexec_mcp::scripted::plain_server("2025-06-18")))
        }

        fn me(&self) -> (&str, &str) {
            ("gld-test", "0")
        }
    }

    /// 装了 context7 和 desktop-commander，开了 `on` 里那几个。
    pub(super) fn relay_hub(
        on: &[&str],
        profile: &str,
    ) -> (Hub, Arc<AtomicUsize>, tempfile::TempDir) {
        crate::home::isolate_for_tests();
        let (dir, api) = workspace("api", &[]);
        let mut settings = AppSettings::default();
        settings.hub.members = vec![api.id.clone()];
        settings.hub.tool_profile = profile.into();
        settings.relayed_mcp_servers = on.iter().map(|name| name.to_string()).collect();
        let opened = Arc::new(AtomicUsize::new(0));
        let installed = Installed {
            servers: vec![
                crate::machine_mcp::relay::tests::server("context7", "npx"),
                crate::machine_mcp::relay::tests::server("desktop-commander", "npx"),
            ],
            ..Installed::default()
        };
        let hub = Hub::fixed(
            &settings.hub.clone(),
            Fixed {
                profiles: vec![api],
                remotes: Vec::new(),
                settings,
            },
        )
        .with_relay(Box::new(Counting(opened.clone())), installed);
        (hub, opened, dir)
    }

    pub(super) fn relay_call(hub: &Hub, auth: &AuthContext, tool: &str, arguments: Value) -> Value {
        let (response, _) = hub.handle_request(
            auth,
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": tool, "arguments": arguments }
            }),
        );
        response["result"].clone()
    }

    pub(super) fn listed(hub: &Hub) -> Vec<Value> {
        hub.list_tools()
    }

    pub(super) fn named<'a>(tools: &'a [Value], name: &str) -> Option<&'a Value> {
        tools.iter().find(|tool| tool["name"] == json!(name))
    }

    #[test]
    fn the_relay_tools_show_up_only_when_a_server_is_turned_on() {
        let (hub, _, _dir) = relay_hub(&[], "compact");
        assert!(
            named(&listed(&hub), "list_mcp_tools").is_none(),
            "一个都没开就不列"
        );

        let (hub, opened, _dir) = relay_hub(&["context7"], "compact");
        let tools = listed(&hub);
        for name in ["list_mcp_tools", "call_mcp_tool", "read_mcp_result"] {
            let tool = named(&tools, name).unwrap_or_else(|| panic!("{name} 该列出来"));
            let required = tool["inputSchema"]["required"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            assert!(
                !required.contains(&json!("workspace")),
                "{name} 不属于任何工作区"
            );
        }
        let description = named(&tools, "list_mcp_tools").unwrap()["description"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(
            description.contains("context7 (local process)"),
            "{description}"
        );
        assert!(!description.contains("desktop-commander"), "没开的不能出现");
        let (init, _) = hub.handle_request(
            &caller(),
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
        );
        assert!(init["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("list_mcp_tools"));
        assert_eq!(opened.load(Ordering::SeqCst), 0, "列工具不起 server");
    }

    #[test]
    fn a_read_only_service_relays_nothing() {
        let (hub, opened, _dir) = relay_hub(&["context7"], "read-only");
        assert!(named(&listed(&hub), "call_mcp_tool").is_none());
        let refused = relay_call(
            &hub,
            &caller(),
            "call_mcp_tool",
            json!({ "server": "context7", "tool": "echo" }),
        );
        assert_eq!(
            refused["structuredContent"]["error"]["code"],
            json!("TOOL_NOT_ALLOWED")
        );
        assert_eq!(opened.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_relayed_call_needs_no_workspace_and_each_client_gets_its_own_server() {
        let (hub, opened, _dir) = relay_hub(&["context7"], "compact");
        let args = json!({ "server": "context7", "tool": "echo", "arguments": { "q": 1 } });
        let result = relay_call(&hub, &caller(), "call_mcp_tool", args.clone());
        assert_eq!(result["isError"], json!(false), "{result}");
        assert_eq!(result["content"][0]["text"], json!("{\"q\":1}"));
        relay_call(&hub, &caller(), "call_mcp_tool", args.clone());
        assert_eq!(opened.load(Ordering::SeqCst), 1, "同一个调用方复用一条");
        relay_call(&hub, &oauth_client("other"), "call_mcp_tool", args.clone());
        assert_eq!(opened.load(Ordering::SeqCst), 2, "另一个客户端另起一个");

        let off = relay_call(
            &hub,
            &caller(),
            "call_mcp_tool",
            json!({ "server": "desktop-commander", "tool": "start_process" }),
        );
        assert_eq!(
            off["structuredContent"]["error"]["code"],
            json!("MCP_SERVER_UNKNOWN"),
            "装了但没开的，和没装的一样"
        );

        update_fixed(&hub, |_, settings| settings.relayed_mcp_servers.clear());
        assert!(hub.relay.has_connection("context7", &caller().tag()));
        // 随便调一个别的工具，被关掉的 server 就跟着收了。
        call(&hub, LIST_WORKSPACES, json!({}));
        assert!(!hub.relay.has_connection("context7", &caller().tag()));
        let gone = relay_call(&hub, &caller(), "call_mcp_tool", args);
        assert_eq!(
            gone["structuredContent"]["error"]["code"],
            json!("MCP_SERVER_UNKNOWN"),
            "关掉之后下一次调用就不给了"
        );
        assert_eq!(opened.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn machine_mcp_discovery_and_execution_use_separate_capability_checks() {
        let (hub, opened, _dir) = relay_hub(&["context7"], "compact");
        let mut grant = caller().grant().unwrap().clone();
        grant.permissions.write = false;
        let reader =
            AuthContext::verified_mcp(HUB_SCOPE, grant, CredentialKind::Token, McpSubject::Token)
                .unwrap();
        let names = tool_names(&hub, &reader);
        assert!(names.iter().any(|name| name == machine_mcp::relay::LIST));
        assert!(!names.iter().any(|name| name == machine_mcp::relay::CALL));
        assert!(!names.iter().any(|name| name == work_sessions::TOOL));
        let (_, settings) = hub.snapshot().unwrap();
        let denied = hub.call_relay(
            &reader,
            machine_mcp::relay::CALL,
            &json!({"server":"context7","tool":"echo"}),
            &settings,
        );
        assert_eq!(
            denied["structuredContent"]["error"]["code"],
            "TOOL_NOT_ALLOWED"
        );
        assert_eq!(opened.load(Ordering::SeqCst), 0);

        // Actions 没有 grant，也不能因此继承服务权限。
        let actions = AuthContext::actions(
            "actions",
            "project",
            gld_policy::ActionsSubject::ApiKey,
            true,
        )
        .unwrap();
        assert!(actions.grant().is_none());
        assert!(!tool_names(&hub, &actions)
            .iter()
            .any(|name| machine_mcp::is_tool(name)));
        let denied = rpc(
            &hub,
            &actions,
            "tools/call",
            json!({"name":machine_mcp::relay::LIST,"arguments":{}}),
        );
        assert_eq!(denied["error"]["data"]["reason"], "unknown_tool");
        assert_eq!(opened.load(Ordering::SeqCst), 0);
    }
}

// ---- grant：一把凭据只开几个项目（RFC-0007） ----

fn granted(subject: McpSubject, ids: &[&str], read_only: bool) -> AuthContext {
    let kind = if matches!(&subject, McpSubject::OAuth { .. }) {
        CredentialKind::OAuth
    } else {
        CredentialKind::Token
    };
    AuthContext::verified_mcp(
        HUB_SCOPE,
        Grant {
            id: format!("g-{}", ids.join("-")),
            name: "alice".into(),
            scope: ProjectScope::Selected(ids.iter().map(|id| id.to_string()).collect()),
            permissions: GrantPermissions {
                write: !read_only,
                ..Default::default()
            },
            status: GrantStatus::Active,
        },
        kind,
        subject,
    )
    .unwrap()
}

fn bearer_grant(id: &str, ids: &[&str]) -> AuthContext {
    AuthContext::verified_mcp(
        HUB_SCOPE,
        Grant {
            id: id.into(),
            name: id.into(),
            scope: if ids.is_empty() {
                ProjectScope::AllProjects
            } else {
                ProjectScope::Selected(ids.iter().map(|id| id.to_string()).collect())
            },
            permissions: GrantPermissions {
                write: true,
                ..Default::default()
            },
            status: GrantStatus::Active,
        },
        CredentialKind::Token,
        McpSubject::Token,
    )
    .unwrap()
}

fn rpc(hub: &Hub, auth: &AuthContext, method: &str, params: Value) -> Value {
    hub.handle_request(
        auth,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }),
    )
    .0
}

fn tool_names(hub: &Hub, auth: &AuthContext) -> Vec<String> {
    rpc(hub, auth, "tools/list", json!({}))["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .map(|tool| tool["name"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// 范围外的项目当成不存在：不列、说明里没有、按名字或 id 调报的和不存在的一样，
/// 候选里也没有它；AllProjects 明确授权的客户端看到全部。
#[test]
fn a_grant_sees_only_its_workspaces() {
    let fixture = fixture();
    let alice = granted(
        McpSubject::OAuth {
            client_id: "dcr-a".into(),
        },
        &[&fixture.api.id],
        false,
    );

    let listed = call_as(&fixture.hub, &alice, LIST_WORKSPACES, json!({}));
    assert_eq!(listed["count"], 1, "{listed}");
    assert!(!listed.to_string().contains("\"web\""), "{listed}");

    for selector in [fixture.web.id.as_str(), "web"] {
        let refused = call_as(
            &fixture.hub,
            &alice,
            "read_file",
            json!({ "workspace": selector, "path": "only-web.txt" }),
        );
        assert_eq!(
            refused["error"]["code"], "WORKSPACE_NOT_IN_HUB",
            "{refused}"
        );
        assert_eq!(
            refused["error"]["details"]["available"],
            json!([{ "id": fixture.api.id, "name": "api" }]),
            "候选里漏出了范围外的项目：{refused}"
        );
        assert!(!refused.to_string().contains("web page"), "{refused}");
    }
    let missing = call_as(&fixture.hub, &alice, "list_dir", json!({ "path": "." }));
    assert_eq!(missing["error"]["code"], "WORKSPACE_REQUIRED");
    assert!(!missing.to_string().contains(&fixture.web.id), "{missing}");

    let read = call_as(
        &fixture.hub,
        &alice,
        "read_file",
        json!({ "workspace": "api", "path": "only-api.txt" }),
    );
    assert_eq!(read["ok"], true, "{read}");

    let instructions = rpc(&fixture.hub, &alice, "initialize", json!({}))["result"]["instructions"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(instructions.contains("api"), "{instructions}");
    assert!(!instructions.contains(&fixture.web.id), "{instructions}");

    let owner = call(&fixture.hub, LIST_WORKSPACES, json!({}));
    assert_eq!(owner["count"], 2, "服务凭据还是全部：{owner}");
}

/// 只读 grant：工具表里没有写和执行的，硬发也是 Unknown tool；读照常。
#[test]
fn a_read_only_grant_can_read_but_not_write_or_run() {
    let fixture = fixture();
    let viewer = granted(McpSubject::Token, &[&fixture.api.id], true);
    let names = tool_names(&fixture.hub, &viewer);
    for writer in ["exec_command", "apply_patch", "write_stdin", "kill_session"] {
        assert!(
            !names.iter().any(|name| name == writer),
            "{writer} 还在：{names:?}"
        );
    }
    assert!(names.iter().any(|name| name == "read_file"), "{names:?}");
    assert!(
        tool_names(&fixture.hub, &caller())
            .iter()
            .any(|name| name == "exec_command"),
        "服务凭据的工具表不受影响"
    );

    for (tool, args) in [
        ("exec_command", json!({ "workspace": "api", "cmd": "pwd" })),
        (
            "apply_patch",
            json!({ "workspace": "api", "patch": "*** Begin Patch\n*** Add File: x.txt\n+x\n*** End Patch" }),
        ),
    ] {
        let refused = rpc(
            &fixture.hub,
            &viewer,
            "tools/call",
            json!({ "name": tool, "arguments": args }),
        );
        assert_eq!(
            refused["error"]["data"]["reason"], "unknown_tool",
            "{refused}"
        );
    }
    assert!(!fixture.api.path.is_empty());
    assert!(
        !std::path::Path::new(&fixture.api.path)
            .join("x.txt")
            .exists(),
        "只读 grant 写进了文件"
    );

    let read = call_as(
        &fixture.hub,
        &viewer,
        "read_file",
        json!({ "workspace": "api", "path": "only-api.txt" }),
    );
    assert_eq!(read["ok"], true, "{read}");
    let context = call_as(
        &fixture.hub,
        &viewer,
        WORKSPACE_CONTEXT,
        json!({ "workspace": "api" }),
    );
    assert!(
        !context["tools"].to_string().contains("exec_command"),
        "workspace_context 报了调不了的工具：{context}"
    );
}

/// 未授予 machine_mcp 服务能力的 grant 不列中继工具，硬发也不会启动 server。
#[cfg(feature = "machine-mcp")]
#[test]
fn a_grant_gets_no_machine_mcp_relay() {
    let (hub, opened, _dir) = relay_hub(&["context7"], "compact");
    let alice = bearer_grant("g1", &[]);
    let names = tool_names(&hub, &alice);
    assert!(
        !names.iter().any(|name| name == "call_mcp_tool"),
        "{names:?}"
    );
    let refused = rpc(
        &hub,
        &alice,
        "tools/call",
        json!({ "name": "call_mcp_tool", "arguments": { "server": "context7", "tool": "echo" } }),
    );
    assert_eq!(
        refused["error"]["data"]["reason"], "unknown_tool",
        "{refused}"
    );
    assert_eq!(opened.load(Ordering::SeqCst), 0);
    let instructions =
        rpc(&hub, &alice, "initialize", json!({}))["result"]["instructions"].to_string();
    assert!(!instructions.contains("call_mcp_tool"), "{instructions}");
    assert!(
        named(&listed(&hub), "call_mcp_tool").is_some(),
        "服务凭据照旧有"
    );
}

/// 按 grant 过滤成员之后不能拿过滤后的名单去判"谁离开了"：那会把范围外成员当成
/// 移走了、停掉服务凭据在它上面起的命令。
#[test]
fn a_grant_call_does_not_stop_commands_in_other_workspaces() {
    let fixture = fixture();
    let started = call(
        &fixture.hub,
        "exec_command",
        json!({
            "workspace": "web",
            "cmd": "python3 -c \"import time; time.sleep(5)\"",
            "yield_time_ms": 0,
            "timeout_ms": 10_000
        }),
    );
    assert_eq!(started["ok"], true, "{started}");
    let session_id = started["session_id"].as_str().expect("session").to_string();
    let output_ref = started["output_refs"]["stdout"]
        .as_str()
        .expect("ref")
        .to_string();

    let alice = bearer_grant("g1", &[&fixture.api.id]);
    call_as(&fixture.hub, &alice, LIST_WORKSPACES, json!({}));
    call_as(
        &fixture.hub,
        &alice,
        "read_file",
        json!({ "workspace": "api", "path": "only-api.txt" }),
    );

    let still = call(
        &fixture.hub,
        "read_output",
        json!({ "workspace": "web", "output_ref": output_ref }),
    );
    assert_eq!(still["ok"], true, "{still}");
    assert_ne!(still["status"], "killed", "{still}");
    call(
        &fixture.hub,
        "kill_session",
        json!({ "workspace": "web", "session_id": session_id }),
    );
}

/// 两把 grant 都开了 api、都是 bearer：它们是两个主体，命令会话互相看不见。
#[test]
fn two_grants_on_one_workspace_do_not_share_command_sessions() {
    let fixture = fixture();
    let (alpha, beta) = (
        bearer_grant("g-alpha", &[&fixture.api.id]),
        bearer_grant("g-beta", &[&fixture.api.id]),
    );
    let started = call_as(
        &fixture.hub,
        &alpha,
        "exec_command",
        json!({
            "workspace": "api",
            "cmd": "python3 -c \"import time; time.sleep(5)\"",
            "yield_time_ms": 0,
            "timeout_ms": 10_000
        }),
    );
    let session_id = started["session_id"].as_str().expect("session").to_string();
    let output_ref = started["output_refs"]["stdout"]
        .as_str()
        .expect("ref")
        .to_string();
    let stolen = call_as(
        &fixture.hub,
        &beta,
        "read_output",
        json!({ "workspace": "api", "output_ref": output_ref }),
    );
    assert_eq!(stolen["error"]["code"], "SESSION_NOT_FOUND", "{stolen}");
    let owner = call(
        &fixture.hub,
        "read_output",
        json!({ "workspace": "api", "output_ref": output_ref }),
    );
    assert_eq!(
        owner["error"]["code"], "SESSION_NOT_FOUND",
        "服务凭据也不是同一个主体：{owner}"
    );
    call_as(
        &fixture.hub,
        &alpha,
        "kill_session",
        json!({ "workspace": "api", "session_id": session_id }),
    );
}

#[cfg(feature = "ccnm-bridge")]
#[test]
fn selected_and_all_grants_get_the_same_scoped_ccnm_writer() {
    let fixture = coding_fixture(RemoteSpy::new());
    let selected = bearer_grant("selected", &[&fixture.remote.id]);
    let all = bearer_grant("all", &[]);
    for holder in [&selected, &all] {
        assert!(tool_names(&fixture.hub, holder)
            .iter()
            .any(|name| name == remote_tools::CODING_BEGIN));
        let call = |name, args| call_as(&fixture.hub, holder, name, args);
        let opened = call(remote_tools::CODING_BEGIN, json!({"workspace":"prod"}));
        let handle = opened["coding_handle"].as_str().expect("有效写句柄");
        let closed = call(
            remote_tools::CODING_END,
            json!({"workspace":"prod","coding_handle": handle}),
        );
        assert_eq!(closed["closed"], true);
    }
    assert_eq!(fixture.spy.opens(), 2);
}

/// 项目关闭 confine-reads 时拒绝 MCP grant，本机操作员仍可使用。
#[test]
fn a_grant_cannot_use_a_workspace_that_reads_outside_itself() {
    let fixture = fixture();
    update_fixed(&fixture.hub, |profiles, _| {
        for profile in profiles.iter_mut().filter(|profile| profile.name == "api") {
            profile.runtime.confine_reads = false;
        }
    });
    let alice = granted(McpSubject::Token, &[&fixture.api.id], true);
    let refused = call_as(
        &fixture.hub,
        &alice,
        "read_file",
        json!({ "workspace": "api", "path": "only-api.txt" }),
    );
    assert_eq!(
        refused["error"]["code"], "GRANT_NEEDS_CONFINED_READS",
        "{refused}"
    );
    let owner = operator_call(
        &fixture.hub,
        "read_file",
        json!({ "workspace": "api", "path": "only-api.txt" }),
    );
    assert_eq!(owner["ok"], true, "{owner}");
}

/// 只读 grant 调 server_info，报的工具里不能有它调不了的（模型会照着去试）。
#[test]
fn server_info_reports_only_what_a_read_only_grant_can_call() {
    let fixture = fixture();
    let viewer = granted(McpSubject::Token, &[&fixture.api.id], true);
    let info = call_as(
        &fixture.hub,
        &viewer,
        "server_info",
        json!({ "workspace": "api" }),
    );
    let tools = info["tools"].as_array().unwrap_or_else(|| panic!("{info}"));
    assert!(!tools.iter().any(|name| name == "exec_command"), "{info}");
    assert_eq!(info["tool_count"], json!(tools.len()));
    let owner = call(&fixture.hub, "server_info", json!({ "workspace": "api" }));
    assert!(
        owner["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|name| name == "exec_command"),
        "{owner}"
    );
}

#[test]
fn list_workspaces_marks_local_workspaces_whose_directory_is_missing() {
    let fixture = fixture();
    std::fs::remove_dir_all(&fixture.web.path).expect("remove web dir");
    let listed = call(&fixture.hub, LIST_WORKSPACES, json!({}));
    let workspaces = listed["workspaces"].as_array().expect("workspaces");
    let api = workspaces
        .iter()
        .find(|item| item["name"] == "api")
        .expect("api");
    let web = workspaces
        .iter()
        .find(|item| item["name"] == "web")
        .expect("web");
    assert!(
        api.get("available").is_none(),
        "正常目录不额外报 available：{api}"
    );
    assert_eq!(
        web["available"],
        json!(false),
        "缺失目录应标记 available=false：{web}"
    );
}

#[cfg(feature = "ccnm-bridge")]
#[test]
fn remote_instructions_and_usage_appear_only_when_remote_member_is_visible() {
    let only_local = fixture();
    let (local_init, _) = only_local.hub.handle_request(
        &caller(),
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize" }),
    );
    let local_instructions = local_init["result"]["instructions"]
        .as_str()
        .expect("local instructions");
    assert!(
        !local_instructions.contains("kind=remote") && !local_instructions.contains("ccnm"),
        "无远端成员时不应注入 ccnm 双轨说明：{local_instructions}"
    );
    let local_listed = call(&only_local.hub, LIST_WORKSPACES, json!({}));
    let local_usage = local_listed["usage"].as_str().expect("local usage");
    assert!(
        !local_usage.contains("kind=remote") && !local_usage.contains("remote_*"),
        "无远端成员时 list_workspaces usage 不应提及 remote_*：{local_usage}"
    );

    let with_remote = remote_fixture(RemoteSpy::new());
    let (remote_init, _) = with_remote.hub.handle_request(
        &caller(),
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize" }),
    );
    let remote_instructions = remote_init["result"]["instructions"]
        .as_str()
        .expect("remote instructions");
    assert!(
        remote_instructions.contains("kind=remote") && remote_instructions.contains("remote_*"),
        "存在可见远端成员时应保留 kind=remote 路由说明：{remote_instructions}"
    );
    let remote_listed = call(&with_remote.hub, LIST_WORKSPACES, json!({}));
    let remote_usage = remote_listed["usage"].as_str().expect("remote usage");
    assert!(
        remote_usage.contains("kind=remote") && remote_usage.contains("remote_*"),
        "存在可见远端成员时 list_workspaces usage 应说明 remote_*：{remote_usage}"
    );
}
