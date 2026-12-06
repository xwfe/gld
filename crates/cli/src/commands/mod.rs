//! 子命令实现。每个文件对应 `cli.rs` 里的一组命令，只做三件事：
//! 组装 `Request`、调用后端、渲染结果。

mod actions;
mod agent;
mod computer;
mod daemon;
mod desktop;
mod doctor;
mod frp;
mod gateway;
mod grant;
mod hub;
mod inspect;
mod join;
mod logs;
mod mcp;
mod node;
mod planning;
mod prune;
mod secret;
mod service;
mod settings;
mod share;
mod tool;
mod tunnel;
mod update;
mod upgrade;
mod workspace;

use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::CommandFactory;
use gld_core::app::WorkspaceTarget;

use crate::backend::Backend;
use crate::cli::{Cli, Command};
use crate::error::CliResult;
use crate::output::Output;

/// 一次命令执行共享的上下文。
pub struct Ctx {
    pub backend: Backend,
    pub out: Output,
    pub target: WorkspaceTarget,
    /// 用户是否显式写了 `-w`（决定 `ls` / `logs` / `secret` 看服务还是某个项目）。
    pub explicit_workspace: bool,
}

pub async fn run(cli: Cli) -> CliResult {
    let out = Output::new(cli.global.json, cli.global.no_color);

    // 守护进程命令不经过 Backend：它们要在守护进程不响应 / 版本不一致时也能工作。
    if let Command::Daemon(command) = &cli.command {
        return daemon::run(command, out).await;
    }
    if let Command::Completions { shell } = &cli.command {
        clap_complete::generate(*shell, &mut Cli::command(), "gld", &mut std::io::stdout());
        return Ok(());
    }
    // 换二进制不能经过 Backend：装完后当前进程已是被替换的旧 inode，后面的步骤必须用新二进制子进程。
    if let Command::Update(args) = &cli.command {
        return update::run(args, out).await;
    }
    // 诊断新版执行器不应要求先升级正在跑的旧服务，也不读取该服务的配置或凭据。
    if let Command::Computer(command) = &cli.command {
        return computer::run(command, out).await;
    }
    // 节点只出站，不连接/自动拉起本机守护进程；登记凭据仍走 Backend 单写入口。
    if let Command::Node(crate::cli::NodeCmd::Run { config, service }) = &cli.command {
        let config = find_node_config(config.as_deref())?;
        return node::run_config(&config, *service).await;
    }
    if let Command::Node(crate::cli::NodeCmd::Doctor { config }) = &cli.command {
        let config = find_node_config(config.as_deref())?;
        let diagnosis = gld_core::nodes::doctor::diagnose(&config).await;
        return doctor::report(out, &diagnosis);
    }
    if let Command::Node(crate::cli::NodeCmd::Autostart(command)) = &cli.command {
        return node::autostart(command, out);
    }
    if let Command::Node(crate::cli::NodeCmd::Shares {
        config,
        workspaces,
        writable_workspaces,
        runnable_workspaces,
    }) = &cli.command
    {
        return node::shares(
            &find_node_config(config.as_deref())?,
            workspaces,
            writable_workspaces,
            runnable_workspaces,
            out,
        );
    }
    if let Command::Join(args) = &cli.command {
        return join::run(args, out).await;
    }
    if let Command::Leave(args) = &cli.command {
        return join::leave(args, out);
    }

    let backend = Backend::connect(
        !cli.global.no_autostart,
        cli.global.timeout.map(Duration::from_secs),
        out,
    )
    .await?;
    let target = WorkspaceTarget::new(cli.global.workspace.clone(), std::env::current_dir().ok());
    let mut ctx = Ctx {
        backend,
        out,
        explicit_workspace: cli.global.workspace.is_some(),
        target,
    };

    let result = match cli.command {
        Command::Daemon(_)
        | Command::Completions { .. }
        | Command::Computer(_)
        | Command::Join(_)
        | Command::Leave(_)
        | Command::Update(_) => {
            unreachable!("handled above")
        }
        Command::Start(args) => service::start(&mut ctx, args).await,
        Command::Stop(args) => service::stop(&mut ctx, args).await,
        Command::Restart(args) => service::restart(&mut ctx, args).await,
        Command::Status => service::status(&mut ctx).await,
        Command::List(args) => service::list(&mut ctx, args).await,
        Command::Add(args) => workspace::add(&mut ctx, args).await,
        Command::Remove(args) => workspace::remove(&mut ctx, args).await,
        Command::Prune(args) => prune::run(&mut ctx, args).await,
        Command::Set(args) => workspace::set(&mut ctx, args).await,
        Command::Fields { all } => workspace::fields(&ctx, all),
        Command::Share(args) => share::run(&mut ctx, args).await,
        Command::Upgrade(args) => upgrade::run(&mut ctx, args).await,
        Command::Remote(command) => hub::remote(&mut ctx, command).await,
        Command::Node(command) => node::run(&mut ctx, command).await,
        Command::Grant(command) => grant::run(&mut ctx, command).await,
        Command::Agent(command) => agent::run(&mut ctx, command).await,
        Command::Mcp(command) => mcp::run(&mut ctx, command).await,
        Command::Logs(args) => logs::logs(&mut ctx, args).await,
        Command::Health(args) => inspect::health(&mut ctx, args).await,
        Command::Doctor { probe, desktop } => doctor::run(&mut ctx, probe, desktop).await,
        Command::Desktop(command) => desktop::run(&mut ctx, command).await,
        Command::Tool(command) => tool::run(&mut ctx, command).await,
        Command::Secret(command) => secret::run(&mut ctx, command).await,
        Command::Frp(command) => frp::run(&mut ctx, command).await,
        Command::Settings(command) => settings::run(&mut ctx, command).await,
        Command::Planning(command) => planning::run(&mut ctx, command).await,
        Command::History => inspect::history(&mut ctx).await,
        Command::Usage => inspect::usage(&mut ctx).await,
        Command::Context(args) => inspect::context(&mut ctx, args).await,
        Command::Workspace(command) => workspace::run(&mut ctx, command).await,
        Command::Hub(command) => hub::run(&mut ctx, command).await,
        Command::Tunnel(command) => tunnel::run(&mut ctx, command).await,
        Command::Gateway(command) => gateway::run(&mut ctx, command).await,
    };
    let stopped = ctx.backend.finish().await;
    if stopped > 0 {
        ctx.out.note(format!(
            "没有守护进程，命令是在这个命令行进程里跑的：它要退出了，停掉了还在跑的 {stopped} 条命令。停之前的输出和结局（interrupted）留在运行记录里，下一条命令用 read_output 读得到，但命令本身不会再跑。要让命令在后台接着跑，先 gld daemon start。"
        ));
    }
    result
}

/// 用户给的路径 → 绝对路径。符号链接不在这里解析，那是 core 的事。
///
/// **所有要发给守护进程的路径都得先过这里。** 守护进程的工作目录是数据目录
/// （`~/.config/gld`），相对路径原样发过去它就按那儿解析：`gld start ../ccnm`
/// 在守护进程眼里是 `~/.config/ccnm`——那个目录碰巧存在的话（很多工具都在
/// `~/.config` 下放配置），gld 会一声不吭地把它登记成工作区，用户看到的现象是
/// "同一条命令跑两次，冒出两个工作区"，而第二个指向一个完全不相干的目录。
fn find_node_config(explicit: Option<&Path>) -> CliResult<PathBuf> {
    gld_core::nodes::local_config::find(explicit).map_err(crate::error::CliError::new)
}

pub fn absolutize(path: &Path) -> CliResult<PathBuf> {
    if path.is_absolute() {
        return Ok(path.to_path_buf());
    }
    Ok(std::env::current_dir()?.join(path))
}

/// 逗号分隔列表 → Vec，去空白与空项。
pub fn split_list(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(str::to_owned)
        .collect()
}
