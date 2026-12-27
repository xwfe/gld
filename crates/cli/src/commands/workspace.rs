//! 项目的增删改：`gld add` / `gld rm` / `gld set` / `gld fields`，以及旧的 `gld ws …`。
//!
//! 看（`gld ls`）在 [`super::service`]：项目表和服务的连接信息是同一屏。

use std::io::{BufRead, IsTerminal, Write};

use gld_core::app::{
    allows_screen_capture, workspace_field_catalog, HubMemberDto, HubMembershipChange,
    HubStatusDto, WorkspaceTarget, WorkspaceUpdate,
};
use gld_core::runtime::ServiceKind;
use gld_core::workspace::WorkspaceProfile;
use gld_daemon::Request;

use super::{service, Ctx};
use crate::cli::{AddArgs, ListArgs, RemoveArgs, SetArgs, WorkspaceCmd};
use crate::error::{CliError, CliResult};

/// 旧的 `gld ws …`：照新语义走（`ws add` 也会加入服务）。
pub async fn run(ctx: &mut Ctx, command: WorkspaceCmd) -> CliResult {
    match command {
        WorkspaceCmd::Add {
            path,
            name,
            mcp_port: _,
            actions_port,
        } => {
            add(
                ctx,
                AddArgs {
                    paths: vec![path],
                    name,
                },
            )
            .await?;
            if let Some(port) = actions_port {
                let target = ctx.target.clone();
                set_fields(ctx, target, vec![("actions.port".into(), port.to_string())]).await?;
            }
            Ok(())
        }
        WorkspaceCmd::List => service::list(ctx, ListArgs::default()).await,
        WorkspaceCmd::Show => {
            let profile = service::resolve_current(ctx).await?;
            service::show_project(ctx, WorkspaceTarget::selector(profile.id), false).await
        }
        WorkspaceCmd::Remove { yes } => {
            remove(
                ctx,
                RemoveArgs {
                    projects: Vec::new(),
                    all: false,
                    yes,
                },
            )
            .await
        }
        WorkspaceCmd::Set { assignments } => set(ctx, SetArgs { args: assignments }).await,
        WorkspaceCmd::Fields { all } => fields(ctx, all),
        WorkspaceCmd::Use => {
            let profile: WorkspaceProfile = ctx
                .backend
                .call_typed(Request::UseWorkspace {
                    target: ctx.target.clone(),
                })
                .await?;
            if !ctx.out.json_or(&profile) {
                ctx.out.line(format!(
                    "已记住最近使用的项目：{}（{}）",
                    profile.name,
                    gld_core::short_id(&profile.id)
                ));
            }
            Ok(())
        }
    }
}

/// `gld add`：登记即加入服务。已经登记过的，确认它在服务里。
pub async fn add(ctx: &mut Ctx, args: AddArgs) -> CliResult {
    let (paths, name, understood) = name_given_positionally(args.paths, args.name);
    if let Some(understood) = understood {
        ctx.out.note(understood);
    }
    let paths = if paths.is_empty() {
        vec![std::path::PathBuf::from(".")]
    } else {
        paths
    };
    if name.is_some() && paths.len() > 1 {
        return Err(CliError::new(
            "--name 只能配一个目录：一次给了好几个的话，名字该给谁说不清。",
        ));
    }
    // 先把目录都核一遍再登记：以前是一个个登记，第二个不存在时第一个已经加进去了，留下加了一半。
    let mut absolutes = Vec::new();
    for path in &paths {
        let absolute = super::absolutize(path)?;
        if !absolute.is_dir() {
            let hint = if is_bare_word(path) {
                format!("。要给项目起名字：gld add <目录> --name {}", path.display())
            } else {
                String::new()
            };
            return Err(CliError::new(format!(
                "目录不存在或不是目录：{}，一个都没加{hint}",
                absolute.display()
            )));
        }
        absolutes.push(absolute);
    }
    let mut added = Vec::new();
    for absolute in absolutes {
        let ensured = service::register(ctx, absolute, name.clone()).await?;
        let profile = ensured.profile;
        // 已经登记过、但不在服务里（RFC-0004 之前的老数据）：补加进去。
        let change: HubMembershipChange = ctx
            .backend
            .call_typed(Request::HubAddMembers {
                targets: vec![WorkspaceTarget::selector(profile.id.clone())],
            })
            .await?;
        if !ctx.out.json {
            if !change.changed.is_empty() {
                ctx.out
                    .line(format!("「{}」以前登记过，现在加进服务了。", profile.name));
            } else if !ensured.created {
                // 刚登记的 register 已经说过"已加入"，这里只管本来就在的。
                ctx.out.line(format!(
                    "「{}」本来就在（{}）。",
                    profile.name,
                    service::plain_path(&profile.path)
                ));
            }
        }
        added.push(profile);
    }
    if ctx.out.json_or(&added) {
        return Ok(());
    }
    let status: HubStatusDto = ctx.backend.call_typed(Request::HubStatus).await?;
    if status.state == "running" {
        // 项目表是服务每次请求现读的。不说清楚的话，用户会顺手 gld restart 一遍，
        // 白白掉一次客户端连接。
        ctx.out
            .line(ctx.out.dim("服务正在运行，下一次调用就生效，不用重启。"));
    } else {
        ctx.out.note("服务没在跑：gld start");
    }
    Ok(())
}

