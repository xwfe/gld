//! 守护进程主循环。
//!
//! 启动顺序（任一步失败都直接退出，错误打到 stderr，也就是 `daemon.log`）：
//!
//! 1. 拿 `daemon.lock` 排他锁（同一数据目录只允许一个实例）；
//! 2. 清掉上次残留的 socket 文件，绑定新的；
//! 3. 加载 [`App`]（读 `data/profiles.json`）；
//! 4. 起第一个执行代（工具在它里面跑，RFC-0008），写 `daemon.json`；
//! 5. 若设置了“启动时恢复”，把上次运行的 MCP / Actions 拉起来；
//! 6. 进入 accept 循环，每个连接一个任务；
//! 7. 收到 `shutdown` 请求或 SIGTERM / SIGINT 后：停掉所有服务、隧道、全局入口，
//!    删除 socket 与 `daemon.json`，释放锁，退出。

use std::sync::Arc;
use std::time::Duration;

use gld_core::app::App;
use gld_core::runtime::ListenerManager;
use gld_core::{AppError, AppResult};
use gld_host::listener_manager;
use tokio::io::BufReader;
use tokio::sync::watch;

use crate::dispatch::{dispatch_with_caller, CallerIdentity, DaemonContext};
use crate::ipc;
use crate::lifecycle::{acquire_instance_lock, now_unix, DaemonPaths, DaemonRecord};
use crate::logging;
use crate::protocol::{DaemonInfo, Request, Response, RpcError, PROTOCOL_VERSION};

/// 读取一条请求最多等这么久；本机连接正常情况下是毫秒级。
const REQUEST_READ_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone)]
pub struct ServerOptions {
    pub paths: DaemonPaths,
    /// 是否按设置里的“启动时恢复”清单拉起服务。
    pub restore_runtime_state: bool,
}

