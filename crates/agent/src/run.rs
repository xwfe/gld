//! 把一个委派跑起来、盯着、收尾（RFC-0009 4.2）。
//!
//! 不复用 `exec_command` 的会话表：那边一条命令最长 1 小时、会话按调用方分、输出放内存，
//! 委派要 2 小时、要本机命令行也看得见、输出要整份留着给人查。这里直接起进程：
//!
//! - 自己一个进程组，停的时候停整组，Agent 起的子进程一个不留；
//! - 提示从 stdin 喂，喂完就关（不关的话有的 Agent 一直等输入）；
//! - stdout / stderr 直接写进任务目录的文件，"最后几行输出"从文件尾读；
//! - 一个监视线程：进程退出、被叫停、总时长到了、太久没输出，四种收尾。

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime};

use gld_runtime::{redaction::redact_text, runs::create_private_file};

use super::profile::{AgentProfile, ResultFrom, StopSignal};
use super::store::{self, AgentTask, State};

/// recap 最多回多少字节。
pub const RECAP_MAX_BYTES: usize = 32 * 1024;
/// 改动文件最多列多少个。
pub const CHANGED_FILES_MAX: usize = 200;

/// 为什么停。监视线程收尾时按它记状态。
const REASON_NONE: u8 = 0;
const REASON_STOPPED: u8 = 1;
const REASON_INTERRUPTED: u8 = 2;

/// 单个在跑委派的事件唤醒句柄：子进程退出或收到叫停信号时立即唤醒 `watch` / `stop_group`，
/// 取代原先固定的 200ms / 50ms 睡眠轮询。
#[derive(Default)]
struct TaskWake {
    exited: Mutex<Option<Result<Option<i32>, String>>>,
    cv: Condvar,
}

impl TaskWake {
    fn notify(&self) {
        let _guard = lock(&self.exited);
        self.cv.notify_all();
    }

    fn record_exit(&self, outcome: Result<Option<i32>, String>) {
        let mut exited = lock(&self.exited);
        *exited = Some(outcome);
        self.cv.notify_all();
    }

    fn wait_exit_until(&self, deadline: Instant) -> bool {
        let mut exited = lock(&self.exited);
        while exited.is_none() {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let (guard, _) = self
                .cv
                .wait_timeout(exited, deadline - now)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            exited = guard;
        }
        true
    }
}

/// 这个进程里正在跑的委派：任务 id → 它在哪个项目、怎么叫停。
///
/// `gate` 让"派发前最后一次检查 + 起进程"和"写入叫停原因"互斥：叫停要么落在检查前（不起进程），
/// 要么等进程起来后（由 `watch` 收掉）。持 `gate` 时不取 `live()`。
struct Live {
    project_root: PathBuf,
    reason: Arc<AtomicU8>,
    gate: Arc<Mutex<()>>,
    wake: Arc<TaskWake>,
}

static LIVE: LazyLock<Mutex<HashMap<String, Live>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static LIVE_CHANGED: Condvar = Condvar::new();

fn live() -> std::sync::MutexGuard<'static, HashMap<String, Live>> {
    lock(&LIVE)
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn same_dir(a: &Path, b: &Path) -> bool {
    let canonical = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    canonical(a) == canonical(b)
}

/// 这个项目有没有委派在跑，有就是它的任务 id。gld 对这个项目的写和执行据此拦下（RFC-0009 第 5 节第 3 条）。
pub fn running_in(project_root: &Path) -> Option<String> {
    live()
        .iter()
        .find(|(_, entry)| same_dir(&entry.project_root, project_root))
        .map(|(id, _)| id.clone())
}

/// 这个进程里在跑几个委派。
pub fn live_count() -> usize {
    live().len()
}

/// 这个进程里有没有在跑这个任务。
pub fn is_live(task_id: &str) -> bool {
    live().contains_key(task_id)
}

/// 先占住这个项目：同一个项目同时只许一个委派。占不住返回正在跑的那个任务 id。
pub fn reserve(task_id: &str, project_root: &Path) -> Result<(), String> {
    let mut live = live();
    if let Some((id, _)) = live
        .iter()
        .find(|(_, entry)| same_dir(&entry.project_root, project_root))
    {
        return Err(id.clone());
    }
    live.insert(
        task_id.to_string(),
        Live {
            project_root: project_root.to_path_buf(),
            reason: Arc::new(AtomicU8::new(REASON_NONE)),
            gate: Arc::new(Mutex::new(())),
            wake: Arc::new(TaskWake::default()),
        },
    );
    Ok(())
}

pub fn release(task_id: &str) {
    let mut guard = live();
    if guard.remove(task_id).is_some() {
        LIVE_CHANGED.notify_all();
    }
}

#[cfg(all(unix, any(test, feature = "test-hooks")))]
#[doc(hidden)]
pub mod dispatch_test_hook {
    use std::sync::mpsc::{sync_channel, Receiver, SyncSender};

    use super::*;

    type Pause = (PathBuf, SyncSender<()>, Receiver<()>);
    static BEFORE_SPAWN: Mutex<Option<Pause>> = Mutex::new(None);
    static AFTER_SPAWN: Mutex<Option<Pause>> = Mutex::new(None);
    static AFTER_CHECK: Mutex<Option<Pause>> = Mutex::new(None);

    pub fn pause_after_spawn_in(root: &Path) -> (Receiver<()>, SyncSender<()>) {
        pause_in(&AFTER_SPAWN, root)
    }

