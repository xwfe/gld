use std::{fs, io, io::Write, path::Path};

use crate::nodes::local_config::create_private_file;

pub(crate) enum ReplaceError {
    Create(io::Error),
    Write(io::Error),
}

pub(crate) fn replace_file(path: &Path, bytes: &[u8]) -> Result<(), ReplaceError> {
    let temp = path.with_file_name(format!(
        ".gld-private-{}.tmp",
        uuid::Uuid::new_v4().simple()
    ));
    let mut file = create_private_file(&temp).map_err(ReplaceError::Create)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = written.and_then(|()| fs::rename(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result.map_err(ReplaceError::Write)
}