/// 不带路径分隔符、也不是 `.` / `..` 的一个词：看着像名字，不像路径。
fn is_bare_word(path: &std::path::Path) -> bool {
    let text = path.to_string_lossy();
    !text.is_empty() && text != "." && text != ".." && !text.contains(['/', '\\'])
}

/// `gld add devdocs ~/xdw/devdocs`：名字写在目录前面（或后面）。`gld remote add <名字>` 就是名字在前，照着敲很自然，
/// 以前会把名字也当目录、按当前目录去找，报"目录不存在"（2026-10-23 用户撞到）。
///
/// 只认没有歧义的那种：没给 `--name`、正好两个参数、一个是当前目录下不存在的单个词、另一个是存在的目录。
/// 别的情况照旧都当目录，不猜。
fn name_given_positionally(
    paths: Vec<std::path::PathBuf>,
    name: Option<String>,
) -> (Vec<std::path::PathBuf>, Option<String>, Option<String>) {
    let looks_like_name = |path: &std::path::PathBuf| is_bare_word(path) && !path.exists();
    if name.is_none() && paths.len() == 2 {
        for (word, dir) in [(0, 1), (1, 0)] {
            if looks_like_name(&paths[word]) && paths[dir].is_dir() {
                let name = paths[word].to_string_lossy().into_owned();
                let understood = format!("「{name}」不是目录，当成项目名称（同 --name {name}）。");
                return (vec![paths[dir].clone()], Some(name), Some(understood));
            }
        }
    }
    (paths, name, None)
}

