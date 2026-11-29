use serde_json::{json, Value};
use sha2::{Digest, Sha256};

#[derive(Clone)]
pub struct NativeMember {
    pub id: String,
    pub name: String,
    pub machine_id: String,
    pub remote_workspace_id: String,
    pub online: bool,
    pub revoked: bool,
    pub tool_profile: String,
}

use gld_protocol::node::FileAccess;

impl NativeMember {
    pub fn file_access(&self) -> FileAccess {
        FileAccess::from_catalog_profile(&self.tool_profile)
    }
    pub fn limit_files(&mut self, ceiling: FileAccess) {
        self.tool_profile = self.file_access().min(ceiling).profile().into();
    }
    pub fn read_only(&self) -> bool {
        self.file_access() == FileAccess::ReadOnly
    }

    pub fn listed(&self) -> Value {
        json!({
            "id": self.id, "name": self.name, "kind": "node",
            "machine_id": self.machine_id, "online": self.online, "revoked": self.revoked,
            "tool_profile": self.tool_profile,
            "read_only": self.read_only(),
            "commands": false,
            "tools": self.file_access().tools(),
        })
    }
}

/// Hub 项目范围绑定机器与项目的稳定 ID，不绑定显示名或连接代次。
pub fn workspace_handle(machine_id: &str, workspace_id: &str) -> String {
    let encoded = serde_json::to_vec(&(machine_id, workspace_id)).expect("string pair");
    let digest = format!("{:x}", Sha256::digest(encoded));
    format!("n_{}", &digest[..32])
}
