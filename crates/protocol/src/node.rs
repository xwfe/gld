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
/// 只有同时支持按 grant 回收的两端才交换含测试会话的目录；文件协议 2 保持兼容。
pub const PROJECT_TESTS: &str = "gld.node.project-tests";
pub const PROJECT_TESTS_VERSION: u32 = 1;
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
    pub access: ProjectAccess,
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
    ExecCommand,
    ReadOutput,
    KillSession,
}

impl Permission {
    pub fn for_tool(name: &str) -> Option<Self> {
        match name {
            READ_FILE => Some(Self::ReadFile),
            PATCH_CHECK => Some(Self::PatchCheck),
            APPLY_PATCH => Some(Self::ApplyPatch),
            "exec_command" => Some(Self::ExecCommand),
            "read_output" => Some(Self::ReadOutput),
            "kill_session" => Some(Self::KillSession),
            _ => None,
        }
    }
    pub fn requires_write(self) -> bool {
        self != Self::ReadFile
    }
    pub fn requires_tests(self) -> bool {
        matches!(
            self,
            Self::ExecCommand | Self::ReadOutput | Self::KillSession
        )
    }
}

/// 补丁预检与测试权限独立；两个目录取交集不能简单按档位排序。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProjectAccess {
    ReadOnly,
    ApplyOnly,
    FileWrite,
    ApplyOnlyTests,
    FileWriteTests,
}

impl ProjectAccess {
    pub fn permits_tests(self) -> bool {
        matches!(self, Self::ApplyOnlyTests | Self::FileWriteTests)
    }
    pub fn with_tests(self, enabled: bool) -> Self {
        match self {
            Self::ReadOnly => Self::ReadOnly,
            Self::ApplyOnly | Self::ApplyOnlyTests if enabled => Self::ApplyOnlyTests,
            Self::ApplyOnly | Self::ApplyOnlyTests => Self::ApplyOnly,
            _ if enabled => Self::FileWriteTests,
            _ => Self::FileWrite,
        }
    }
    pub fn intersection(self, other: Self) -> Self {
        let files = match (self.with_tests(false), other.with_tests(false)) {
            (Self::ReadOnly, _) | (_, Self::ReadOnly) => Self::ReadOnly,
            (Self::ApplyOnly, _) | (_, Self::ApplyOnly) => Self::ApplyOnly,
            _ => Self::FileWrite,
        };
        files.with_tests(self.permits_tests() && other.permits_tests())
    }
    pub fn profile(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::ApplyOnly => "apply-only",
            Self::FileWrite => "file-write",
            Self::ApplyOnlyTests => "apply-only-tests",
            Self::FileWriteTests => "file-write-tests",
        }
    }
    pub fn from_catalog_profile(profile: &str) -> Self {
        match profile {
            "file-write" => Self::FileWrite,
            "apply-only" => Self::ApplyOnly,
            "apply-only-tests" => Self::ApplyOnlyTests,
            "file-write-tests" => Self::FileWriteTests,
            _ => Self::ReadOnly,
        }
    }
    pub fn tools(self) -> &'static [&'static str] {
        match self {
            Self::ReadOnly => &[READ_FILE],
            Self::ApplyOnly => &[READ_FILE, APPLY_PATCH],
            Self::FileWrite => &[READ_FILE, PATCH_CHECK, APPLY_PATCH],
            Self::ApplyOnlyTests => &[
                READ_FILE,
                APPLY_PATCH,
                "exec_command",
                "read_output",
                "kill_session",
            ],
            Self::FileWriteTests => &[
                READ_FILE,
                PATCH_CHECK,
                APPLY_PATCH,
                "exec_command",
                "read_output",
                "kill_session",
            ],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn project_profiles_intersect_exactly_the_advertised_tools() {
        use ProjectAccess::*;
        let profiles = [
            ReadOnly,
            ApplyOnly,
            FileWrite,
            ApplyOnlyTests,
            FileWriteTests,
        ];
        for left in profiles {
            assert_eq!(ProjectAccess::from_catalog_profile(left.profile()), left);
            for right in profiles {
                let expected: Vec<_> = left
                    .tools()
                    .iter()
                    .copied()
                    .filter(|t| right.tools().contains(t))
                    .collect();
                assert_eq!(left.intersection(right).tools(), expected);
            }
        }
    }

    #[test]
    fn catalog_names_are_bounded_in_bytes() {
        assert!(valid_project_name(&"x".repeat(256)));
        for invalid in [" ".into(), "a\nb".into(), "x".repeat(257), "长".repeat(90)] {
            assert!(!valid_project_name(&invalid));
        }
    }
}
