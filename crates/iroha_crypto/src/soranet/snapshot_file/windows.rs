//! Retained Windows custody for all three persistent SoraNet ledgers.

use std::{
    ffi::OsString,
    fs::File,
    io::{self, Seek as _, Write},
    path::Path,
};

use iroha_fs::{FileIdentity, FileMetadata, FileSnapshot, OwnerDirectory};
use parking_lot::Mutex;

use super::{
    changed, read_bounded_snapshot_bytes, too_large, validate_absolute_ledger_path,
    verify_snapshot_bytes_unchanged,
};
use crate::soranet::replay_lock::{ENROLLED, lock_path};

/// Keep the admitted journal open with no writer sharing, including across publication.
/// A post-rename failure retains both originals for the next durability attempt.
#[derive(Debug)]
struct Selection {
    current: Option<File>,
    retired: Option<File>,
    pending_sync: bool,
    lock_snapshot: FileSnapshot,
    poisoned: bool,
}

#[derive(Debug)]
pub(in crate::soranet) struct CustodiedSnapshotPath {
    // Release the journals before the lock, and the lock before the ancestor pins.
    selected: Mutex<Selection>,
    lock: File,
    lock_name: OsString,
    name: OsString,
    parent: OwnerDirectory,
}

// Only an unoccupied, never-enrolled path may start with an empty sidecar.
// Repair an absent marker before any existing snapshot is parsed.
fn sync_enrollment(mut lock: &File, has_snapshot: bool) -> io::Result<FileSnapshot> {
    match (lock.metadata()?.len(), has_snapshot) {
        (0, false) => return FileSnapshot::of(lock, true),
        (0, true) => {
            lock.rewind()?;
            lock.write_all(&ENROLLED)?;
        }
        (1, true) => {
            let mut marker = [0];
            iroha_fs::read_exact_at(lock, &mut marker, 0)?;
            if marker != ENROLLED {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        _ => return Err(io::ErrorKind::InvalidData.into()),
    }
    lock.sync_all()?;
    FileSnapshot::of(lock, true)
}

impl CustodiedSnapshotPath {
    pub(in crate::soranet) fn prepare(path: &Path) -> io::Result<Self> {
        validate_absolute_ledger_path(path)?;
        let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "missing replay ledger name");
        let name = path.file_name().ok_or_else(invalid)?.to_owned();
        // Use the same normalized leaf for both names, even for a trailing separator.
        let lock_name = lock_path(Path::new(&name)).into_os_string();
        let parent = OwnerDirectory::open_or_create(path.parent().ok_or_else(invalid)?)?;
        parent.sync_owned_ancestry(|_| Ok(()))?;
        let lock = parent
            .open_exclusive_private_lock(&lock_name)
            .map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("failed to acquire exclusive replay-ledger lock: {error}"),
                )
            })?;
        let current = parent.open_private_journal_optional(&name)?;
        let lock_snapshot = sync_enrollment(&lock, current.is_some())?;
        parent.sync()?;
        let custody = Self {
            selected: Mutex::new(Selection {
                current,
                retired: None,
                pending_sync: false,
                lock_snapshot,
                poisoned: false,
            }),
            lock,
            lock_name,
            name,
            parent,
        };
        custody.require_owned()?;
        Ok(custody)
    }

    pub(in crate::soranet) fn require_owned(&self) -> io::Result<()> {
        self.verify(&mut self.selected.lock())
    }

    pub(in crate::soranet) fn is_poisoned(&self) -> bool {
        self.selected.lock().poisoned
    }

    fn verify(&self, selected: &mut Selection) -> io::Result<()> {
        if selected.poisoned {
            return Err(io::Error::other(
                "replay ledger lock or snapshot custody lost, reopen required",
            ));
        }
        let result = self.verify_originals(selected);
        selected.poisoned = result.is_err();
        result
    }

    fn verify_originals(&self, selected: &Selection) -> io::Result<()> {
        self.parent.revalidate()?;
        // The exclusive sidecar denies all data opens, including require_same_lock's
        // ordinary read. Bind the no-follow attributes-only open to the held file.
        let named = FileMetadata::symlink_metadata(self.parent.path().join(&self.lock_name))?;
        if named.identity() != FileIdentity::of(&self.lock)?
            || FileSnapshot::of(&self.lock, true)? != selected.lock_snapshot
        {
            return Err(changed("replay ledger lock", "during use"));
        }
        if let Some(file) = &selected.current {
            FileSnapshot::private_journal(file)?;
            self.parent.require_same_lock(&self.name, file)?;
        } else if self
            .parent
            .open_private_journal_optional(&self.name)?
            .is_some()
        {
            return Err(changed("replay ledger", "after initial absence"));
        }
        if let Some(file) = &selected.retired {
            self.parent.require_retired_private_journal(file)?;
        }
        self.parent.revalidate()
    }

    fn reconcile(&self, selected: &mut Selection) -> io::Result<()> {
        self.verify(selected)?;
        if selected.pending_sync {
            let file = selected
                .current
                .as_ref()
                .ok_or_else(|| changed("journal", "after rename"))?;
            file.sync_all()?;
            self.parent.sync()?;
            self.verify(selected)?;
            selected.retired = None;
            selected.pending_sync = false;
        }
        Ok(())
    }
}

