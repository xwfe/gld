//! 操作系统相关原语：端口占用查询、进程存活 / 终止、可执行文件查找。
//!
//! Windows 走 `windows-rs`，macOS / Linux（含 Android）各有独立实现。上层代码只通过
//! [`platform()`] 拿到当前平台的实现，不直接依赖任何平台模块。

use std::path::{Path, PathBuf};

use crate::error::AppResult;

#[allow(dead_code)]
pub trait Platform: Send + Sync {
    fn os_name(&self) -> &'static str;

    fn find_pid_listening_on_port(&self, port: u16) -> AppResult<Option<u32>>;

    /// Best-effort reclaim of a TCP listener on the given port. Windows uses
    /// `SetTcpEntry`; other platforms return `Ok(false)`.
    fn reclaim_listening_port(&self, port: u16) -> AppResult<bool> {
        let _ = port;
        Ok(false)
    }

    fn process_image_path(&self, pid: u32) -> AppResult<Option<String>>;

    fn is_process_alive(&self, pid: u32) -> bool;

    /// 返回 `pid` 自身的祖先链（含 `pid` 本身，Unix 下同时纳入各层的进程组 ID `pgid`），供判断调用方是否派生自本实例的 AI 子进程。
    fn process_lineage(&self, pid: u32) -> AppResult<Vec<u32>> {
        Ok(vec![pid])
    }

    fn terminate_process_tree(&self, pid: u32) -> AppResult<()>;

    /// 清理由应用管理的同一路径进程；默认平台不做处理。
    fn terminate_processes_by_image_path(&self, _image_path: &Path) -> AppResult<usize> {
        Ok(0)
    }

    fn resolve_executable(&self, name: &str) -> Option<PathBuf>;

    fn cloudflared_candidates(&self) -> Vec<PathBuf>;

    fn frpc_candidates(&self) -> Vec<PathBuf>;
}

#[cfg(any(target_os = "linux", target_os = "android"))]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(any(target_os = "linux", target_os = "android", target_os = "macos", test))]
mod proc_parse;
#[cfg(target_os = "windows")]
pub(crate) mod windows;

mod paths;

#[cfg(any(target_os = "linux", target_os = "android"))]
pub use linux::LinuxPlatform;
#[cfg(target_os = "macos")]
pub use macos::MacPlatform;
#[cfg(target_os = "windows")]
pub use windows::WindowsPlatform;

/// 之后起的子进程不再继承本进程的标准输入 / 输出 / 错误句柄。只有 Windows 要做，别的平台是空操作。
///
/// Windows 上 Rust 的 `Command` 会把父进程里**所有**可继承的句柄交给子进程
/// （rust-lang/rust#38227），不只是给它指定的那三个。`gld daemon start` 的输出被管道接着时
/// （脚本里 `$(gld ls)`、测试的 `Command::output()`），拉起的后台守护进程就把管道的写端也拿走了：
/// 它不退，管道就不关，调用方永远等不到 EOF。2026-09-25 第一次在 Windows CI 上真跑时卡满了
/// 20 分钟。给子进程显式指定的 stdio 不受影响：Rust 会另外复制一份可继承的句柄给它。
pub fn stop_std_handles_being_inherited() {
    #[cfg(target_os = "windows")]
    windows::process::stop_std_handles_being_inherited();
}

/// 从已连接的本机 Unix domain socket 文件描述符向内核查询对端客户端 PID。
#[cfg(unix)]
pub fn unix_socket_peer_pid(raw_fd: std::os::fd::RawFd) -> Option<u32> {
    #[cfg(target_os = "macos")]
    {
        const SOL_LOCAL: libc::c_int = 0;
        const LOCAL_PEERPID: libc::c_int = 0x002;
        let mut pid: libc::pid_t = 0;
        let mut len = std::mem::size_of::<libc::pid_t>() as libc::socklen_t;
        let rc = unsafe {
            libc::getsockopt(
                raw_fd,
                SOL_LOCAL,
                LOCAL_PEERPID,
                (&mut pid as *mut libc::pid_t).cast(),
                &mut len,
            )
        };
        (rc == 0 && pid > 0).then_some(pid as u32)
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        let rc = unsafe {
            libc::getsockopt(
                raw_fd,
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&mut cred as *mut libc::ucred).cast(),
                &mut len,
            )
        };
        (rc == 0 && cred.pid > 0).then_some(cred.pid as u32)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "android")))]
    {
        let _ = raw_fd;
        None
    }
}

/// 从已连接的 Windows 命名管道服务端句柄向内核查询对端客户端 PID。
#[cfg(windows)]
pub fn named_pipe_peer_pid(raw_handle: *mut std::ffi::c_void) -> Option<u32> {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Pipes::GetNamedPipeClientProcessId;

    if raw_handle.is_null() {
        return None;
    }
    let mut pid = 0u32;
    let ok = unsafe { GetNamedPipeClientProcessId(HANDLE(raw_handle), &mut pid) };
    (ok.is_ok() && pid > 0).then_some(pid)
}

static PLATFORM: std::sync::OnceLock<Box<dyn Platform>> = std::sync::OnceLock::new();

pub fn platform() -> &'static dyn Platform {
    PLATFORM.get_or_init(create_platform).as_ref()
}

fn create_platform() -> Box<dyn Platform> {
    #[cfg(target_os = "windows")]
    {
        Box::new(WindowsPlatform)
    }
    #[cfg(target_os = "macos")]
    {
        Box::new(MacPlatform)
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        Box::new(LinuxPlatform)
    }
    #[cfg(not(any(
        target_os = "windows",
        target_os = "macos",
        target_os = "linux",
        target_os = "android"
    )))]
    {
        struct Unsupported;
        impl Platform for Unsupported {
            fn os_name(&self) -> &'static str {
                "unsupported"
            }
            fn find_pid_listening_on_port(&self, _port: u16) -> AppResult<Option<u32>> {
                Ok(None)
            }
            fn process_image_path(&self, _pid: u32) -> AppResult<Option<String>> {
                Ok(None)
            }
            fn is_process_alive(&self, _pid: u32) -> bool {
                false
            }
            fn terminate_process_tree(&self, _pid: u32) -> AppResult<()> {
                Ok(())
            }
            fn resolve_executable(&self, name: &str) -> Option<PathBuf> {
                paths::resolve_from_path(name)
            }
            fn cloudflared_candidates(&self) -> Vec<PathBuf> {
                paths::resolve_from_path("cloudflared")
                    .into_iter()
                    .collect()
            }
            fn frpc_candidates(&self) -> Vec<PathBuf> {
                paths::resolve_from_path("frpc").into_iter().collect()
            }
        }
        Box::new(Unsupported)
    }
}