    pub fn pause_before_spawn_in(root: &Path) -> (Receiver<()>, SyncSender<()>) {
        pause_in(&BEFORE_SPAWN, root)
    }

    pub fn pause_after_stop_check_in(root: &Path) -> (Receiver<()>, SyncSender<()>) {
        pause_in(&AFTER_CHECK, root)
    }

    fn pause_in(hook: &Mutex<Option<Pause>>, root: &Path) -> (Receiver<()>, SyncSender<()>) {
        let (reached, observe) = sync_channel(1);
        let (resume, wait) = sync_channel(1);
        *hook.lock().unwrap() = Some((root.to_path_buf(), reached, wait));
        (observe, resume)
    }

    pub(super) fn after_spawn(root: &Path) {
        pause(&AFTER_SPAWN, root);
    }

    pub(super) fn before_spawn(root: &Path) {
        pause(&BEFORE_SPAWN, root);
    }

    pub(super) fn after_stop_check(root: &Path) {
        pause(&AFTER_CHECK, root);
    }

    fn pause(hook: &Mutex<Option<Pause>>, root: &Path) {
        let pause = {
            let mut hook = hook.lock().unwrap();
            hook.take_if(|(path, _, _)| same_dir(path, root))
        };
        if let Some((_, reached, wait)) = pause {
            let _ = reached.send(());
            let _ = wait.recv_timeout(Duration::from_secs(5));
        }
    }
}

/// 把结局写进记录、再放开项目，两步在同一把锁里做。
///
/// 分开做的话，中间有一小段：记录已经写着跑完了，项目却还占着。这时照着记录再起一个委派，
/// 会被 `AGENT_TASK_RUNNING` 挡回去，说的还是刚跑完的那个任务（审查 §119）。
/// 先放开再写也不行：记录还是 `running` 而表里已经没有它，读的人会把它判成 `unknown`。
fn finish(task_dir: &Path, task: &AgentTask) {
    let mut live = live();
    if let Err(error) = store::write(task_dir, task) {
        eprintln!("委派记录写不进 {}：{error}", task_dir.display());
    }
    #[cfg(all(test, unix))]
    tests_hook::pause_before_release(Path::new(&task.workspace_root));
    live.remove(&task.task_id);
    LIVE_CHANGED.notify_all();
}

/// 只给测试用（委派的测试只在 unix 上跑）：把“写完记录”和“放开项目”之间拉长，让先后顺序的问题每次都露出来。
#[cfg(all(test, unix))]
pub(super) mod tests_hook {
    use super::*;

    static PAUSE_IN: Mutex<Option<PathBuf>> = Mutex::new(None);

    /// 之后这个项目的委派收尾时，在放开项目前停 200 毫秒。别的项目不受影响。
    pub fn pause_when_finishing_in(project_root: &Path) {
        *PAUSE_IN.lock().unwrap_or_else(|p| p.into_inner()) = Some(project_root.to_path_buf());
    }