/// `gld rm`：从服务里拿掉，并删掉它在 gld 这边的配置和记账。项目文件不动。
///
/// 删掉的是"gld 这边关于这个项目的一切"：配置、它自己的密钥、历史与 Planning 的
/// 记账。服务的凭据不受影响。默认要确认一次，`-y` 是给脚本用的。
pub async fn remove(ctx: &mut Ctx, args: RemoveArgs) -> CliResult {
    let remotes: Vec<HubMemberDto> = remote_members(ctx).await?;
    let mut locals: Vec<WorkspaceProfile> = Vec::new();
    let mut remote_victims: Vec<HubMemberDto> = Vec::new();
    if args.all {
        locals = ctx.backend.call_typed(Request::ListWorkspaces).await?;
    } else if args.projects.is_empty() {
        locals.push(service::resolve_current(ctx).await?);
    } else {
        if ctx.explicit_workspace {
            return Err(CliError::new(format!(
                "同时给了 {} 和 -w {}，不知道该听哪个。去掉其中一个。",
                args.projects.join(" "),
                ctx.target.selector.clone().unwrap_or_default()
            )));
        }
        for selector in &args.projects {
            // 远端项目按名字或 id 认：它们没有本机路径，也不在工作区表里。
            if let Some(remote) = remotes
                .iter()
                .find(|remote| remote.id == *selector || remote.name.eq_ignore_ascii_case(selector))
            {
                remote_victims.push(remote.clone());
                continue;
            }
            // 带上当前目录：selector 可以是相对路径（`gld rm ../ccnm`），
            // 而守护进程的工作目录是数据目录，它自己解析会指到别处。
            let profile: WorkspaceProfile = ctx
                .backend
                .call_typed(Request::ResolveWorkspace {
                    target: WorkspaceTarget::new(Some(selector.clone()), ctx.target.cwd.clone()),
                })
                .await?;
            locals.push(profile);
        }
    }

    if locals.is_empty() && remote_victims.is_empty() {
        if !ctx.out.json_or(&Vec::<WorkspaceProfile>::new()) {
            ctx.out.line("没有项目可删。");
        }
        return Ok(());
    }

    if !args.yes {
        // 一次列清楚要删谁：--all 的时候尤其重要，名字看着眼熟不代表就是它。
        ctx.out.line(format!(
            "将删除 {} 个项目（它们经服务起的命令会先停掉，项目文件不动）：",
            locals.len() + remote_victims.len()
        ));
        for profile in &locals {
            ctx.out.line(format!(
                "  {}  {}",
                profile.name,
                service::plain_path(&profile.path)
            ));
        }
        for remote in &remote_victims {
            ctx.out.line(format!(
                "  {}  远端 {}",
                remote.name,
                service::remote_location(&remote.node, &remote.workspace)
            ));
        }
        if !confirm("确认删除？项目在 gld 这边的配置和记账会被删掉，且无法恢复。")?
        {
            ctx.out.line("已取消。");
            return Ok(());
        }
    }

    let mut removed = Vec::new();
    for profile in locals {
        let gone: WorkspaceProfile = ctx
            .backend
            .call_typed(Request::DeleteWorkspace {
                target: WorkspaceTarget::selector(profile.id.clone()),
            })
            .await?;
        if !ctx.out.json {
            ctx.out.line(format!("已删除项目「{}」。", gone.name));
        }
        removed.push(serde_json::json!({ "id": gone.id, "name": gone.name, "kind": "local" }));
    }
    for remote in remote_victims {
        let _: HubMembershipChange = ctx
            .backend
            .call_typed(Request::HubRemoveRemote {
                selector: remote.id.clone(),
            })
            .await?;
        if !ctx.out.json {
            ctx.out.line(format!("已删除远端项目「{}」。", remote.name));
        }
        removed.push(serde_json::json!({ "id": remote.id, "name": remote.name, "kind": "remote" }));
    }
    ctx.out.json_or(&removed);
    Ok(())
}

async fn remote_members(ctx: &mut Ctx) -> CliResult<Vec<HubMemberDto>> {
    let status: HubStatusDto = ctx.backend.call_typed(Request::HubStatus).await?;
    Ok(status
        .members
        .into_iter()
        .filter(|member| member.kind == "remote")
        .collect())
}

/// `gld set [项目] key=value…`：第一个不带 `=` 的是项目。
pub async fn set(ctx: &mut Ctx, args: SetArgs) -> CliResult {
    let mut words = args.args.into_iter().peekable();
    let target = match words.peek() {
        Some(first) if !first.contains('=') => {
            let selector = words.next().unwrap_or_default();
            if ctx.explicit_workspace {
                return Err(CliError::new(format!(
                    "同时给了 {selector} 和 -w {}，不知道该听哪个。去掉其中一个。",
                    ctx.target.selector.clone().unwrap_or_default()
                )));
            }
            WorkspaceTarget::new(Some(selector), ctx.target.cwd.clone())
        }
        _ => ctx.target.clone(),
    };
    let mut pairs = Vec::new();
    for item in words {
        let Some((key, value)) = item.split_once('=') else {
            return Err(CliError::new(format!(
                "格式应为 KEY=VALUE，收到「{item}」。项目只能写在最前面；`gld fields` 查看字段。"
            )));
        };
        pairs.push((key.trim().to_string(), value.to_string()));
    }
    if pairs.is_empty() {
        return Err(CliError::new(
            "没说要改什么。写法：gld set <项目> tool-profile=read-only（字段见 gld fields）",
        ));
    }
    let allows_capture = pairs.iter().any(|(key, value)| {
        !key.trim().ends_with('-')
            && risk_key(key) == "allowed-commands"
            && allows_screen_capture(value)
    });
    set_fields(ctx, target, pairs).await?;
    if allows_capture && cfg!(target_os = "macos") {
        ctx.out.note(
            "截屏还要系统录屏授权。趁你在电脑前跑：gld desktop authorize，不然 AI 用的时候会卡住。",
        );
    }
    Ok(())
}

