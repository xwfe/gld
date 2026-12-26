use std::path::{Path, PathBuf};

/// 从当前进程 `PATH` 解析可执行文件（统一收口到 `gld_runtime::exec::resolve_system_program`）。
pub fn resolve_from_path(name: &str) -> Option<PathBuf> {
    gld_runtime::exec::resolve_system_program(name, Path::new("."), None)
}

pub fn append_if_exists(paths: &mut Vec<PathBuf>, candidate: impl AsRef<Path>) {
    let candidate = candidate.as_ref();
    if candidate.is_file() && !paths.iter().any(|existing| existing == candidate) {
        paths.push(candidate.to_path_buf());
    }
}
