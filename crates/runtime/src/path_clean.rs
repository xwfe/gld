//! 跨平台路径展示与 Windows `\\?\` 扩展前缀还原。
//!
//! Windows 上 `std::fs::canonicalize` 会统一加上 `\\?\C:\...` 或 `\\?\UNC\server\share\...`
//! 前缀；内部做路径边界 `starts_with` 比对时保留原 `PathBuf` 一致性最好，但把路径交给外部程序
//! （`cmd.exe`、PowerShell、计划任务、`frpc` 镜像路径比对）或回包展示字段（`root_display`）时，
//! 很多工具不认 `\\?\`，而简单 `strip_prefix(r"\\?\")` 又会把 `\\?\UNC\host\share` 截成错误的相对路径
//! `UNC\host\share`。这里统一收敛成一处纯函数，四端单测都会跑。

use std::borrow::Cow;
use std::path::{Path, PathBuf};

/// 去掉标准盘符与 UNC 共享上的 Windows `\\?\` 前缀，其余设备命名空间（如 `\\?\Volume{...}`）与
/// Unix 路径原样保留。
pub fn strip_windows_verbatim(raw: &str) -> Cow<'_, str> {
    let Some(rest) = raw.strip_prefix(r"\\?\") else {
        return Cow::Borrowed(raw);
    };

    // `\\?\UNC\server\share\...` -> `\\server\share\...`
    if rest.len() >= 4
        && rest[..3].eq_ignore_ascii_case("UNC")
        && matches!(rest.as_bytes()[3], b'\\' | b'/')
    {
        let tail = &rest[4..];
        if !tail.is_empty() {
            return Cow::Owned(format!(r"\\{tail}"));
        }
    }

    // `\\?\C:\...` 或 `\\?\C:` -> `C:\...` / `C:`
    let bytes = rest.as_bytes();
    if bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes.len() == 2 || matches!(bytes[2], b'\\' | b'/'))
    {
        return Cow::Borrowed(rest);
    }

    Cow::Borrowed(raw)
}

/// 将 `Path` 转为对外展示或传给外部命令使用的普通路径字符串。
pub fn display_plain_path(path: &Path) -> String {
    let lossy = path.to_string_lossy();
    strip_windows_verbatim(&lossy).into_owned()
}

/// 将 `Path` 转为去掉 `\\?\` 后的 `PathBuf`。
pub fn plain_path_buf(path: &Path) -> PathBuf {
    let lossy = path.to_string_lossy();
    match strip_windows_verbatim(&lossy) {
        Cow::Borrowed(same) if same.len() == lossy.len() => path.to_path_buf(),
        cleaned => PathBuf::from(cleaned.into_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_drive_and_unc_verbatim_prefixes_safely() {
        assert_eq!(
            strip_windows_verbatim(r"\\?\C:\Users\you\code\gld"),
            r"C:\Users\you\code\gld"
        );
        assert_eq!(strip_windows_verbatim(r"\\?\d:"), r"d:");
        assert_eq!(
            strip_windows_verbatim(r"\\?\UNC\fileserver\team\run & build.cmd"),
            r"\\fileserver\team\run & build.cmd"
        );
        assert_eq!(
            strip_windows_verbatim(r"\\?\unc\host\share"),
            r"\\host\share"
        );
        // 设备命名空间与非完整前缀不能误裁成坏路径。
        assert_eq!(
            strip_windows_verbatim(r"\\?\Volume{b75e2c83-0000-0000-0000-602f00000000}\data"),
            r"\\?\Volume{b75e2c83-0000-0000-0000-602f00000000}\data"
        );
        assert_eq!(
            strip_windows_verbatim(r"\\?\GLOBALROOT\Device\HarddiskVolume1"),
            r"\\?\GLOBALROOT\Device\HarddiskVolume1"
        );
        assert_eq!(
            strip_windows_verbatim("/usr/local/bin/gld"),
            "/usr/local/bin/gld"
        );
    }

    #[test]
    fn plain_path_buf_round_trips_posix_and_verbatim_paths() {
        assert_eq!(
            plain_path_buf(Path::new(r"\\?\C:\workspace\demo")),
            PathBuf::from(r"C:\workspace\demo")
        );
        assert_eq!(
            display_plain_path(Path::new(r"\\?\UNC\srv\repo\tool.exe")),
            r"\\srv\repo\tool.exe"
        );
        assert_eq!(
            plain_path_buf(Path::new("/tmp/workspace")),
            PathBuf::from("/tmp/workspace")
        );
    }
}
