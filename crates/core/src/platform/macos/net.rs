use std::mem;
use std::process::Command;

use crate::error::{AppError, AppResult};

/// XNU `<sys/proc_info.h>` 中的 `struct proc_bsdshortinfo`（共 64 字节，对应 `PROC_PIDT_SHORTBSDINFO = 13`）。
///
/// 注意：历史代码误将 `PROC_PIDTBSDINFO = 3` 的大结构体与 flavor `13` 混用，且 `MAXCOMLEN` 多算了 1 字节，
/// 导致 `parent_pid` 实际读到的是 `pbsi_comm` 进程名前 4 个字节，macOS 进程树查询长期失灵。
#[repr(C)]
struct ProcBsdShortInfo {
    pbsi_pid: u32,
    pbsi_ppid: u32,
    pbsi_pgid: u32,
    pbsi_status: u32,
    pbsi_comm: [i8; 16],
    pbsi_flags: u32,
    pbsi_uid: u32,
    pbsi_gid: u32,
    pbsi_ruid: u32,
    pbsi_rgid: u32,
    pbsi_svuid: u32,
    pbsi_svgid: u32,
    pbsi_rfu: u32,
}

const PROC_PIDT_SHORTBSDINFO: i32 = 13;

#[link(name = "proc")]
extern "C" {
    fn proc_listallpids(buffer: *mut libc::c_void, buffersize: i32) -> i32;
    fn proc_pidinfo(
        pid: libc::c_int,
        flavor: i32,
        arg: u64,
        buffer: *mut libc::c_void,
        buffersize: i32,
    ) -> i32;
}

pub fn find_pid_listening_on_port(port: u16) -> AppResult<Option<u32>> {
    let output = Command::new("lsof")
        .args(["-nP", &format!("-iTCP:{port}"), "-sTCP:LISTEN", "-t"])
        .output()
        .map_err(|err| AppError::Message(format!("lsof failed: {err}")))?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let first_line = stdout.lines().next().unwrap_or("").trim();
    if first_line.is_empty() {
        return Ok(None);
    }

    let pid = first_line
        .parse::<u32>()
        .map_err(|err| AppError::Message(format!("invalid lsof pid output: {err}")))?;
    Ok(Some(pid))
}

pub fn parent_pid(pid: u32) -> AppResult<Option<u32>> {
    Ok(parent_and_pgid(pid)?.map(|(ppid, _)| ppid))
}

pub fn parent_and_pgid(pid: u32) -> AppResult<Option<(u32, u32)>> {
    let mut info = mem::MaybeUninit::<ProcBsdShortInfo>::uninit();
    let expected = mem::size_of::<ProcBsdShortInfo>() as i32;
    let size = unsafe {
        proc_pidinfo(
            pid as i32,
            PROC_PIDT_SHORTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            expected,
        )
    };
    if size < expected {
        return Ok(None);
    }
    let info = unsafe { info.assume_init() };
    Ok(Some((info.pbsi_ppid, info.pbsi_pgid)))
}

pub fn all_pids() -> AppResult<Vec<i32>> {
    let mut buffer = vec![0u8; 32 * 1024];
    let count = unsafe { proc_listallpids(buffer.as_mut_ptr().cast(), buffer.len() as i32) };
    if count <= 0 {
        return Err(AppError::Message("proc_listallpids failed".into()));
    }
    let capacity = buffer.len() / mem::size_of::<i32>();
    let pid_count = (count as usize).min(capacity);
    let pids = unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<i32>(), pid_count) };
    Ok(pids.iter().copied().filter(|pid| *pid > 0).collect())
}
