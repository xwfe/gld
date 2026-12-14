use std::path::Path;

use gld_policy::AuthContext;
use serde::Serialize;

use super::{store, ConversationError, ConversationKey, DirectoryEntry, Entry, ScopeView};

pub const DEFAULT_BUDGET_CHARS: usize = 16_000;

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Context {
    pub entries: Vec<Entry>,
    pub withheld: usize,
    pub out_of_focus: usize,
    pub directory: Vec<DirectoryEntry>,
}

pub fn context(
    data_home: &Path,
    auth: &AuthContext,
    view: &impl ScopeView,
    key: &ConversationKey,
    focus: Option<&[String]>,
    budget_chars: usize,
    now_ms: u64,
) -> Result<Context, ConversationError> {
    let mut entries = store::read(data_home, auth, view, key, now_ms)?;
    let saved_count = entries.len();
    entries.retain(|entry| entry.projects().iter().all(|id| view.visible(id)));
    let withheld = saved_count - entries.len();
    let visible_count = entries.len();
    if let Some(focus) = focus {
        entries.retain(|entry| entry.projects().iter().all(|id| focus.contains(id)));
    }
    let out_of_focus = visible_count - entries.len();

    entries.sort_by_key(|entry| match entry {
        Entry::Turn {
            received_at_ms: Some(received),
            ..
        } => *received,
        _ => entry.recorded_at_ms(),
    });
    let mut remaining = budget_chars;
    let selected = entries
        .iter()
        .rev()
        .take_while(|entry| {
            let Some(left) = remaining.checked_sub(entry.text().chars().count()) else {
                return false;
            };
            remaining = left;
            true
        })
        .count();
    entries.drain(..entries.len() - selected);
    Ok(Context {
        entries,
        withheld,
        out_of_focus,
        directory: view.directory(),
    })
}
