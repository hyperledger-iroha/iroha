//! Files of the old release that stop a seat after the cut.
//!
//! The old release can keep an archive of its SoraFS assignments in the block store. The new
//! node compares every record of it with a certified block when it starts. The records name old
//! blocks, which the new node refuses there, so it does not start. That is seen only after A+1
//! and A+2 are final. With three such seats the network stands still.
//!
//! Working choice, owner question 45: the folder is moved out of the store after the freeze and
//! kept, because a rollback puts it back. This program moves nothing.

use super::{Path, Result};
use iroha_config::parameters::defaults::sorafs::storage::provider_ingest_runtime::finalized_archive;
use std::{fs, io::ErrorKind};

/// The parts of the archive that hold records. An archive without any is no obstacle.
const PARTS: [&str; 2] = ["records", "checkpoints"];

/// Refuse a store that still holds records of the old archive. `advice` says what to do now.
///
/// `named` is the folder below the store that SEAT_CONFIG names, if it names one.
pub(super) fn refuse_old_archive(store: &Path, named: Option<&str>, advice: &str) -> Result<()> {
    let default = finalized_archive::RELATIVE_ROOT;
    for name in [Some(default), named.filter(|name| *name != default)]
        .into_iter()
        .flatten()
    {
        let holds = |reason: &str| {
            format!(
                "the store holds the folder `{name}` of the old release, and {reason}. The new \
                 node does not start with it. {advice}"
            )
        };
        for part in PARTS {
            match fs::read_dir(store.join(name).join(part)) {
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(holds(&format!("its `{part}` cannot be read: {error}")).into());
                }
                Ok(mut entries) => {
                    if entries.next().is_some() {
                        return Err(holds(&format!("its `{part}` is not empty")).into());
                    }
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Blocker 12a. Seats 0 to 2 have this folder with 10,062 records, seat 3 has none.
    #[test]
    fn a_store_with_old_sorafs_records_is_refused_and_one_without_is_not() {
        let home = tempfile::tempdir().unwrap();
        let store = home.path();
        let refused = |named| {
            refuse_old_archive(store, named, "Move it out").map_err(|error| error.to_string())
        };
        // Without the folder, and with one that never got a record.
        refused(None).unwrap();
        let archive = store.join("provider-ingest-finalized-archive-v1");
        for part in PARTS {
            fs::create_dir_all(archive.join(part)).unwrap();
        }
        fs::write(archive.join(".writer.lock"), b"").unwrap();
        refused(None).unwrap();

        for part in PARTS {
            let record = archive.join(part).join("22500.to");
            fs::write(&record, b"record").unwrap();
            let reason = refused(None).unwrap_err();
            for text in [
                "provider-ingest-finalized-archive-v1",
                part,
                "is not empty",
                "Move it out",
            ] {
                assert!(reason.contains(text), "{reason}");
            }
            // This program moves and removes nothing.
            assert!(record.is_file());
            fs::remove_file(record).unwrap();
        }

        // A part that is no folder cannot be judged, so it is refused too.
        fs::remove_dir(archive.join("records")).unwrap();
        fs::write(archive.join("records"), b"").unwrap();
        assert!(refused(None).unwrap_err().contains("cannot be read"));
        fs::remove_file(archive.join("records")).unwrap();

        // SEAT_CONFIG can name another folder below the store.
        fs::create_dir_all(store.join("own/records")).unwrap();
        fs::write(store.join("own/records/1.to"), b"record").unwrap();
        refused(None).unwrap();
        assert!(refused(Some("own")).unwrap_err().contains("`own`"));
    }
}
