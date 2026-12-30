//! One bounded security snapshot that a single process owns.
//!
//! A service whose security state is not a plain replay set keeps it here. The file follows the
//! custody rules of the replay ledger ([`super::replay`]): an owner-private file in a custodied
//! directory, a sidecar lock held for as long as the handle lives, and atomic synced
//! replacement. Once a snapshot was published, a missing file is an error, never an empty start.
//! The caller owns the encoding and must decode the bytes strictly.
use super::{
    replay_lock::ExclusiveLedgerLock,
    snapshot_file::{
        BoundedWriter, create_temporary_direct_regular_file, read_optional_bounded_regular_file,
    },
};
use std::{
    fmt,
    io::{self, Write as _},
    path::Path,
};

/// Exclusive handle on one durable snapshot file.
pub struct DurableSnapshot {
    lock: ExclusiveLedgerLock,
    max_bytes: usize,
}
impl fmt::Debug for DurableSnapshot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DurableSnapshot")
            .field("max_bytes", &self.max_bytes)
            .finish_non_exhaustive()
    }
}
impl DurableSnapshot {
    /// Lock `path` and read the snapshot it holds, at most `max_bytes` long.
    ///
    /// Returns no bytes for a path that never held a snapshot. Publish an initial one then, so
    /// that a later loss of the file is noticed.
    ///
    /// # Errors
    /// Refuses a relative path, a path whose directory or files the process does not own
    /// exclusively, a second owner, an oversized file and a snapshot that went missing.
    pub fn open(path: &Path, max_bytes: usize) -> io::Result<(Self, Option<Vec<u8>>)> {
        let lock = ExclusiveLedgerLock::acquire(path)?;
        let bytes =
            read_optional_bounded_regular_file(lock.custody(), max_bytes, "durable snapshot")?;
        Ok((Self { lock, max_bytes }, bytes))
    }

    /// Replace the snapshot. The new bytes are on disk when this returns.
    ///
    /// # Errors
    /// Refuses more than the configured number of bytes, and fails when the file cannot be
    /// written. The previous snapshot stays in place then. Losing the lock or the published file
    /// disables this handle for good.
    pub fn publish(&mut self, bytes: &[u8]) -> io::Result<()> {
        let temporary = create_temporary_direct_regular_file(
            self.lock.custody(),
            "temporary durable snapshot",
        )?;
        let mut bounded = BoundedWriter::new(temporary, self.max_bytes, "durable snapshot");
        bounded.write_all(bytes)?;
        let temporary = bounded.into_inner();
        temporary.as_file().sync_all()?;
        self.lock.publish(temporary, "durable snapshot")
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::soranet::snapshot_file::write_private_test_file;
    use std::fs;
    use tempfile::tempdir;

    fn open(path: &Path) -> io::Result<(DurableSnapshot, Option<Vec<u8>>)> {
        DurableSnapshot::open(path, 8)
    }

    #[test]
    fn snapshot_survives_reopening_and_has_one_owner() {
        let directory = tempdir().expect("snapshot directory");
        let path = directory.path().join("state.norito");
        let (mut snapshot, before) = open(&path).expect("open fresh snapshot");
        assert!(before.is_none());
        snapshot.publish(b"first").expect("publish");
        snapshot.publish(b"second").expect("replace");
        assert!(open(&path).is_err(), "a second owner must be refused");
        assert!(!format!("{snapshot:?}").contains("state.norito"));
        drop(snapshot);
        let (_snapshot, bytes) = open(&path).expect("reopen");
        assert_eq!(bytes.as_deref(), Some(&b"second"[..]));
    }

    #[test]
    fn oversized_snapshots_are_refused_on_both_sides() {
        let directory = tempdir().expect("snapshot directory");
        let path = directory.path().join("state.norito");
        let (mut snapshot, _) = open(&path).expect("open");
        snapshot.publish(b"12345678").expect("exact bound");
        assert!(snapshot.publish(b"123456789").is_err());
        drop(snapshot);
        let (_snapshot, bytes) = open(&path).expect("a refused write leaves the predecessor");
        assert_eq!(bytes.as_deref(), Some(&b"12345678"[..]));
        let other = directory.path().join("other.norito");
        write_private_test_file(&other, b"123456789");
        assert!(open(&other).is_err());
    }

    #[test]
    fn a_missing_snapshot_is_never_an_empty_start() {
        let directory = tempdir().expect("snapshot directory");
        let path = directory.path().join("state.norito");
        let (mut snapshot, _) = open(&path).expect("open");
        snapshot.publish(b"state").expect("publish");
        fs::remove_file(&path).expect("remove the published file");
        assert!(snapshot.publish(b"later").is_err());
        drop(snapshot);
        assert!(open(&path).is_err());
        assert!(open(Path::new("relative.norito")).is_err());
    }
}