pub async fn run(options: ServerOptions) -> AppResult<()> {
    let paths = options.paths;
    let _lock = acquire_instance_lock(&paths)?;

    if ipc::is_listening(&paths.socket).await {
        return Err(AppError::Message(format!(
            "{} 已有守护进程在监听，本实例退出。",
            paths.socket.display()
        )));
    }
    ipc::cleanup(&paths.socket);

    let app = Arc::new(App::load()?);
    // 配置先就位再起执行代：它要读数据文件，第一次运行时文件是上面 App::load 建的。
    let router = start_generations(&paths)?;
    let listeners = Arc::new(listener_manager(app.clone(), Some(router.clone())));
    let listener = ipc::bind(&paths.socket).map_err(|error| {
        AppError::Message(format!("绑定 {} 失败：{error}", paths.socket.display()))
    })?;

    let started_at = now_unix();
    let record = DaemonRecord {
        pid: std::process::id(),
        version: gld_core::VERSION.to_string(),
        protocol: PROTOCOL_VERSION,
        started_at_unix: started_at,
        socket: paths.socket.clone(),
        log: paths.log.clone(),
        // 留下自己的可执行文件路径：以后要按 pid 停它、杀它之前，先对一次这个，
        // 免得 pid 被回收后动到别人头上（`lifecycle::record_owns_pid`）。
        exe: std::env::current_exe().ok(),
        generation_pids: router.generation_pids(),
    };
    record.write(&paths.record)?;
    logging::info(format!(
        "daemon v{} pid {} listening on {} (home {})",
        record.version,
        record.pid,
        paths.socket.display(),
        paths.home.display()
    ));

    gld_core::tunnel::ensure_frp_health_loop();

    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
    spawn_signal_handler(shutdown_tx.clone());

    let context = Arc::new(DaemonContext {
        router: router.clone(),
        info: {
            let app = app.clone();
            let listeners = listeners.clone();
            let paths = paths.clone();
            Box::new(move || DaemonInfo {
                pid: std::process::id(),
                version: gld_core::VERSION.to_string(),
                protocol: PROTOCOL_VERSION,
                started_at_unix: started_at,
                uptime_secs: now_unix().saturating_sub(started_at),
                data_home: paths.home.clone(),
                socket: paths.socket.clone(),
                log_file: paths.log.clone(),
                // 项目自己那些监听器（Actions，以及还没停的旧单项目 MCP）**加上**
                // 服务本身。不加后面那一项的话，服务跑得好好的时候
                // `gld daemon status` 也说"运行中的服务 0"——升级完想确认服务
                // 回来没有的人，第一眼看到的就是这个数。
                running_services: app
                    .running_services(&listeners)
                    .map(|s| s.len())
                    .unwrap_or(0)
                    + usize::from(gld_host::hub_runtime::started_hint()),
            })
        },
        request_shutdown: {
            let shutdown_tx = shutdown_tx.clone();
            Box::new(move || {
                let _ = shutdown_tx.send(true);
            })
        },
    });

    if options.restore_runtime_state {
        match app.restore_runtime_state(&listeners).await {
            Ok(restored) if restored.is_empty() => {}
            Ok(restored) => logging::info(format!(
                "restored {} service(s): {}",
                restored.len(),
                restored
                    .iter()
                    .map(|s| format!("{}:{}", s.kind, s.workspace_id))
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
            Err(error) => logging::warn(format!("restore runtime state failed: {error}")),
        }
    }

    loop {
        tokio::select! {
            accepted = ipc::accept(&listener) => match accepted {
                Ok(stream) => {
                    let app = app.clone();
                    let listeners = listeners.clone();
                    let context = context.clone();
                    tokio::spawn(async move {
                        handle_connection(app, listeners, context, stream).await;
                    });
                }
                Err(error) => {
                    logging::warn(format!("accept failed: {error}"));
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            },
            changed = shutdown_rx.changed() => {
                if changed.is_err() || *shutdown_rx.borrow() {
                    break;
                }
            }
        }
    }

    logging::info("shutdown requested; stopping services");
    drop(listener);
    // 先记 interrupted，再停服务；服务的正常 stop 会将命令记为 killed。
    let stopping = router.clone();
    let _ = tokio::task::spawn_blocking(move || stopping.interrupt_all()).await;
    app.shutdown_services(&listeners).await;
    if let Err(error) = gld_host::global_gateway::stop().await {
        eprintln!("停止全局入口失败：{error}");
    }
    let _ = tokio::task::spawn_blocking(move || router.shutdown()).await;
    ipc::cleanup(&paths.socket);
    let _ = std::fs::remove_file(&paths.record);
    logging::info("daemon exited cleanly");
    Ok(())
}

/// 起第一个执行代，之后每次代数变化把 pid 写回 `daemon.json`。
fn start_generations(paths: &DaemonPaths) -> AppResult<Arc<gld_host::generation::Router>> {
    let exe = std::env::current_exe()
        .map_err(|error| AppError::Message(format!("找不到自己的可执行文件：{error}")))?;
    let record_path = paths.record.clone();
    // 一把锁：两次变化并发时，后写的必须是更新的那份。
    let writing = std::sync::Mutex::new(());
    let router = gld_host::generation::Router::start(
        exe,
        Box::new(move |router| {
            let _guard = writing.lock().unwrap_or_else(|e| e.into_inner());
            // 第一次调用时文件还没写，紧接着 run 里那次写会带上 pid。
            if let Some(mut record) = DaemonRecord::read(&record_path) {
                record.generation_pids = router.generation_pids();
                if let Err(error) = record.write(&record_path) {
                    logging::warn(format!("更新 daemon.json 失败：{error}"));
                }
            }
        }),
    )
    .map_err(AppError::Message)?;
    Ok(router)
}

async fn handle_connection(
    app: Arc<App>,
    listeners: Arc<ListenerManager>,
    context: Arc<DaemonContext>,
    mut stream: ipc::Stream,
) {
    let peer_pid = ipc::peer_pid(&stream);
    let (read_half, mut write_half) = tokio::io::split(&mut stream);
    let mut reader = BufReader::new(read_half);

    let line = match tokio::time::timeout(REQUEST_READ_TIMEOUT, ipc::read_line(&mut reader)).await {
        Ok(Ok(Some(line))) => line,
        Ok(Ok(None)) => return,
        Ok(Err(error)) => {
            let _ = reply(&mut write_half, Err(RpcError::protocol(error.to_string()))).await;
            return;
        }
        Err(_) => {
            let _ = reply(&mut write_half, Err(RpcError::protocol("读取请求超时"))).await;
            return;
        }
    };

    let request: Request = match serde_json::from_str(&line) {
        Ok(request) => request,
        Err(error) => {
            logging::warn(format!("malformed request: {error}"));
            let _ = reply(
                &mut write_half,
                Err(RpcError::protocol(format!("请求无法解析：{error}"))),
            )
            .await;
            return;
        }
    };

    let op = request.op_name();
    let started = std::time::Instant::now();
    // 单独 spawn 一层：业务代码 panic 只影响这条连接，并且能转成错误回给客户端。
    let outcome = tokio::spawn({
        let app = app.clone();
        let listeners = listeners.clone();
        let context = context.clone();
        let caller = CallerIdentity::ipc(peer_pid);
        async move { dispatch_with_caller(&app, &listeners, Some(&context), request, caller).await }
    })
    .await
    .unwrap_or_else(|join_error| {
        Err(RpcError::internal(format!(
            "处理请求时守护进程内部出错：{join_error}"
        )))
    });

    match &outcome {
        Ok(_) => logging::info(format!("{op} ok ({} ms)", started.elapsed().as_millis())),
        Err(error) => logging::warn(format!(
            "{op} failed ({} ms): {}",
            started.elapsed().as_millis(),
            error.message
        )),
    }
    let _ = reply(&mut write_half, outcome).await;
}

async fn reply<W: tokio::io::AsyncWrite + Unpin>(
    writer: &mut W,
    outcome: Result<serde_json::Value, RpcError>,
) -> std::io::Result<()> {
    let response: Response = outcome.into();
    let text = serde_json::to_string(&response).unwrap_or_else(|_| {
        r#"{"status":"error","error":{"code":"internal","message":"serialize failed"}}"#.into()
    });
    ipc::write_line(writer, &text).await
}

fn spawn_signal_handler(shutdown_tx: watch::Sender<bool>) {
    tokio::spawn(async move {
        let name = wait_for_signal().await;
        logging::info(format!("received {name}"));
        let _ = shutdown_tx.send(true);
    });
}

#[cfg(unix)]
async fn wait_for_signal() -> &'static str {
    use tokio::signal::unix::{signal, SignalKind};
    let mut term = match signal(SignalKind::terminate()) {
        Ok(stream) => stream,
        Err(_) => return std::future::pending().await,
    };
    let mut int = match signal(SignalKind::interrupt()) {
        Ok(stream) => stream,
        Err(_) => return std::future::pending().await,
    };
    let mut hup = match signal(SignalKind::hangup()) {
        Ok(stream) => stream,
        Err(_) => return std::future::pending().await,
    };
    tokio::select! {
        _ = term.recv() => "SIGTERM",
        _ = int.recv() => "SIGINT",
        _ = hup.recv() => "SIGHUP",
    }
}

#[cfg(windows)]
async fn wait_for_signal() -> &'static str {
    let _ = tokio::signal::ctrl_c().await;
    "Ctrl-C"
}
