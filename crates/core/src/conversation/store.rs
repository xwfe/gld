use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use fs2::FileExt;
use gld_policy::AuthContext;
use serde::{Deserialize, Serialize};

use super::{Appended, ConversationError, ConversationKey, Entry, NewEntry, ScopeView};

const VERSION: u32 = 1;
const TTL_MS: u64 = 30 * 24 * 60 * 60 * 1000;
const MAX_ENTRIES: usize = 200;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ConversationFile {
    version: u32,
    grant_id: String,
    key: ConversationKey,
    entries: Vec<Entry>,
}

pub fn append(
    data_home: &Path,
    auth: &AuthContext,
    view: &impl ScopeView,
    key: &ConversationKey,
    entry: NewEntry,
    now_ms: u64,
) -> Result<Appended, ConversationError> {
    let (grant_id, path) = location(data_home, auth, view, key)?;
    let entry = entry.normalize()?;
    let _lock = lock(&path.with_extension("lock"))?;
    require_active(view)?;
    let mut conversation = load(&path, grant_id, key)?;
    let entries = &mut conversation.entries;
    let (NewEntry::Turn { id, .. } | NewEntry::Summary { id, .. }) = &entry;
    if entries
        .iter()
        .any(|saved| matches!(saved, Entry::Summary { covers, .. } if covers.contains(id)))
    {
        return Ok(Appended { duplicate: true });
    }
    let previous = entries.iter().find(|saved| saved.id() == id);
    let candidate = entry.into_recorded(previous.map_or(now_ms, Entry::recorded_at_ms));
    if candidate.projects().iter().any(|id| !view.visible(id)) {
        return Err(ConversationError::ProjectNotVisible);
    }
    let duplicate = if let Some(saved) = previous {
        if *saved != candidate {
            return Err(ConversationError::EntryConflict);
        }
        true
    } else {
        replace_covered(entries, &candidate)?;
        entries.push(candidate);
        false
    };
    let compacted = compact(entries, now_ms);
    if !duplicate || compacted {
        if entries.is_empty() {
            fs::remove_file(path)?;
        } else {
            let bytes =
                serde_json::to_vec(&conversation).map_err(|_| ConversationError::InvalidFile)?;
            crate::private_file::replace_file(&path, &bytes).map_err(|err| match err {
                crate::private_file::ReplaceError::Create(err)
                | crate::private_file::ReplaceError::Write(err) => err,
            })?;
        }
    }
    Ok(Appended { duplicate })
}

fn replace_covered(entries: &mut Vec<Entry>, summary: &Entry) -> Result<(), ConversationError> {
    let Entry::Summary {
        covers,
        projects,
        refs,
        ..
    } = summary
    else {
        return Ok(());
    };
    for id in covers {
        let covered = entries
            .iter()
            .find(|saved| saved.id() == id)
            .ok_or(ConversationError::InvalidEntry)?;
        if !covered.projects().iter().all(|id| projects.contains(id))
            || !covered.refs().iter().all(|r| refs.contains(r))
        {
            return Err(ConversationError::InvalidEntry);
        }
    }
    entries.retain(|entry| !covers.iter().any(|id| id == entry.id()));
    Ok(())
}

fn within_ttl(entry: &Entry, now_ms: u64) -> bool {
    now_ms.saturating_sub(entry.recorded_at_ms()) <= TTL_MS
}

fn compact(entries: &mut Vec<Entry>, now_ms: u64) -> bool {
    let before = entries.len();
    entries.retain(|entry| within_ttl(entry, now_ms));
    if entries.len() > MAX_ENTRIES {
        entries.sort_by_key(Entry::recorded_at_ms);
        entries.drain(..entries.len() - MAX_ENTRIES);
    }
    entries.len() != before
}

pub(super) fn read(
    data_home: &Path,
    auth: &AuthContext,
    view: &impl ScopeView,
    key: &ConversationKey,
    now_ms: u64,
) -> Result<Vec<Entry>, ConversationError> {
    let (grant_id, path) = location(data_home, auth, view, key)?;
    let mut entries = load(&path, grant_id, key)?.entries;
    require_active(view)?;
    entries.retain(|entry| within_ttl(entry, now_ms));
    Ok(entries)
}

fn require_active(view: &impl ScopeView) -> Result<(), ConversationError> {
    if !view.grant_active() {
        return Err(ConversationError::GrantInactive);
    }
    Ok(())
}

fn location<'a>(
    data_home: &Path,
    auth: &'a AuthContext,
    view: &impl ScopeView,
    key: &ConversationKey,
) -> Result<(&'a str, PathBuf), ConversationError> {
    let grant_id = auth
        .id()
        .grant_id()
        .ok_or(ConversationError::CallerUnsupported)?;
    let path = grant_dir(data_home, grant_id)?.join(format!("{}.json", key.hash()?));
    require_active(view)?;
    Ok((grant_id, path))
}

fn grant_dir(data_home: &Path, grant_id: &str) -> Result<PathBuf, ConversationError> {
    if !gld_agent::store::valid_id(grant_id) {
        return Err(ConversationError::InvalidKey);
    }
    Ok(data_home.join("conversations").join(grant_id))
}

pub(crate) fn purge_for_grant(data_home: Option<&Path>, grant_id: &str) {
    let Some(data_home) = data_home else {
        eprintln!("[conversation] 会话记忆未清理：数据目录不可用");
        return;
    };
    let result = grant_dir(data_home, grant_id).and_then(|dir| match fs::remove_dir_all(dir) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result.map_err(ConversationError::from),
    });
    if let Err(error) = result {
        eprintln!("[conversation] 会话记忆未清理：{error}");
    }
}

fn load(
    path: &Path,
    grant_id: &str,
    key: &ConversationKey,
) -> Result<ConversationFile, ConversationError> {
    match fs::read(path) {
        Ok(bytes) => {
            let file: ConversationFile =
                serde_json::from_slice(&bytes).map_err(|_| ConversationError::InvalidFile)?;
            if file.grant_id != grant_id || &file.key != key {
                return Err(ConversationError::KeyMismatch);
            }
            if file.version != VERSION {
                return Err(ConversationError::InvalidFile);
            }
            Ok(file)
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(ConversationFile {
            version: VERSION,
            grant_id: grant_id.into(),
            key: key.clone(),
            entries: vec![],
        }),
        Err(err) => Err(err.into()),
    }
}

fn lock(path: &Path) -> io::Result<File> {
    gld_runtime::runs::create_private_dir(path.parent().expect("lock path has parent"))?;
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(path)?;
    FileExt::lock_exclusive(&file)?;
    Ok(file)
}
