use std::fs;
use std::path::Path;

use crate::error::{AppError, AppResult};
use crate::platform::proc_parse::{descendants_bfs, parse_proc_stat, parse_proc_stat_ids};

pub fn is_process_alive(pid: u32) -> bool {
    let proc_dir = Path::new("/proc").join(pid.to_string());
    if let Ok(stat) = fs::read_to_string(proc_dir.join("stat")) {
        if let Some((state, _)) = parse_proc_stat(&stat) {
            return !matches!(state, 'Z' | 'X');
        }
        return true;
    }
    if proc_dir.is_dir() {
        return true;
    }
    // `hidepid=2` 或 Android 应用沙箱下 `/proc/<pid>` 可能不可见，回退到 POSIX signal 0 探活。
    let Ok(raw_pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    let rc = unsafe { libc::kill(raw_pid, 0) };
    rc == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

pub fn process_image_path(pid: u32) -> AppResult<Option<String>> {
    let exe = Path::new("/proc").join(pid.to_string()).join("exe");
    match fs::read_link(exe) {
        Ok(path) => Ok(Some(path.to_string_lossy().into_owned())),
        Err(_) => Ok(None),
    }
}

pub fn process_lineage(pid: u32) -> AppResult<Vec<u32>> {
    let mut lineage = Vec::new();
    let mut visited = std::collections::HashSet::new();
    let mut current = pid;
    for _ in 0..64 {
        if current == 0 || !visited.insert(current) {
            break;
        }
        lineage.push(current);
        if current <= 1 {
            break;
        }
        let stat_path = Path::new("/proc").join(current.to_string()).join("stat");
        let Ok(stat) = fs::read_to_string(stat_path) else {
            break;
        };
        let Some((_, ppid, pgrp)) = parse_proc_stat_ids(&stat) else {
            break;
        };
        if pgrp > 1 && !lineage.contains(&pgrp) {
            lineage.push(pgrp);
        }
        if ppid == 0 || ppid == current {
            break;
        }
        current = ppid;
    }
    Ok(lineage)
}

pub fn terminate_process_tree(root_pid: u32) -> AppResult<()> {
    let children = collect_child_pids(root_pid);
    for pid in children.iter().copied().rev() {
        let _ = signal_pid(pid, libc::SIGTERM);
    }
    signal_pid(root_pid, libc::SIGTERM)?;
    std::thread::sleep(std::time::Duration::from_millis(200));
    for pid in &children {
        if is_process_alive(*pid) {
            let _ = signal_pid(*pid, libc::SIGKILL);
        }
    }
    if is_process_alive(root_pid) {
        signal_pid(root_pid, libc::SIGKILL)?;
    }
    Ok(())
}

/// 枚举 `/proc` 收集全部后代进程；忽略遍历途中已退出（ENOENT）或无权读取（EACCES / Android SELinux）的进程。
fn collect_child_pids(root_pid: u32) -> Vec<u32> {
    let Ok(entries) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut pairs = Vec::new();
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(pid_str) = file_name.to_str() else {
            continue;
        };
        if !pid_str.chars().all(|ch| ch.is_ascii_digit()) {
            continue;
        }
        let Ok(pid) = pid_str.parse::<u32>() else {
            continue;
        };
        let Ok(stat) = fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        let Some((_, parent)) = parse_proc_stat(&stat) else {
            continue;
        };
        pairs.push((pid, parent));
    }
    descendants_bfs(root_pid, &pairs)
}

fn signal_pid(pid: u32, signal: i32) -> AppResult<()> {
    let Ok(raw_pid) = libc::pid_t::try_from(pid) else {
        return Ok(());
    };
    let result = unsafe { libc::kill(raw_pid, signal) };
    if result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
        return Ok(());
    }
    Err(AppError::Message(format!(
        "kill({pid}, {signal}) failed: {}",
        std::io::Error::last_os_error()
    )))
}
