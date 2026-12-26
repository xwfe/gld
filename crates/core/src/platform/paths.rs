use std::path::{Path, PathBuf};

/// 从当前进程 `PATH` 解析可执行文件（统一复用 `which`，兼容 Windows `PATHEXT` 与 Unix 可执行权限位）。
pub fn resolve_from_path(name: &str) -> Option<PathBuf> {
    which::which(name).ok()
}

pub fn append_if_exists(paths: &mut Vec<PathBuf>, candidate: impl AsRef<Path>) {
    let candidate = candidate.as_ref();
    if candidate.is_file() && !paths.iter().any(|existing| existing == candidate) {
        paths.push(candidate.to_path_buf());
    }
}
