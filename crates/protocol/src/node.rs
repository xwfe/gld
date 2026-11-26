//! 配对节点的授权协议独立于 MCP 传输版本；旧节点不能把缺少权限字段解释成全权。
use serde::{Deserialize, Serialize};

use crate::generation::{WireCredentialKind, WireMcpSubject};

pub const VERSION: u32 = 1;
pub const VERSION_HEADER: &str = "x-gld-node-protocol";
pub const CAPABILITY: &str = "gld.node";
pub const READ_FILE: &str = "read_file";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    pub version: u32,
    pub projects: Vec<Project>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    pub id: String,
    pub name: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadFileAuthority {
    pub version: u32,
    pub grant_id: String,
    pub subject: WireMcpSubject,
    pub credential_kind: WireCredentialKind,
    pub workspace: String,
    pub permission: Permission,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    ReadFile,
}
