use serde::{Deserialize, Serialize};

use super::ConversationError;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Entry {
    Turn {
        id: String,
        role: Role,
        #[serde(skip_serializing_if = "Option::is_none")]
        sender_id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        received_at_ms: Option<u64>,
        recorded_at_ms: u64,
        text: String,
        projects: Vec<String>,
        refs: Vec<Ref>,
    },
    Summary {
        id: String,
        covers: Vec<String>,
        recorded_at_ms: u64,
        text: String,
        projects: Vec<String>,
        refs: Vec<Ref>,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum NewEntry {
    Turn {
        id: String,
        role: Role,
        sender_id: Option<String>,
        received_at_ms: Option<u64>,
        text: String,
        projects: Vec<String>,
        refs: Vec<Ref>,
    },
    Summary {
        id: String,
        covers: Vec<String>,
        text: String,
        projects: Vec<String>,
        refs: Vec<Ref>,
    },
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    User,
    Assistant,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
pub struct Ref {
    pub workspace_id: String,
    pub kind: RefKind,
    pub id: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum RefKind {
    Goal,
    Plan,
    Task,
    AgentTask,
}

impl NewEntry {
    pub(super) fn normalize(mut self) -> Result<Self, ConversationError> {
        let (id, text, projects, refs) = match &mut self {
            Self::Turn {
                id,
                text,
                projects,
                refs,
                ..
            } => (id, text, projects, refs),
            Self::Summary {
                id,
                text,
                covers,
                projects,
                refs,
            } => {
                covers.sort_unstable();
                covers.dedup();
                (id, text, projects, refs)
            }
        };
        if id.is_empty() || refs.iter().any(|r| !projects.contains(&r.workspace_id)) {
            return Err(ConversationError::InvalidEntry);
        }
        if let Some((end, _)) = text.char_indices().nth(4000) {
            text.truncate(end);
        }
        gld_runtime::redaction::redact_text(text);
        projects.sort_unstable();
        projects.dedup();
        refs.sort_unstable();
        refs.dedup();
        Ok(self)
    }

    pub(super) fn into_recorded(self, recorded_at_ms: u64) -> Entry {
        match self {
            Self::Turn {
                id,
                role,
                sender_id,
                received_at_ms,
                text,
                projects,
                refs,
            } => Entry::Turn {
                id,
                role,
                sender_id,
                received_at_ms,
                recorded_at_ms,
                text,
                projects,
                refs,
            },
            Self::Summary {
                id,
                covers,
                text,
                projects,
                refs,
            } => Entry::Summary {
                id,
                covers,
                recorded_at_ms,
                text,
                projects,
                refs,
            },
        }
    }
}

impl Entry {
    pub fn id(&self) -> &str {
        match self {
            Self::Turn { id, .. } | Self::Summary { id, .. } => id,
        }
    }

    pub fn text(&self) -> &str {
        match self {
            Self::Turn { text, .. } | Self::Summary { text, .. } => text,
        }
    }

    pub fn projects(&self) -> &[String] {
        match self {
            Self::Turn { projects, .. } | Self::Summary { projects, .. } => projects,
        }
    }

    pub fn refs(&self) -> &[Ref] {
        match self {
            Self::Turn { refs, .. } | Self::Summary { refs, .. } => refs,
        }
    }

    pub fn recorded_at_ms(&self) -> u64 {
        match self {
            Self::Turn { recorded_at_ms, .. } | Self::Summary { recorded_at_ms, .. } => {
                *recorded_at_ms
            }
        }
    }
}