async fn set_fields(
    ctx: &mut Ctx,
    target: WorkspaceTarget,
    pairs: Vec<(String, String)>,
) -> CliResult {
    // 这次改到的字段名（去掉 `mcp.` 前缀，大小写和 `_`/`-` 规整），发请求前取：pairs 要交出去。
    let keys: Vec<String> = pairs.iter().map(|(key, _)| risk_key(key)).collect();
    let update: WorkspaceUpdate = ctx
        .backend
        .call_typed(Request::SetWorkspaceFields {
            target,
            assignments: pairs,
        })
        .await?;
    if ctx.out.json_or(&update) {
        return Ok(());
    }
    ctx.out
        .line(format!("已更新项目「{}」。", update.profile.name));
    report_risks(ctx, &keys, &update);
    report_restarts(ctx, &update)
}

/// 风险提示认字段的规范写法：`gld set` 的字段名大小写不敏感、`_` 当 `-`，
/// `mcp.` 前缀可省略；提示只看存下来的值，写法不该决定说不说风险。
fn risk_key(raw: &str) -> String {
    let trimmed = raw.trim();
    let bare = trimmed
        .strip_suffix('+')
        .or_else(|| trimmed.strip_suffix('-'))
        .unwrap_or(trimmed);
    let key = bare.to_ascii_lowercase().replace('_', "-");
    key.strip_prefix("mcp.").unwrap_or(&key).to_string()
}

/// 提示里印的 `gld set` 回退命令要能直接粘进 shell：名字带空格这类就加引号。
fn set_command(name: &str, assignment: &str) -> String {
    let bare = !name.is_empty()
        && name.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(
                    byte,
                    b'_' | b'-' | b'.' | b'/' | b':' | b'@' | b'%' | b'+' | b','
                )
        });
    let selector = if bare {
        name.to_string()
    } else {
        format!("'{}'", name.replace('\'', "'\\''"))
    };
    format!("gld set {selector} {assignment}")
}

/// 一键放开的两个开关，打开的那一刻把风险说清楚、说怎么改回来（审查 §60）。只看存下来的值，
/// 写错被拒的不会走到这里。
fn report_risks(ctx: &Ctx, keys: &[String], update: &WorkspaceUpdate) {
    let name = &update.profile.name;
    let runtime = &update.profile.runtime;
    if keys.iter().any(|key| key == "command-policy") && runtime.command_policy == "all" {
        ctx.out.line(format!(
            "{} 这个项目现在允许 AI 跑任何命令：不看白名单，装依赖、rm -rf 这类也不再先问你。命令用你的账号跑，\
             能读写你账号碰得到的一切，不只是项目目录；网页、issue 里夹着的提示注入也能借 AI 让它跑。\
             接到公网（ChatGPT、DeepSeek 网页这些）的服务尤其要想清楚。\n  连着的 AI 每次进这个项目都会被告知这个设置，并被要求先跟你说一声。\
             \n  改回来：{}",
            ctx.out.yellow("⚠"),
            set_command(name, "command-policy=guarded")
        ));
    }
    if keys.iter().any(|key| key == "actions.command-policy")
        && update.profile.actions.command_policy == "all"
    {
        ctx.out.line(format!(
            "{} 这个项目的 GPT Actions 现在允许 AI 跑任何命令：不看白名单，装依赖、rm -rf 这类也不再先问你。命令用你的账号跑，\
             能读写你账号碰得到的一切，不只是项目目录。\n  改回来：{}",
            ctx.out.yellow("⚠"),
            set_command(name, "actions.command-policy=guarded")
        ));
    }
    // 委派的两个开关一起说：谁来放行（agent-delegation）、放行后 Agent 能做多少（agent-approval）。
    let delegation_changed = keys
        .iter()
        .any(|key| key == "agent-delegation" || key == "agent-approval");
    if delegation_changed && runtime.agent_delegation != "off" {
        // 劝"对外接触多的项目用 ask"只对 auto 说：已经是 ask 了还这么劝，读着像没改成功（2026-10-23 实测撞到）。
        let start = if runtime.agent_delegation == "auto" {
            "AI 现在可以直接起本机 Agent，不用你在本机放行（对外接触多的项目用 ask）"
        } else {
            "AI 起本机 Agent 前要你在本机 gld agent approve"
        };
        let power = if runtime.agent_approval == "self" {
            "Agent 用它自己的自动审批模式，自行判断哪些操作能做（codex、claude、qwen 有这一档，别的起不来）。\
             那是 Agent 自己的分类器，会看走眼，不是安全边界"
        } else {
            "Agent 一键批准所有操作，能动你账号能动的一切，不只是项目目录"
        };
        let risky = runtime.agent_delegation == "auto" || runtime.agent_approval == "all";
        let mark = if risky {
            ctx.out.yellow("⚠")
        } else {
            ctx.out.dim("·")
        };
        let mut tighten = Vec::new();
        if runtime.agent_delegation == "auto" {
            tighten.push(set_command(name, "agent-delegation=ask"));
        }
        if runtime.agent_approval == "all" {
            tighten.push(set_command(name, "agent-approval=self"));
        }
        let tighten = if tighten.is_empty() {
            String::new()
        } else {
            format!("\n  收紧：{}", tighten.join("；"))
        };
        ctx.out.line(format!("{mark} {start}；{power}。{tighten}"));
    }
}