    pub(super) fn pause_before_release(project_root: &Path) {
        let wanted = PAUSE_IN.lock().unwrap_or_else(|p| p.into_inner()).clone();
        if wanted.is_some_and(|wanted| same_dir(&wanted, project_root)) {
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

/// 叫停一个在跑的委派。不在本进程里跑的返回 false。
pub fn request_stop(task_id: &str) -> bool {
    let found = live().get(task_id).map(|entry| {
        (
            Arc::clone(&entry.reason),
            Arc::clone(&entry.gate),
            Arc::clone(&entry.wake),
        )
    });
    match found {
        Some((reason, gate, wake)) => {
            let _gate = lock(&gate);
            reason.store(REASON_STOPPED, Ordering::SeqCst);
            wake.notify();
            true
        }
        None => false,
    }
}

/// gld 正常退出：停掉所有在跑的委派、记成 `interrupted`，最多等 `wait`。
pub fn interrupt_all(wait: Duration) {
    let entries: Vec<_> = live()
        .values()
        .map(|entry| {
            (
                Arc::clone(&entry.reason),
                Arc::clone(&entry.gate),
                Arc::clone(&entry.wake),
            )
        })
        .collect();
    for (reason, gate, wake) in entries {
        let _gate = lock(&gate);
        reason.store(REASON_INTERRUPTED, Ordering::SeqCst);
        wake.notify();
    }
    let deadline = Instant::now() + wait;
    let mut guard = live();
    while !guard.is_empty() {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let (next, _) = LIVE_CHANGED
            .wait_timeout(guard, deadline - now)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard = next;
    }
}

/// 起跑需要的东西。任务记录已经写好、项目已经 [`reserve`] 过。
pub struct Launch {
    pub task: AgentTask,
    pub task_dir: PathBuf,
    pub profile: AgentProfile,
    pub prompt: String,
    pub total_timeout: Duration,
    /// 调用侧指定无条件移除的环境变量；不受档案 `env_pass` 影响。
    pub remove_env: Vec<String>,
    /// 在环境变量清洗完成后显式注入的标记（例如本实例的 AI 子进程指纹）。
    pub set_env: Vec<(String, String)>,
    /// 项目与全局 `executable_paths` 拼上系统 `PATH` 的合成搜索路径；`None` 时沿用当前进程 `PATH`。
    pub search_path: Option<OsString>,
}

/// 起进程、起监视线程。失败时任务记成 `failed`、放开项目，返回原因。
pub fn launch(launch: Launch) -> Result<AgentTask, String> {
    let Launch {
        mut task,
        task_dir,
        profile,
        prompt,
        total_timeout,
        remove_env,
        set_env,
        search_path,
    } = launch;
    let search_path_ref = search_path.as_deref();
    let (reason, gate, wake) = match live().get(&task.task_id) {
        Some(entry) => (
            Arc::clone(&entry.reason),
            Arc::clone(&entry.gate),
            Arc::clone(&entry.wake),
        ),
        None => return Err("内部错误：任务没有先占住项目".into()),
    };
    let root = PathBuf::from(&task.workspace_root);
    let before = snapshot(&root, &task_dir, "before", search_path_ref);
    let result_file = task_dir.join(store::RESULT_FILE);
    let _ = fs::remove_file(&result_file);
    let (argv, prompt_on_stdin) = profile.argv(
        super::profile::Choice {
            self_approval: task.agent_approval == "self",
            model: &task.model,
            effort: &task.effort,
        },
        &root,
        &result_file,
        &prompt,
    );
    if argv.is_empty() {
        // 调用方漏查也起不来，不换成全放开的那条命令。
        task.state = State::Failed;
        task.failure = Some(format!(
            "档案 {} 没有 agent-approval={} 要用的命令",
            profile.name, task.agent_approval
        ));
        task.finished_at_ms = Some(now_ms());
        finish(&task_dir, &task);
        return Err(task.failure.clone().unwrap_or_default());
    }
    task.agent_version = agent_version(&argv[0], &task_dir, search_path_ref);
    task.version_unverified = !profile.verified.is_empty()
        && !task
            .agent_version
            .as_deref()
            .is_some_and(|version| profile.verified.iter().any(|ok| version.contains(ok)));

    #[cfg(all(unix, any(test, feature = "test-hooks")))]
    dispatch_test_hook::before_spawn(&root);
    let gate_guard = lock(&gate);
    let why = reason.load(Ordering::SeqCst);
    if why != REASON_NONE {
        drop(gate_guard);
        task.state = stopped_state(why);
        task.finished_at_ms = Some(now_ms());
        finish(&task_dir, &task);
        return Ok(task);
    }
    #[cfg(all(unix, any(test, feature = "test-hooks")))]
    dispatch_test_hook::after_stop_check(&root);
    let spawned = spawn(SpawnSpec {
        argv: &argv,
        root: &root,
        task_dir: &task_dir,
        profile: &profile,
        stdin_text: prompt_on_stdin.then_some(prompt.as_str()),
        remove_env: &remove_env,
        set_env: &set_env,
        search_path: search_path_ref,
    });
    drop(gate_guard);
    let child = match spawned {
        Ok(child) => child,
        Err(error) => {
            task.state = State::Failed;
            task.failure = Some(format!("起不来 {}：{error}", argv[0]));
            task.finished_at_ms = Some(now_ms());
            finish(&task_dir, &task);
            return Err(task.failure.clone().unwrap_or_default());
        }
    };
    #[cfg(all(unix, any(test, feature = "test-hooks")))]
    dispatch_test_hook::after_spawn(&root);
    let process_job = gld_runtime::session::ProcessJob::attach_std_child(&child);
    task.pid = Some(child.id());
    task.state = State::Running;
    task.started_at_ms = Some(now_ms());
    if let Err(error) = store::write(&task_dir, &task) {
        eprintln!("委派记录写不进 {}：{error}", task_dir.display());
    }
    let started = task.clone();
    let job = WatchJob {
        child,
        process_job,
        task,
        task_dir,
        profile,
        total_timeout,
        before,
        reason,
        wake,
        search_path,
    };
    std::thread::Builder::new()
        .name(format!(
            "agent-{}",
            &started.task_id[..started.task_id.len().min(8)]
        ))
        .spawn(move || watch(job))
        .map_err(|error| format!("起不了监视线程：{error}"))?;
    Ok(started)
}

struct SpawnSpec<'a> {
    argv: &'a [String],
    root: &'a Path,
    task_dir: &'a Path,
    profile: &'a AgentProfile,
    stdin_text: Option<&'a str>,
    remove_env: &'a [String],
    set_env: &'a [(String, String)],
    search_path: Option<&'a OsStr>,
}

fn spawn(spec: SpawnSpec<'_>) -> Result<Child, String> {
    let open = |name: &str| {
        create_private_file(&spec.task_dir.join(name))
            .map_err(|error| format!("建不了 {name}：{error}"))
    };
    let program =
        gld_runtime::exec::resolve_system_program(&spec.argv[0], spec.root, spec.search_path)
            .unwrap_or_else(|| PathBuf::from(&spec.argv[0]));
    let mut command = gld_runtime::exec::std_command_for_program(
        &program,
        &spec.argv[1..],
        spec.search_path,
        true,
    );
    command
        .current_dir(spec.root)
        .stdin(Stdio::piped())
        .stdout(open(store::STDOUT_FILE)?)
        .stderr(open(store::STDERR_FILE)?);
    for name in spec.remove_env {
        command.env_remove(name);
    }
    // 和 exec_command 共用密钥过滤规则；档案可以放行 Agent 登录需要的变量。
    for name in gld_runtime::exec::withheld_env_names() {
        if !spec.profile.env_pass.contains(&name) {
            command.env_remove(name);
        }
    }
    for (key, value) in spec.set_env {
        command.env(key, value);
    }
    let mut child = command.spawn().map_err(|error| error.to_string())?;
    let mut stdin = child.stdin.take();
    let text = spec.stdin_text.unwrap_or_default().to_string();
    // 另起线程写：提示很长、Agent 又不急着读的话，写满管道会卡住这里。
    std::thread::spawn(move || {
        if let Some(stdin) = stdin.as_mut() {
            let _ = stdin.write_all(text.as_bytes());
        }
        drop(stdin);
    });
    Ok(child)
}

/// `<程序> --version` 的第一行，最多等 5 秒。拿不到就是 None，不挡着起跑。
///
/// 在任务目录里问：认不得 `--version` 的程序会把它当成普通参数照常干活，写出来的东西
/// 落在任务目录，不落在项目里或者 gld 的当前目录（测试的假脚本就这么干过）。
fn agent_version(program: &str, task_dir: &Path, search_path: Option<&OsStr>) -> Option<String> {
    let resolved = gld_runtime::exec::resolve_system_program(program, task_dir, search_path)?;
    let args = vec!["--version".to_string()];
    let mut child = gld_runtime::exec::std_command_for_program(&resolved, &args, search_path, true)
        .current_dir(task_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let pid = child.id();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                gld_runtime::session::terminate_process_tree(pid, "KILL");
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let output = child.wait_with_output().ok()?;
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_string)
}

enum Ending {
    Exited(Option<i32>),
    Stopped(u8),
    TimedOut(String),
}

fn stopped_state(why: u8) -> State {
    if why == REASON_INTERRUPTED {
        State::Interrupted
    } else {
        State::Stopped
    }
}

struct WatchJob {
    child: Child,
    process_job: Option<gld_runtime::session::ProcessJob>,
    task: AgentTask,
    task_dir: PathBuf,
    profile: AgentProfile,
    total_timeout: Duration,
    before: Option<Snapshot>,
    reason: Arc<AtomicU8>,
    wake: Arc<TaskWake>,
    search_path: Option<OsString>,
}

fn watch(job: WatchJob) {
    let WatchJob {
        mut child,
        process_job,
        mut task,
        task_dir,
        profile,
        total_timeout,
        before,
        reason,
        wake,
        search_path,
    } = job;
    let search_path_ref = search_path.as_deref();
    let started = Instant::now();
    let idle_timeout = Duration::from_secs(profile.idle_timeout_secs.max(1));
    let mut last_size = 0u64;
    let mut last_output = Instant::now();
    let pid = child.id();
    let reaper_wake = Arc::clone(&wake);
    let reaper_name = format!("agent-reap-{}", &task.task_id[..task.task_id.len().min(8)]);
    if let Err(error) = std::thread::Builder::new()
        .name(reaper_name)
        .spawn(move || {
            let outcome = child
                .wait()
                .map(|status| status.code())
                .map_err(|err| format!("等进程时出错：{err}"));
            reaper_wake.record_exit(outcome);
        })
    {
        if !process_job.as_ref().is_some_and(|job| job.terminate()) {
            gld_runtime::session::terminate_process_tree(pid, "KILL");
        }
        task.state = State::Failed;
        task.failure = Some(format!("起不了进程等待线程：{error}"));
        task.finished_at_ms = Some(now_ms());
        finish(&task_dir, &task);
        return;
    }

    let ending = loop {
        let size = output_size(&task_dir);
        if size != last_size {
            last_size = size;
            last_output = Instant::now();
        }

        let mut exited = lock(&wake.exited);
        if let Some(outcome) = exited.take() {
            drop(exited);
            match outcome {
                Ok(code) => break Ending::Exited(code),
                Err(error) => {
                    task.failure = Some(error);
                    break Ending::Exited(None);
                }
            }
        }
        let why = reason.load(Ordering::SeqCst);
        if why != REASON_NONE {
            drop(exited);
            stop_group(pid, process_job.as_ref(), profile.stop_signal, &wake);
            break Ending::Stopped(why);
        }
        let elapsed_total = started.elapsed();
        if elapsed_total >= total_timeout {
            drop(exited);
            stop_group(pid, process_job.as_ref(), profile.stop_signal, &wake);
            break Ending::TimedOut(format!(
                "总时长到了（{} 分钟）",
                total_timeout.as_secs() / 60
            ));
        }
        let elapsed_idle = last_output.elapsed();
        if elapsed_idle >= idle_timeout {
            drop(exited);
            stop_group(pid, process_job.as_ref(), profile.stop_signal, &wake);
            break Ending::TimedOut(format!(
                "{} 秒没有任何输出，按卡住处理",
                idle_timeout.as_secs()
            ));
        }

        let rem_total = total_timeout.saturating_sub(elapsed_total);
        let rem_idle = idle_timeout.saturating_sub(elapsed_idle);
        let idle_probe = (rem_idle / 2)
            .clamp(Duration::from_millis(100), Duration::from_secs(2))
            .min(rem_idle);
        let wait_for = rem_total.min(idle_probe);
        let _ = wake.cv.wait_timeout(exited, wait_for);
    };
    // 正常退出也收一遍整组：全权跑的 Agent 留下的后台进程（dev server 之类）没人管就一直占着。
    #[cfg(unix)]
    signal(pid as i32, libc::SIGTERM);
    #[cfg(not(unix))]
    if matches!(ending, Ending::Exited(_))
        && !process_job.as_ref().is_some_and(|job| job.terminate())
    {
        gld_runtime::session::terminate_process_tree(pid, "TERM");
    }

    let root = PathBuf::from(&task.workspace_root);
    task.finished_at_ms = Some(now_ms());
    match ending {
        Ending::Exited(code) => {
            task.exit_code = code;
            match read_result(&profile, &task_dir) {
                Ok(recap) if code == Some(0) => {
                    task.recap = Some(recap);
                    task.state = State::AwaitingReview;
                }
                Ok(recap) => {
                    task.recap = Some(recap);
                    task.state = State::Failed;
                    task.failure
                        .get_or_insert_with(|| format!("退出码 {code:?}"));
                }
                Err(error) => {
                    task.state = State::Failed;
                    task.failure.get_or_insert(error);
                }
            }
        }
        Ending::Stopped(why) => {
            task.state = stopped_state(why);
            task.recap = read_result(&profile, &task_dir).ok();
        }
        Ending::TimedOut(why) => {
            task.state = State::Timeout;
            task.failure = Some(why);
            task.recap = read_result(&profile, &task_dir).ok();
        }
    }
    let after = snapshot(&root, &task_dir, "after", search_path_ref);
    task.before_tree = before.as_ref().map(|snapshot| snapshot.tree.clone());
    task.after_tree = after.as_ref().map(|snapshot| snapshot.tree.clone());
    match (&before, &after) {
        (Some(before), Some(after)) => {
            match task_diff(&root, &task_dir, before, after, search_path_ref) {
                Some((mut stats, bytes)) => {
                    task.changed_files_truncated = stats.len() > CHANGED_FILES_MAX;
                    stats.truncate(CHANGED_FILES_MAX);
                    task.changed_files = stats.iter().map(|stat| stat.path.clone()).collect();
                    task.file_stats = stats;
                    task.diff_bytes = Some(bytes);
                    // Agent 被叮嘱了别提交；提交了也照样算进 diff（树比的是工作区），只是要让审核的人知道。
                    task.head_moved = before.head != after.head;
                }
                None => task.changes_unknown = true,
            }
        }
        _ => task.changes_unknown = true,
    }
    finish(&task_dir, &task);
}

fn output_size(task_dir: &Path) -> u64 {
    [store::STDOUT_FILE, store::STDERR_FILE]
        .iter()
        .filter_map(|name| fs::metadata(task_dir.join(name)).ok())
        .map(|meta| meta.len())
        .sum()
}

/// 先发档案的信号等 5 秒，再 TERM 等 3 秒，最后 KILL。停的是整个进程组 / 进程树。
fn stop_group(
    pid: u32,
    process_job: Option<&gld_runtime::session::ProcessJob>,
    first: StopSignal,
    wake: &TaskWake,
) {
    #[cfg(unix)]
    {
        let _ = process_job;
        let pgid = pid as i32;
        let first = match first {
            StopSignal::Int => libc::SIGINT,
            StopSignal::Term => libc::SIGTERM,
        };
        for (sig, wait) in [
            (first, Duration::from_secs(5)),
            (libc::SIGTERM, Duration::from_secs(3)),
        ] {
            signal(pgid, sig);
            if wake.wait_exit_until(Instant::now() + wait) {
                return;
            }
        }
        signal(pgid, libc::SIGKILL);
    }
    #[cfg(not(unix))]
    {
        let _ = first;
        if !process_job.is_some_and(|job| job.terminate()) {
            gld_runtime::session::terminate_process_tree(pid, "KILL");
        }
    }
    let _ = wake.wait_exit_until(Instant::now() + Duration::from_secs(5));
}

#[cfg(unix)]
#[allow(unsafe_code)]
fn signal(pgid: i32, sig: i32) {
    // SAFETY: kill 只是发信号；负的 pid 表示整个进程组，组已经没了会回 ESRCH，忽略。
    unsafe {
        libc::kill(-pgid, sig);
    }
}

/// 按档案取 Agent 的最后一条消息，脱敏、截到 [`RECAP_MAX_BYTES`]。
fn read_result(profile: &AgentProfile, task_dir: &Path) -> Result<String, String> {
    let text = match profile.result.from {
        ResultFrom::File => fs::read_to_string(task_dir.join(store::RESULT_FILE))
            .map_err(|_| "Agent 没写出结果文件".to_string())?,
        ResultFrom::Stdout => fs::read_to_string(task_dir.join(store::STDOUT_FILE))
            .map_err(|error| format!("读不了输出：{error}"))?,
        ResultFrom::Json => {
            let stdout = fs::read_to_string(task_dir.join(store::STDOUT_FILE))
                .map_err(|error| format!("读不了输出：{error}"))?;
            json_field(&stdout, &profile.result.field).ok_or_else(|| {
                format!(
                    "输出里找不到 JSON 字段 {}（输出前 2 KB：{}）",
                    profile.result.field,
                    stdout.chars().take(2048).collect::<String>()
                )
            })?
        }
    };
    let mut text = text.trim().to_string();
    if text.len() > RECAP_MAX_BYTES {
        let mut end = RECAP_MAX_BYTES;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push_str("\n…[截断，全文见任务目录]");
    }
    redact_text(&mut text);
    Ok(text)
}

/// 整个输出是一个 JSON 对象就从它取；不是的话从最后一行往前找第一个能解析的。
fn json_field(stdout: &str, field: &str) -> Option<String> {
    let parsed = serde_json::from_str::<serde_json::Value>(stdout.trim())
        .ok()
        .or_else(|| {
            stdout
                .lines()
                .rev()
                .find_map(|line| serde_json::from_str::<serde_json::Value>(line.trim()).ok())
        })?;
    match parsed.get(field)? {
        serde_json::Value::String(text) => Some(text.clone()),
        other => Some(other.to_string()),
    }
}

/// 项目某一刻的样子：整个工作区写成的一棵 git 树，加上 HEAD。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Snapshot {
    tree: String,
    head: Option<String>,
}

fn git_with(
    root: &Path,
    index: Option<&Path>,
    args: &[&str],
    search_path: Option<&OsStr>,
) -> Option<Vec<u8>> {
    let git = gld_runtime::exec::resolve_system_program("git", root, search_path)
        .unwrap_or_else(|| PathBuf::from("git"));
    let owned_args: Vec<String> = args.iter().map(|arg| (*arg).to_string()).collect();
    let mut command =
        gld_runtime::exec::std_command_for_program(&git, &owned_args, search_path, false);
    command
        .current_dir(root)
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    }
    let output = command.output().ok()?;
    output.status.success().then_some(output.stdout)
}

