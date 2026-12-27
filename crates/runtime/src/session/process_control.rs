//! 操作系统的进程组 / Win32 Job Object 托管与进程树停止。
//!
//! Unix 使用独立进程组信号；Windows 优先将子进程放入带
//! `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK` 的内核
//! Job Object，既避免频繁派生 `taskkill.exe`，也能在中间父进程提前退出或宿主异常终止时
//! 由内核完整回收整棵子孙进程树。

#![allow(unsafe_code)]

use std::collections::{HashMap, HashSet, VecDeque};

/// 跨平台子进程树托管句柄：Windows 持有内核 Job Object，其他平台为零开销占位类型。
pub struct ProcessJob {
    #[cfg(windows)]
    raw_handle: isize,
}

impl ProcessJob {
    /// 将刚启动的 `tokio::process::Child` 纳入进程树托管。
    pub fn attach_tokio_child(child: &tokio::process::Child) -> Option<Self> {
        #[cfg(windows)]
        {
            child.raw_handle().and_then(Self::create_and_assign_raw)
        }
        #[cfg(not(windows))]
        {
            let _ = child;
            None
        }
    }

    /// 将刚启动的 `std::process::Child` 纳入进程树托管。
    pub fn attach_std_child(child: &std::process::Child) -> Option<Self> {
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            Self::create_and_assign_raw(child.as_raw_handle())
        }
        #[cfg(not(windows))]
        {
            let _ = child;
            None
        }
    }

    /// 原子终止托管范围内的全部子孙进程；返回 `true` 表示已由内核作业对象完成终止。
    pub fn terminate(&self) -> bool {
        #[cfg(windows)]
        {
            use windows::Win32::Foundation::HANDLE;
            use windows::Win32::System::JobObjects::TerminateJobObject;
            // SAFETY: raw_handle 来自 CreateJobObjectW 成功返回且由本结构体独占生命周期。
            unsafe {
                TerminateJobObject(HANDLE(self.raw_handle as *mut core::ffi::c_void), 1).is_ok()
            }
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    #[cfg(windows)]
    fn create_and_assign_raw(raw_process_handle: *mut std::ffi::c_void) -> Option<Self> {
        use windows::Win32::Foundation::{CloseHandle, HANDLE};
        use windows::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
            SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JOB_OBJECT_LIMIT_BREAKAWAY_OK, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        };

        if raw_process_handle.is_null() {
            return None;
        }
        // SAFETY: 匿名未命名 Job Object，指针参数均为 None 或栈上结构体的精确大小只读引用；
        // 任一步骤失败立即 CloseHandle，不泄漏内核句柄。
        unsafe {
            let job = CreateJobObjectW(None, None).ok()?;
            if job.is_invalid() {
                return None;
            }
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags =
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK;
            let configured = SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            if configured.is_err() {
                let _ = CloseHandle(job);
                return None;
            }
            if AssignProcessToJobObject(job, HANDLE(raw_process_handle)).is_err() {
                let _ = CloseHandle(job);
                return None;
            }
            Some(Self {
                raw_handle: job.0 as isize,
            })
        }
    }
}

#[cfg(windows)]
impl Drop for ProcessJob {
    fn drop(&mut self) {
        use windows::Win32::Foundation::{CloseHandle, HANDLE};
        // SAFETY: raw_handle 在构造成功时写入一次，仅在 Drop 中关闭一次。
        unsafe {
            let _ = CloseHandle(HANDLE(self.raw_handle as *mut core::ffi::c_void));
        }
    }
}

/// 以这个 pid 为组号的进程组现在有没有进程。命令起来时自成一组（组号 = 它的 pid）。
#[cfg(unix)]
pub(super) fn process_group_exists(pid: u32) -> Option<bool> {
    let pid = libc::pid_t::try_from(pid).ok()?;
    // 发 0 号信号只查不发。EPERM 说明有这个组、只是不归我们管，也算在。
    // SAFETY: signal 0 只查询经过范围检查的进程组，不读写用户态指针。
    let alive = unsafe { libc::kill(-pid, 0) } == 0
        || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
    Some(alive)
}

#[cfg(not(unix))]
pub(super) fn process_group_exists(_pid: u32) -> Option<bool> {
    None
}

/// Signal the command and everything it started.
///
/// exec_command puts each command in its own process group whose id is the
/// command's pid, so the group is signalled first. A process that was not
/// started that way has no such group (the kernel does not hand out a pid
/// while a group with that id exists), and gets the signal alone. A child
/// that moved itself to another group or session on purpose is out of reach.
#[cfg(unix)]
pub(super) fn signal_process_tree(pid: u32, signal: &str) {
    let sig = match signal {
        "KILL" => libc::SIGKILL,
        "INT" => libc::SIGINT,
        _ => libc::SIGTERM,
    };
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return;
    };
    // SAFETY: pid 已转换为平台 pid_t；kill 只接收进程号和固定信号值。
    unsafe {
        if libc::kill(-pid, sig) != 0 {
            libc::kill(pid, sig);
        }
    }
}

