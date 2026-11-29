//! 配对节点的授权协议独立于 MCP 传输版本；旧节点不能把缺少权限字段解释成全权。
use serde::{Deserialize, Serialize};

use crate::generation::{WireCredentialKind, WireMcpSubject};

pub const VERSION: u32 = 2;
pub const VERSION_HEADER: &str = "x-gld-node-protocol";
pub const CAPABILITY: &str = "gld.node";
pub const PATCH_CHECK: &str = "patch_check";
pub const APPLY_PATCH: &str = "apply_patch";
/// 独立协商管理 RPC；文件协议 2 不因为对方没有会话回收能力而获得命令权限。
pub const SESSION_CONTROL: &str = "gld.node.session-control";
pub const SESSION_CONTROL_VERSION: u32 = 1;
pub const SESSION_GRANTS: &str = "gld/sessionGrants";
pub const REVOKE_SESSIONS: &str = "gld/revokeGrantSessions";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionRevocation {
    pub grant_id: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionInventory {
    pub grants: std::collections::BTreeSet<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoppedSessions {
    pub stopped: usize,
}

pub const READ_FILE: &str = "read_file";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    pub version: u32,
    pub projects: Vec<Project>,
}

/// 本机显示名可更宽松，线上目录两端共用相同字节数与控制字符限制。
pub fn valid_project_name(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= 256 && !name.chars().any(char::is_control)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub access: FileAccess,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileAuthority {
    pub version: u32,
    pub grant_id: String,
    pub subject: WireMcpSubject,
    pub credential_kind: WireCredentialKind,
    pub workspace: String,
    pub permission: Permission,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    ReadFile,
    PatchCheck,
    ApplyPatch,
}

impl Permission {
    pub fn for_tool(name: &str) -> Option<Self> {
        match name {
            READ_FILE => Some(Self::ReadFile),
            PATCH_CHECK => Some(Self::PatchCheck),
            APPLY_PATCH => Some(Self::ApplyPatch),
            _ => None,
        }
    }
    pub fn requires_write(self) -> bool {
        self != Self::ReadFile
    }
}

/// core 工具档有 apply_patch 而没有 patch_check，不能只用一个 writable 位代表整张工具表。顺序按工具集合包含关系排列，取较小值即为交集。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FileAccess {
    ReadOnly,
    ApplyOnly,
    FileWrite,
}

impl FileAccess {
    pub fn profile(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::ApplyOnly => "apply-only",
            Self::FileWrite => "file-write",
        }
    }
    pub fn from_catalog_profile(profile: &str) -> Self {
        match profile {
            "file-write" => Self::FileWrite,
            "apply-only" => Self::ApplyOnly,
            _ => Self::ReadOnly,
        }
    }
    pub fn tools(self) -> &'static [&'static str] {
        match self {
            Self::ReadOnly => &[READ_FILE],
            Self::ApplyOnly => &[READ_FILE, APPLY_PATCH],
            Self::FileWrite => &[READ_FILE, PATCH_CHECK, APPLY_PATCH],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_names_are_bounded_in_bytes() {
        assert!(valid_project_name(&"x".repeat(256)));
        for invalid in [" ".into(), "a\nb".into(), "x".repeat(257), "长".repeat(90)] {
            assert!(!valid_project_name(&invalid));
        }
    }
}