fn git(root: &Path, args: &[&str], search_path: Option<&OsStr>) -> Option<Vec<u8>> {
    git_with(root, None, args, search_path)
}

/// 把工作区整个写成一棵树。不是 git 仓库（或者没装 git）就是 None，改动记成"不知道"，不瞎报。
///
/// 用任务目录里的临时 index（`GIT_INDEX_FILE`）`git add -A` 再 `write-tree`：**不碰用户自己的 index 和工作区**；
/// 没提交的、新建的文件都在树里，`.gitignore` 忽略的不在。跑前跑后两棵树一比，就是这次任务自己改了什么——
/// 以前跟 HEAD 比，上一轮委派没提交的改动会混进来，审核的人分不清（审查 §44）。
///
/// 临时 index 先从用户的 index 复制一份：`git add -A` 靠里面记的文件状态跳过没变的文件，大仓库也不用整个重读。
/// 代价是往仓库的对象库里写了 blob 和树，没人引用，过期后 `git gc` 会清掉。
fn snapshot(
    root: &Path,
    task_dir: &Path,
    label: &str,
    search_path: Option<&OsStr>,
) -> Option<Snapshot> {
    let index = task_dir.join(format!("{label}.index"));
    let _ = fs::remove_file(&index);
    if let Some(path) = git(root, &["rev-parse", "--git-path", "index"], search_path) {
        let path = PathBuf::from(String::from_utf8_lossy(&path).trim());
        let _ = fs::copy(root.join(path), &index);
    }
    // --ignore-errors：有个文件读不了（权限之类）不该让整棵树都记不下来。
    let tree = git_with(
        root,
        Some(&index),
        &["add", "-A", "--ignore-errors", "--", "."],
        search_path,
    )
    .and_then(|_| git_with(root, Some(&index), &["write-tree"], search_path));
    let _ = fs::remove_file(&index);
    let tree = String::from_utf8_lossy(&tree?).trim().to_string();
    let head = git(root, &["rev-parse", "--verify", "-q", "HEAD"], search_path)
        .map(|out| String::from_utf8_lossy(&out).trim().to_string());
    Some(Snapshot { tree, head })
}

