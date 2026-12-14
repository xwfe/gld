use gld_policy::{CallerIdentity, GrantStatus};

use crate::auth::{AccessReader, AccessRecord, AuthContext};
use crate::conversation::{DirectoryEntry, DirectoryKind, ScopeView};

use super::{visible_for, Hub, Member};

struct ConversationScope<'a> {
    access: Option<&'a AccessReader>,
    grant_id: Option<&'a str>,
    directory: Vec<DirectoryEntry>,
}

impl ScopeView for ConversationScope<'_> {
    fn grant_active(&self) -> bool {
        self.access
            .zip(self.grant_id)
            .and_then(|(access, grant_id)| {
                let current = access.snapshot().ok()?;
                Some(current.by_grant_id(grant_id)?.grant.status == GrantStatus::Active)
            })
            .unwrap_or(false)
    }

    fn visible(&self, workspace_id: &str) -> bool {
        self.directory.iter().any(|entry| entry.id == workspace_id)
    }

    fn directory(&self) -> Vec<DirectoryEntry> {
        self.directory.clone()
    }
}

impl Hub {
    pub fn with_conversation_access(mut self, access: AccessReader) -> Self {
        self.conversation_access = Some(access);
        self
    }

    pub fn conversation_scope<'a>(&'a self, auth: &'a AuthContext) -> impl ScopeView + 'a {
        let access = self.conversation_access.as_ref();
        let directory = access
            .and_then(|access| current_authority(access, auth))
            .and_then(|current| {
                let (members, _) = self.snapshot().ok()?;
                let request_members = visible_for(members, auth, &self.tool_profile);
                Some(
                    visible_for(request_members, &current, &self.tool_profile)
                        .into_iter()
                        .map(directory_entry)
                        .collect(),
                )
            })
            .unwrap_or_default();
        ConversationScope {
            access,
            grant_id: auth.id().grant_id(),
            directory,
        }
    }
}

fn current_authority(access: &AccessReader, auth: &AuthContext) -> Option<AuthContext> {
    let CallerIdentity::McpClient { grant_id, subject } = auth.identity() else {
        return None;
    };
    let current = access.snapshot().ok()?;
    let AccessRecord { grant, .. } = current.by_grant_id(grant_id)?;
    AuthContext::verified_mcp(
        auth.scope(),
        grant.clone(),
        auth.credential_kind()?,
        subject.clone(),
    )
    .ok()
}

fn directory_entry(member: Member) -> DirectoryEntry {
    let kind = match member {
        Member::Local(_) => DirectoryKind::Local,
        Member::Remote(_) => DirectoryKind::Remote,
        Member::Native(_) => DirectoryKind::Node,
    };
    DirectoryEntry {
        id: member.id().into(),
        name: member.name().into(),
        kind,
    }
}
