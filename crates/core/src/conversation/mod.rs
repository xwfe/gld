use std::fmt::{self, Write as _};
use std::io;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

mod context;
mod entry;
mod store;
#[cfg(test)]
mod tests;

pub use context::{context, Context, DEFAULT_BUDGET_CHARS};
pub use entry::{Entry, NewEntry, Ref, RefKind, Role};
pub use store::append;
pub(crate) use store::purge_for_grant;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ConversationKey {
    pub channel: String,
    pub account_id: String,
    pub conversation_id: String,
}

impl ConversationKey {
    fn hash(&self) -> Result<String, ConversationError> {
        let mut canonical = String::new();
        for part in [&self.channel, &self.account_id, &self.conversation_id] {
            if part.is_empty() || part.len() > 256 {
                return Err(ConversationError::InvalidKey);
            }
            write!(canonical, "{}:{part}", part.len()).expect("formatting a String cannot fail");
        }
        Ok(format!("{:x}", Sha256::digest(canonical.as_bytes())))
    }
}

pub trait ScopeView {
    fn grant_active(&self) -> bool;
    fn visible(&self, workspace_id: &str) -> bool;
    fn directory(&self) -> Vec<DirectoryEntry>;
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct DirectoryEntry {
    pub id: String,
    pub name: String,
    pub kind: DirectoryKind,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DirectoryKind {
    Local,
    Remote,
    Node,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Appended {
    pub duplicate: bool,
}

#[derive(Debug)]
pub enum ConversationError {
    InvalidKey,
    KeyMismatch,
    CallerUnsupported,
    GrantInactive,
    ProjectNotVisible,
    InvalidEntry,
    EntryConflict,
    InvalidFile,
    Storage(io::Error),
}

impl ConversationError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidKey => "CONVERSATION_INVALID_KEY",
            Self::KeyMismatch => "CONVERSATION_KEY_MISMATCH",
            Self::CallerUnsupported => "CONVERSATION_CALLER_UNSUPPORTED",
            Self::GrantInactive => "CONVERSATION_GRANT_INACTIVE",
            Self::ProjectNotVisible => "CONVERSATION_PROJECT_NOT_VISIBLE",
            Self::InvalidEntry => "CONVERSATION_INVALID_ENTRY",
            Self::EntryConflict => "CONVERSATION_ENTRY_CONFLICT",
            Self::InvalidFile => "CONVERSATION_INVALID_FILE",
            Self::Storage(_) => "CONVERSATION_STORAGE_ERROR",
        }
    }
}

impl fmt::Display for ConversationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for ConversationError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Storage(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for ConversationError {
    fn from(error: io::Error) -> Self {
        Self::Storage(error)
    }
}