/// 两棵树之间改了哪些文件、各增删几行，并把完整 diff 写进任务目录的 [`store::DIFF_FILE`]。
/// 返回每个文件的行数和 diff 字节数。
///
/// 不跑仓库配置的外部 diff 和 textconv：那是项目里配的程序，审核时不该替它执行。
/// `--numstat` 要读文件内容才数得出行，所以它也得带 `--no-textconv`。
fn task_diff(
    root: &Path,
    task_dir: &Path,
    before: &Snapshot,
    after: &Snapshot,
    search_path: Option<&OsStr>,
) -> Option<(Vec<store::FileStat>, u64)> {
    let numstat = git(
        root,
        &[
            "diff",
            "--numstat",
            "-z",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            &before.tree,
            &after.tree,
        ],
        search_path,
    )?;
    let mut stats = parse_numstat(&numstat);
    let patch = git(
        root,
        &[
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            &before.tree,
            &after.tree,
        ],
        search_path,
    )?;
    // 两次 git diff 比的是同样两棵树、同样不认改名，文件一样、顺序一样。对不上就不记位置，不能把一个文件的段标到另一个头上。
    let sections = file_sections(&patch);
    if sections.len() == stats.len() {
        for (stat, (offset, bytes)) in stats.iter_mut().zip(sections) {
            stat.diff_offset = Some(offset);
            stat.diff_bytes = Some(bytes);
        }
    } else {
        eprintln!(
            "任务 diff 有 {} 段、numstat 有 {} 个文件，对不上，不记每个文件的位置",
            sections.len(),
            stats.len()
        );
    }
    let written = create_private_file(&task_dir.join(store::DIFF_FILE))
        .and_then(|mut file| file.write_all(&patch));
    if let Err(error) = written {
        eprintln!("任务 diff 写不进 {}：{error}", task_dir.display());
    }
    Some((stats, patch.len() as u64))
}

