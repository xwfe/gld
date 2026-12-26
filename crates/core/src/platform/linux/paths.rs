use std::path::PathBuf;

use crate::platform::paths::{append_if_exists, resolve_from_path};

pub fn cloudflared_candidates() -> Vec<PathBuf> {
    tool_candidates("cloudflared")
}

pub fn frpc_candidates() -> Vec<PathBuf> {
    tool_candidates("frpc")
}

fn tool_candidates(binary: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(found) = resolve_from_path(binary) {
        paths.push(found);
    }
    if let Some(prefix) = std::env::var_os("PREFIX") {
        append_if_exists(&mut paths, PathBuf::from(prefix).join("bin").join(binary));
    }
    append_if_exists(&mut paths, PathBuf::from("/usr/local/bin").join(binary));
    append_if_exists(&mut paths, PathBuf::from("/usr/bin").join(binary));
    append_if_exists(
        &mut paths,
        PathBuf::from("/data/data/com.termux/files/usr/bin").join(binary),
    );
    if let Some(home) = dirs::home_dir() {
        append_if_exists(&mut paths, home.join(".local/bin").join(binary));
    }
    paths
}
