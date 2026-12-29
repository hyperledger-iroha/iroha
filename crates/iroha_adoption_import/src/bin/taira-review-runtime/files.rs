//! Files of a review in private folders. `taira-cut-transactions` uses the same functions.
use iroha_fs::PrivateDirectory;
use std::{ffi::OsStr, path::Path};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn folder(path: &Path) -> Result<(PrivateDirectory, &OsStr)> {
    let name = path.file_name().ok_or("expected the name of a file")?;
    let parent = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    Ok((PrivateDirectory::open(parent)?, name))
}

/// Read one private file of a private folder.
pub(super) fn read(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let (folder, name) = folder(path)?;
    let bytes = folder.read(name, limit)?.to_vec();
    folder.revalidate()?;
    Ok(bytes)
}

/// Write a new private folder and read every file back.
pub(super) fn publish(path: &Path, files: &[(&str, &[u8])]) -> Result<()> {
    let (parent, name) = folder(path)?;
    let child = parent.publish_private_child(name, files)?;
    let opened = PrivateDirectory::open(path)?;
    if child.identity()? != opened.identity()?
        || opened.entries(files.len() + 1)?.len() != files.len()
    {
        return Err("the new folder changed while it was written".into());
    }
    for (name, body) in files {
        if opened.read(name, body.len())?.as_slice() != *body {
            return Err("a new file reads back differently".into());
        }
    }
    opened.revalidate()?;
    parent.revalidate()?;
    Ok(())
}