/// `git diff --numstat -z --no-renames` 的输出：每个文件一条 `增\t删\t路径\0`，二进制文件的增删是 `-`。
/// 不带 `--no-renames` 的话改名会变成另一种格式（路径分两段），这里不认。
fn parse_numstat(raw: &[u8]) -> Vec<store::FileStat> {
    raw.split(|byte| *byte == 0)
        .filter(|record| !record.is_empty())
        .filter_map(|record| {
            let mut fields = record.splitn(3, |byte| *byte == b'\t');
            let count = |field: &[u8]| std::str::from_utf8(field).ok()?.parse::<u64>().ok();
            let added = fields.next()?;
            let deleted = fields.next()?;
            let path = fields.next().filter(|path| !path.is_empty())?;
            Some(store::FileStat {
                path: String::from_utf8_lossy(path).into_owned(),
                added: count(added),
                deleted: count(deleted),
                diff_offset: None,
                diff_bytes: None,
            })
        })
        .collect()
}

/// 完整 diff 里每个文件那一段从第几个字节起、多长，按出现的顺序。
///
/// 每段从行首的 `diff --git ` 起。diff 的内容行都带 ` `、`+`、`-`、`\` 前缀，路径里的换行 git 会转义，
/// 所以行首出现这几个字就是下一个文件的开头。改模式、二进制、空文件也各有一段，和 numstat 一一对应。
fn file_sections(patch: &[u8]) -> Vec<(u64, u64)> {
    const HEADER: &[u8] = b"diff --git ";
    let starts: Vec<usize> = std::iter::once(0)
        .chain(
            patch
                .iter()
                .enumerate()
                .filter(|(_, byte)| **byte == b'\n')
                .map(|(at, _)| at + 1),
        )
        .filter(|&start| patch[start..].starts_with(HEADER))
        .collect();
    starts
        .iter()
        .enumerate()
        .map(|(n, &start)| {
            let end = starts.get(n + 1).copied().unwrap_or(patch.len());
            (start as u64, (end - start) as u64)
        })
        .collect()
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn stopping_during_dispatch_returns_stopped_without_spawning() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("project");
        fs::create_dir(&root).unwrap();
        let task: AgentTask = serde_json::from_value(serde_json::json!({
            "task_id": uuid::Uuid::new_v4().to_string(),
            "project_id": "project",
            "workspace_root": root,
            "workspace_name": "project",
            "agent": "fake",
            "caller": "local",
            "prompt_preview": "test",
            "state": "dispatching",
            "created_at_ms": 1,
            "dispatched_at_ms": 2
        }))
        .unwrap();
        let id = task.task_id.clone();
        let task_dir = store::task_dir(home.path(), &task.project_id, &id);
        store::write(&task_dir, &task).unwrap();
        let profile = serde_json::from_value(serde_json::json!({
            "command": ["/bin/sh", "-c", "touch agent-ran"],
            "result": {"from": "stdout"}
        }))
        .unwrap();
        reserve(&id, &root).unwrap();
        let (before_spawn, resume) = dispatch_test_hook::pause_before_spawn_in(&root);
        let stopped = std::thread::scope(|scope| {
            let launching = scope.spawn(|| {
                launch(Launch {
                    task,
                    task_dir: task_dir.clone(),
                    profile,
                    prompt: String::new(),
                    total_timeout: Duration::from_secs(10),
                    remove_env: Vec::new(),
                    set_env: Vec::new(),
                    search_path: None,
                })
            });
            before_spawn.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(request_stop(&id));
            resume.send(()).unwrap();
            launching.join().unwrap().unwrap()
        });
        assert_eq!(stopped.state, State::Stopped);
        assert!(stopped.finished_at_ms.is_some());
        assert_eq!(stopped.pid, None);
        assert_eq!(store::read(&task_dir).unwrap(), stopped);
        assert!(!root.join("agent-ran").exists());
        assert!(running_in(&root).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn stop_after_the_last_check_waits_for_spawn_then_stops_the_agent() {
        use std::sync::mpsc::{channel, RecvTimeoutError};

        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("project");
        fs::create_dir(&root).unwrap();
        let task: AgentTask = serde_json::from_value(serde_json::json!({
            "task_id": uuid::Uuid::new_v4().to_string(),
            "project_id": "project",
            "workspace_root": root,
            "workspace_name": "project",
            "agent": "fake",
            "caller": "local",
            "prompt_preview": "test",
            "state": "dispatching",
            "created_at_ms": 1,
            "dispatched_at_ms": 2
        }))
        .unwrap();
        let id = task.task_id.clone();
        let task_dir = store::task_dir(home.path(), &task.project_id, &id);
        store::write(&task_dir, &task).unwrap();
        let profile = serde_json::from_value(serde_json::json!({
            "command": ["/bin/sh", "-c", "touch agent-ran; exec sleep 30"],
            "result": {"from": "stdout"}
        }))
        .unwrap();
        reserve(&id, &root).unwrap();
        let (after_check, resume) = dispatch_test_hook::pause_after_stop_check_in(&root);
        std::thread::scope(|scope| {
            let launching = scope.spawn(|| {
                launch(Launch {
                    task,
                    task_dir: task_dir.clone(),
                    profile,
                    prompt: String::new(),
                    total_timeout: Duration::from_secs(10),
                    remove_env: Vec::new(),
                    set_env: Vec::new(),
                    search_path: None,
                })
            });
            after_check.recv_timeout(Duration::from_secs(5)).unwrap();
            let (stopped_tx, stopped_rx) = channel();
            let stop_id = id.clone();
            scope.spawn(move || stopped_tx.send(request_stop(&stop_id)).unwrap());
            assert_eq!(
                stopped_rx.recv_timeout(Duration::from_millis(300)),
                Err(RecvTimeoutError::Timeout),
                "stop returned while launch held the gate"
            );
            resume.send(()).unwrap();
            let started = launching.join().unwrap().unwrap();
            assert_eq!(started.state, State::Running);
            assert!(started.pid.is_some());
            assert_eq!(stopped_rx.recv_timeout(Duration::from_secs(5)), Ok(true));
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        let record = loop {
            let record = store::read(&task_dir).unwrap();
            if record.state == State::Stopped {
                break record;
            }
            assert!(Instant::now() < deadline, "agent was not stopped");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(record.finished_at_ms.is_some());
        assert!(running_in(&root).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_task_recorded_as_finished_no_longer_holds_its_project() {
        let home = tempfile::tempdir().expect("home");
        let root = home.path().join("project");
        fs::create_dir_all(&root).expect("project");
        let task_dir = store::task_dir(home.path(), "project", "task");
        let task = AgentTask {
            task_id: "task".into(),
            project_id: "project".into(),
            workspace_root: root.to_string_lossy().into_owned(),
            workspace_name: "project".into(),
            agent: "fake".into(),
            caller: "local".into(),
            grant: None,
            client_request_id: None,
            request_digest: None,
            prompt_preview: String::new(),
            agent_approval: "all".into(),
            model: String::new(),
            effort: String::new(),
            approval_changes: Vec::new(),
            state: State::Running,
            dispatched_at_ms: None,
            created_at_ms: 1,
            timeout_minutes: 30,
            started_at_ms: Some(1),
            finished_at_ms: None,
            pid: None,
            owner: None,
            owner_pid: None,
            exit_code: None,
            agent_version: None,
            version_unverified: false,
            recap: None,
            failure: None,
            changed_files: Vec::new(),
            file_stats: Vec::new(),
            changed_files_truncated: false,
            changes_unknown: false,
            diff_bytes: None,
            before_tree: None,
            after_tree: None,
            head_moved: false,
            review: None,
        };
        store::write(&task_dir, &task).expect("running record");
        reserve(&task.task_id, &root).expect("reserve project");

        let mut finished = task.clone();
        finished.state = State::AwaitingReview;
        finished.finished_at_ms = Some(2);
        tests_hook::pause_when_finishing_in(&root);
        let finish_dir = task_dir.clone();
        let finishing = std::thread::spawn(move || finish(&finish_dir, &finished));

        let deadline = Instant::now() + Duration::from_secs(2);
        while !store::read(&task_dir).is_some_and(|record| record.state == State::AwaitingReview) {
            assert!(Instant::now() < deadline, "finished record was not written");
            std::thread::sleep(Duration::from_millis(5));
        }

        let next = reserve("next", &root);
        finishing.join().expect("finish thread");
        assert_eq!(next, Ok(()), "finished task still holds its project");
        live().remove("next");
        assert_eq!(
            store::read(&task_dir).expect("finished record").state,
            State::AwaitingReview
        );
    }

    /// `--numstat -z` 的路径原样带着，里面有制表符也不切开。
    #[test]
    fn numstat_records_keep_tabs_in_paths_and_mark_binaries() {
        let stats = parse_numstat(b"3\t1\ta\tb.txt\0-\t-\timg.png\0\0");
        assert_eq!(
            stats,
            vec![
                store::FileStat {
                    path: "a\tb.txt".into(),
                    added: Some(3),
                    deleted: Some(1),
                    diff_offset: None,
                    diff_bytes: None,
                },
                store::FileStat {
                    path: "img.png".into(),
                    added: None,
                    deleted: None,
                    diff_offset: None,
                    diff_bytes: None,
                },
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn request_stop_wakes_watcher_immediately_without_polling_lag() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("project");
        fs::create_dir(&root).unwrap();
        let task: AgentTask = serde_json::from_value(serde_json::json!({
            "task_id": uuid::Uuid::new_v4().to_string(),
            "project_id": "project",
            "workspace_root": root,
            "workspace_name": "project",
            "agent": "fake",
            "caller": "local",
            "prompt_preview": "test",
            "state": "dispatching",
            "created_at_ms": 1,
            "dispatched_at_ms": 2
        }))
        .unwrap();
        let id = task.task_id.clone();
        let task_dir = store::task_dir(home.path(), &task.project_id, &id);
        store::write(&task_dir, &task).unwrap();
        let ready = root.join("ready");
        let profile = serde_json::from_value(serde_json::json!({
            "command": ["/bin/sh", "-c", "touch ready; exec sleep 60"],
            "stop_signal": "TERM",
            "idle_timeout_secs": 300,
            "result": {"from": "stdout"}
        }))
        .unwrap();
        reserve(&id, &root).unwrap();
        launch(Launch {
            task,
            task_dir: task_dir.clone(),
            profile,
            prompt: String::new(),
            total_timeout: Duration::from_secs(60),
            remove_env: Vec::new(),
            set_env: Vec::new(),
            search_path: None,
        })
        .unwrap();

        let wait_ready = Instant::now() + Duration::from_secs(5);
        while !ready.exists() {
            assert!(Instant::now() < wait_ready, "agent did not reach sleep");
            std::thread::sleep(Duration::from_millis(5));
        }
        // 让监视线程进入 2 秒的条件变量等待窗口，再验证叫停无需等满轮询周期。
        std::thread::sleep(Duration::from_millis(30));
        let stop_started = Instant::now();
        assert!(request_stop(&id));
        while running_in(&root).is_some() {
            assert!(
                stop_started.elapsed() < Duration::from_millis(500),
                "event-driven stop took too long: {:?}",
                stop_started.elapsed()
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(store::read(&task_dir).unwrap().state, State::Stopped);
    }
}
