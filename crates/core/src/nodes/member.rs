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

impl NativeMember {
    pub fn read_only(&self) -> bool {
        !matches!(self.tool_profile.as_str(), "file-write" | "commands")
    }

    pub fn listed(&self) -> Value {
        json!({
            "id": self.id, "name": self.name, "kind": "node",
            "machine_id": self.machine_id, "online": self.online, "revoked": self.revoked,
            "tool_profile": self.tool_profile,
            "read_only": self.read_only(),
            "commands": self.tool_profile == "commands",
            "tools": [gld_protocol::node::READ_FILE],
        })
    }
}

/// Hub 项目范围绑定机器与项目的稳定 ID，不绑定显示名或连接代次。
pub fn workspace_handle(machine_id: &str, workspace_id: &str) -> String {
    let encoded = serde_json::to_vec(&(machine_id, workspace_id)).expect("string pair");
    let digest = format!("{:x}", Sha256::digest(encoded));
    format!("n_{}", &digest[..32])
}