/// 把"为了让新配置生效做了什么"讲清楚。
///
/// 服务每次调用都重新读项目配置，所以 MCP 那一半改完就生效，不用重启；只有项目
/// 自己的 GPT Actions 要重启——重启成功要确认已生效，失败最要紧（配置存下了，
/// 但它现在是停的）。
fn report_restarts(ctx: &Ctx, update: &WorkspaceUpdate) -> CliResult {
    if !update.restart_failures.is_empty() {
        for failure in &update.restart_failures {
            ctx.out.line(format!(
                "{} {} 重启失败：{}",
                ctx.out.red("✗"),
                service_label(failure.service),
                failure.error
            ));
        }
        return Err(CliError::new(
            "新配置已经保存，但服务没能用它起来——现在是停的。按上面的错误修好后 `gld restart -s actions`。",
        ));
    }
    if update.restarted.is_empty() {
        ctx.out.line(ctx.out.dim("下一次调用就生效，不用重启。"));
    } else {
        ctx.out.line(format!(
            "已重启 {}，新配置已生效。",
            update
                .restarted
                .iter()
                .map(|kind| service_label(*kind))
                .collect::<Vec<_>>()
                .join(" 和 ")
        ));
    }
    Ok(())
}

fn service_label(kind: ServiceKind) -> &'static str {
    match kind {
        ServiceKind::Mcp => "单项目 MCP",
        ServiceKind::Actions => "GPT Actions",
    }
}

/// `gld fields`：set 能改的项目字段。
pub fn fields(ctx: &Ctx, all: bool) -> CliResult {
    let catalog = workspace_field_catalog();
    // --json 永远给完整表：脚本要的是全集，不是给人看的精简版。
    if ctx.out.json_or(&catalog) {
        return Ok(());
    }
    let shown = catalog
        .iter()
        .filter(|f| all || !f.key.starts_with("actions."));
    let rows: Vec<Vec<String>> = shown
        .map(|f| {
            vec![
                // 省掉 mcp. 前缀显示，因为敲的时候也可以省。
                f.key.strip_prefix("mcp.").unwrap_or(f.key).to_string(),
                f.value.to_string(),
                f.description.to_string(),
            ]
        })
        .collect();
    ctx.out.table(&["字段", "取值", "说明"], &rows);
    ctx.out.line("");
    ctx.out
        .line("用法：gld set <项目> tool-profile=read-only allowed-commands=rg,gh");
    ctx.out.line(ctx.out.dim(
        "服务本身的端口、认证、公网入口不在这里：gld upgrade --port / --auth，gld share --tunnel",
    ));
    if !all {
        ctx.out.line(format!(
            "GPT Actions（自定义 GPT）那条线路另有 {} 个字段，写成 actions.<字段>：gld fields --all",
            gld_core::app::actions_field_suffixes().len()
        ));
    }
    Ok(())
}

pub(super) fn confirm(question: &str) -> CliResult<bool> {
    if !std::io::stdin().is_terminal() {
        return Err(CliError::new("非交互环境，请加 -y 确认。"));
    }
    print!("{question} [y/N] ");
    std::io::stdout().flush()?;
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer)?;
    Ok(matches!(
        answer.trim().to_ascii_lowercase().as_str(),
        "y" | "yes"
    ))
}
