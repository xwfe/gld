use std::collections::HashSet;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use crate::error::{AppError, AppResult};
use crate::platform::proc_parse::listening_inodes_for_port;

pub fn find_pid_listening_on_port(port: u16) -> AppResult<Option<u32>> {
    let mut inodes = HashSet::new();
    for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
        match fs::read_to_string(table) {
            Ok(content) => {
                for inode in listening_inodes_for_port(&content, port) {
                    inodes.insert(inode);
                }
            }
            // Android 10+ 应用沙箱或无 IPv6 容器可能无 `/proc/net/tcp*` 或无读取权限，按“无法探测到占用 PID”降级。
            Err(err)
                if matches!(
                    err.kind(),
                    ErrorKind::NotFound | ErrorKind::PermissionDenied
                ) =>
            {
                continue;
            }
            Err(err) => {
                return Err(AppError::Message(format!("read {table} failed: {err}")));
            }
        }
    }
    if inodes.is_empty() {
        return Ok(None);
    }
    pid_for_socket_inodes(&inodes)
}

fn pid_for_socket_inodes(inodes: &HashSet<String>) -> AppResult<Option<u32>> {
    let proc = Path::new("/proc");
    let entries = match fs::read_dir(proc) {
        Ok(entries) => entries,
        Err(err)
            if matches!(
                err.kind(),
                ErrorKind::NotFound | ErrorKind::PermissionDenied
            ) =>
        {
            return Ok(None);
        }
        Err(err) => return Err(AppError::Message(format!("read /proc failed: {err}"))),
    };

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
        let fd_dir = entry.path().join("fd");
        let Ok(fds) = fs::read_dir(fd_dir) else {
            continue;
        };
        for fd in fds.flatten() {
            let Ok(link) = fs::read_link(fd.path()) else {
                continue;
            };
            let link_str = link.to_string_lossy();
            if let Some(link_inode) = link_str
                .strip_prefix("socket:[")
                .and_then(|rest| rest.strip_suffix(']'))
            {
                if inodes.contains(link_inode) {
                    return Ok(Some(pid));
                }
            }
        }
    }
    Ok(None)
}