/// 纯 Win32 API 进程树终止兜底（针对未绑定 `ProcessJob`、仅持有根 `pid` 的场景）。
///
/// 先对 `CreateToolhelp32Snapshot` 做广度优先后代收集（兼容 PID 回绕后“子 PID < 父 PID”），
/// 按“先孙后子最后根进程”顺序执行 `TerminateProcess`，完全消除对外部 `taskkill.exe` 的依赖。
#[cfg(windows)]
pub(super) fn signal_process_tree(pid: u32, _signal: &str) {
    use windows::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};

    let mut pairs = Vec::new();
    // SAFETY: Toolhelp32 快照使用标准大小初始化的栈上 PROCESSENTRY32W，读取后立即关闭快照句柄。
    unsafe {
        if let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
            if snapshot != INVALID_HANDLE_VALUE {
                let mut entry = PROCESSENTRY32W {
                    dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                    ..Default::default()
                };
                if Process32FirstW(snapshot, &mut entry).is_ok() {
                    loop {
                        pairs.push((entry.th32ProcessID, entry.th32ParentProcessID));
                        if Process32NextW(snapshot, &mut entry).is_err() {
                            break;
                        }
                    }
                }
                let _ = CloseHandle(snapshot);
            }
        }
    }

    let descendants = descendants_bfs(pid, &pairs);
    for target in descendants.into_iter().rev().chain(std::iter::once(pid)) {
        // SAFETY: OpenProcess 返回的有效句柄只用于终止该进程，并在此处立即关闭一次。
        unsafe {
            if let Ok(handle) = OpenProcess(PROCESS_TERMINATE, false, target) {
                if !handle.is_invalid() {
                    let _ = TerminateProcess(handle, 1);
                    let _ = CloseHandle(handle);
                }
            }
        }
    }
}

#[cfg(not(any(unix, windows)))]
pub(super) fn signal_process_tree(_pid: u32, _signal: &str) {}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn descendants_bfs(root_pid: u32, pairs: &[(u32, u32)]) -> Vec<u32> {
    let mut children_by_parent: HashMap<u32, Vec<u32>> = HashMap::new();
    for &(pid, ppid) in pairs {
        if pid != ppid {
            children_by_parent.entry(ppid).or_default().push(pid);
        }
    }
    let mut seen = HashSet::from([root_pid]);
    let mut queue = VecDeque::from([root_pid]);
    let mut ordered = Vec::new();
    while let Some(current) = queue.pop_front() {
        if let Some(children) = children_by_parent.get(&current) {
            for &child in children {
                if seen.insert(child) {
                    ordered.push(child);
                    queue.push_back(child);
                }
            }
        }
    }
    ordered
}

#[cfg(test)]
mod tests {
    use super::descendants_bfs;

    #[test]
    fn descendants_bfs_handles_pid_wraparound_and_cycles() {
        let pairs = vec![(18, 95), (95, 42000), (999, 1), (4, 5), (5, 4)];
        assert_eq!(descendants_bfs(42000, &pairs), vec![95, 18]);
    }

    #[cfg(windows)]
    fn pid_alive(pid: u32) -> bool {
        use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
        use windows::Win32::System::Threading::{
            OpenProcess, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION,
            PROCESS_SYNCHRONIZE,
        };
        unsafe {
            let Ok(handle) = OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                false,
                pid,
            ) else {
                return false;
            };
            if handle.is_invalid() {
                return false;
            }
            let alive = WaitForSingleObject(handle, 0) != WAIT_OBJECT_0;
            let _ = CloseHandle(handle);
            alive
        }
    }

    #[cfg(windows)]
    #[test]
    fn job_object_terminates_three_level_process_tree_and_reaps_on_drop() {
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};

        use super::ProcessJob;

        // 构造父 -> 子 -> 孙三层 powershell 进程树，并把三层 PID 落盘以便逐层核验回收。
        for reap_via_drop in [false, true] {
            let dir = tempfile::tempdir().expect("tempdir");
            let pid_file = dir.path().join("pids.txt");
            let script = format!(
                "$grand = Start-Process powershell -ArgumentList '-NoProfile','-Command','Start-Sleep -Seconds 60' -PassThru -WindowStyle Hidden; \
                 $child = Start-Process powershell -ArgumentList '-NoProfile','-Command','Start-Sleep -Seconds 60' -PassThru -WindowStyle Hidden; \
                 Set-Content -LiteralPath '{}' -Value \"$PID,$($child.Id),$($grand.Id)\"; \
                 Start-Sleep -Seconds 60",
                pid_file.display()
            );
            let mut root = Command::new("powershell")
                .args(["-NoProfile", "-Command", &script])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("spawn root powershell");
            let job = ProcessJob::attach_std_child(&root).expect("attach ProcessJob");

            let deadline = Instant::now() + Duration::from_secs(10);
            let pids: Vec<u32> = loop {
                if let Ok(raw) = std::fs::read_to_string(&pid_file) {
                    let parsed: Vec<u32> = raw
                        .trim()
                        .split(',')
                        .filter_map(|part| part.trim().parse::<u32>().ok())
                        .collect();
                    if parsed.len() == 3 {
                        break parsed;
                    }
                }
                assert!(Instant::now() < deadline, "等待三层子进程写入 PID 超时");
                std::thread::sleep(Duration::from_millis(50));
            };
            assert!(
                pids.iter().all(|&pid| pid_alive(pid)),
                "三层进程应在跑：{pids:?}"
            );

            if reap_via_drop {
                drop(job);
            } else {
                assert!(job.terminate(), "TerminateJobObject 应成功");
            }
            let _ = root.wait();

            let reap_deadline = Instant::now() + Duration::from_secs(5);
            while pids.iter().any(|&pid| pid_alive(pid)) && Instant::now() < reap_deadline {
                std::thread::sleep(Duration::from_millis(25));
            }
            assert!(
                pids.iter().all(|&pid| !pid_alive(pid)),
                "reap_via_drop={reap_via_drop} 时三层进程应全部被 JobObject 回收：{pids:?}"
            );
        }
    }
}