pub(in crate::soranet) fn read_optional_bounded_regular_file(
    custody: &CustodiedSnapshotPath,
    max_bytes: usize,
    subject: &'static str,
) -> io::Result<Option<Vec<u8>>> {
    let mut selected = custody.selected.lock();
    custody.reconcile(&mut selected)?;
    let Some(file) = &mut selected.current else {
        return Ok(None);
    };
    let before = FileSnapshot::private_journal(file)?;
    let len = usize::try_from(file.metadata()?.len()).map_err(|_| too_large(subject, max_bytes))?;
    if len > max_bytes {
        return Err(too_large(subject, max_bytes));
    }
    file.rewind()?;
    let capacity = len
        .checked_add(1)
        .ok_or_else(|| too_large(subject, max_bytes))?;
    let bytes = read_bounded_snapshot_bytes(file, capacity, max_bytes, subject)?;
    verify_snapshot_bytes_unchanged(file, &bytes, subject)?;
    if bytes.len() != len || FileSnapshot::private_journal(file)? != before {
        return Err(changed(subject, "during read"));
    }
    custody.verify(&mut selected)?;
    Ok(Some(bytes))
}

/// Drop only the exact uncommitted stage. Never reopen or unlink a substituted name.
pub(in crate::soranet) struct Temporary<'a> {
    custody: &'a CustodiedSnapshotPath,
    name: OsString,
    file: Option<File>,
}

impl Temporary<'_> {
    pub(in crate::soranet) fn as_file(&self) -> &File {
        self.file
            .as_ref()
            .expect("a live temporary owns its creator")
    }
}

impl Write for Temporary<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.as_file().write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.as_file().flush()
    }
}

impl Drop for Temporary<'_> {
    fn drop(&mut self) {
        if let Some(file) = self.file.take() {
            let mut disposed = false;
            let parent = &self.custody.parent;
            let _ = parent.retire_private_journal(&self.name, &file, &mut disposed);
            drop(file);
            if disposed {
                let _ = parent.sync();
            }
        }
    }
}

pub(in crate::soranet) fn create_temporary_direct_regular_file<'a>(
    custody: &'a CustodiedSnapshotPath,
    _subject: &'static str,
) -> io::Result<Temporary<'a>> {
    custody.reconcile(&mut custody.selected.lock())?;
    let mut stage = Temporary {
        custody,
        name: format!(".iroha-soranet-snapshot-{:032x}", rand::random::<u128>()).into(),
        file: None,
    };
    custody
        .parent
        .create_private_journal_into(&stage.name, &mut stage.file)?;
    Ok(stage)
}

pub(in crate::soranet) fn persist_temporary_snapshot(
    stage: Temporary<'_>,
    custody: &CustodiedSnapshotPath,
    subject: &'static str,
) -> io::Result<()> {
    persist_observed(stage, custody, subject, |_| Ok(()))
}

fn persist_observed(
    mut stage: Temporary<'_>,
    custody: &CustodiedSnapshotPath,
    subject: &'static str,
    observe: impl FnMut(iroha_fs::AtomicWriteStep) -> io::Result<()>,
) -> io::Result<()> {
    if !std::ptr::eq(stage.custody, custody) {
        return Err(changed(subject, "between staging and publication"));
    }
    let mut selected = custody.selected.lock();
    custody.reconcile(&mut selected)?;
    // Each caller has already flushed the completed bounded Norito file. Capture the
    // outcome before propagating any post-rename error, including a failed barrier.
    let mut published = false;
    let previous = selected.current.as_ref();
    if let Some(file) = previous {
        file.try_lock().map_err(io::Error::from)?;
    }
    let result = custody.parent.publish_private_journal_observed(
        &stage.name,
        &custody.name,
        stage.as_file(),
        previous,
        &mut published,
        observe,
    );
    let unlock = previous.map(File::unlock).transpose();
    if published {
        selected.retired = selected.current.take();
        selected.current = stage.file.take();
        selected.pending_sync = true;
        if selected.retired.is_none() {
            selected.lock_snapshot = sync_enrollment(&custody.lock, true).inspect_err(|_| {
                selected.poisoned = true;
            })?;
        }
    }
    unlock.inspect_err(|_| selected.poisoned = true)?;
    custody.verify(&mut selected)?;
    result?;
    custody.reconcile(&mut selected)
}

#[cfg(test)]
mod tests;
