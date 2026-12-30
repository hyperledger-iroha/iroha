//! Offline conversion of a stopped seat's safety records across the exclusion-witness release.
//!
//! The record type and its exact meaning are in [`iroha_sumeragi::safety::before_exclusion`].
//! This module finds the files, checks all of them before any change, and replaces each one
//! atomically. The caller proves that no process of the seat runs and that none can start.
//!
//! A key has one record file throughout, always complete and in one of the two layouts. An
//! interrupted conversion can be repeated, or reversed with the other [`Layout`].

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use iroha_crypto::Hash;
pub use iroha_sumeragi::safety::before_exclusion as exact;
use iroha_sumeragi::{
    crypto::Crypto,
    safety::{MAX_RECORD_BYTES, SafetyRecord, before_exclusion},
    types::Hash32,
};

use super::{
    FENCE_EXTENSION, Faults, FileRecordStore, NoFaults, RECORD_EXTENSION, refused, write_atomic,
};

/// The layout that every record of the seat shall have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// The layout of this release.
    Current,
    /// The layout of the release before exclusion witnesses.
    Former,
}

struct Change {
    file: PathBuf,
    original: Vec<u8>,
    replacement: Vec<u8>,
}

/// One replaced record: its file below the record store, and the hashes of its content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Replaced {
    /// `<instance>/<key>.record`.
    pub file: PathBuf,
    /// Hash of the file before the conversion.
    pub before: Hash,
    /// Hash of the file after the conversion.
    pub after: Hash,
}

/// The checked records of one stopped seat.
pub struct Conversion {
    store: PathBuf,
    records: usize,
    changes: Vec<Change>,
}

impl Conversion {
    /// Read and check every record in `records_dir` without changing anything.
    ///
    /// # Errors
    /// Refuses an empty or missing store, a file that is no record, a record outside its own
    /// place, one that neither release wrote, one with an exclusion witness when `layout` is
    /// [`Layout::Former`], and the files of another hand-over. A store failure.
    pub fn check(crypto: &dyn Crypto, records_dir: &Path, layout: Layout) -> io::Result<Self> {
        let mut conversion = Self::open(records_dir)?;
        for entry in fs::read_dir(records_dir)? {
            let entry = entry?;
            // Everything beside the instance directories concerns no single record.
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let Some(instance) = instance(&entry.path()) else {
                continue;
            };
            for file in fs::read_dir(entry.path())? {
                conversion.read(crypto, &instance, &file?, layout)?;
            }
        }
        if conversion.records == 0 {
            return Err(refused("the seat has no safety record"));
        }
        Ok(conversion)
    }

    /// Reverse one conversion to [`Layout::Current`] exactly, before any start of this release.
    /// Only the files in `replaced` are read or changed.
    ///
    /// # Errors
    /// Refuses a file that has neither of its two hashes, and one that would not return to its
    /// former bytes. A store failure.
    pub fn undo(
        crypto: &dyn Crypto,
        records_dir: &Path,
        replaced: &[Replaced],
    ) -> io::Result<Self> {
        let mut conversion = Self::open(records_dir)?;
        for Replaced {
            file,
            before,
            after,
        } in replaced
        {
            let changed = || refused(format!("{} is not as converted", file.display()));
            let place = file.parent().and_then(instance);
            let path = records_dir.join(file);
            if place.is_none() || file.components().count() != 2 || !is_plain(&path)? {
                return Err(changed());
            }
            conversion.records += 1;
            let original = fs::read(path)?;
            if Hash::new(&original) == *before {
                continue;
            }
            let (_, former) =
                before_exclusion::give_back(crypto, &original).map_err(|_| changed())?;
            if Hash::new(&original) != *after || Hash::new(&former) != *before {
                return Err(changed());
            }
            conversion.changes.push(Change {
                file: file.clone(),
                original,
                replacement: former,
            });
        }
        Ok(conversion)
    }

    fn open(records_dir: &Path) -> io::Result<Self> {
        if !fs::symlink_metadata(records_dir)?.is_dir() {
            return Err(refused("the safety record store is not a directory"));
        }
        Ok(Self {
            store: records_dir.to_path_buf(),
            records: 0,
            changes: Vec::new(),
        })
    }

    fn read(
        &mut self,
        crypto: &dyn Crypto,
        instance: &Hash32,
        file: &fs::DirEntry,
        layout: Layout,
    ) -> io::Result<()> {
        let name = file
            .file_name()
            .into_string()
            .map_err(|_| refused("a safety record has a foreign name"))?;
        let kind = file.file_type()?;
        let extension = name.split_once('.').map_or("", |(_, extension)| extension);
        // A write that never reached its rename. A start ignores it as well.
        if extension == FENCE_EXTENSION && kind.is_file() {
            return Ok(());
        }
        if extension != RECORD_EXTENSION || !kind.is_file() {
            return Err(refused(format!("{name} is not a plain safety record")));
        }
        if file.metadata()?.len() > MAX_RECORD_BYTES as u64 {
            return Err(refused(format!("{name} is too large")));
        }
        let original = fs::read(file.path())?;
        let (record, replacement) = target(crypto, &original, layout)
            .map_err(|error| refused(format!("{name}: {error}")))?;
        if &record.instance != instance || FileRecordStore::record_name(&record.key) != name {
            return Err(refused(format!("{name} belongs to another place")));
        }
        self.records += 1;
        if let Some(replacement) = replacement {
            self.changes.push(Change {
                file: Path::new(&hex::encode(instance.0)).join(name),
                original,
                replacement,
            });
        }
        Ok(())
    }

    /// Number of records in the store.
    pub fn records(&self) -> usize {
        self.records
    }

    /// The records that [`Self::apply`] replaces.
    pub fn replaced(&self) -> Vec<Replaced> {
        self.changes
            .iter()
            .map(|change| Replaced {
                file: change.file.clone(),
                before: Hash::new(&change.original),
                after: Hash::new(&change.replacement),
            })
            .collect()
    }

    /// Replace every record that has the other layout.
    ///
    /// # Errors
    /// Refuses a record that changed after [`Self::check`]. A store failure. The records
    /// replaced before it stay replaced.
    pub fn apply(&self) -> io::Result<()> {
        self.apply_with_faults(&NoFaults)
    }

    fn apply_with_faults(&self, faults: &dyn Faults) -> io::Result<()> {
        for change in &self.changes {
            let path = self.store.join(&change.file);
            let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
                return Err(refused("a safety record has no place"));
            };
            if fs::read(&path)? != change.original {
                return Err(refused(format!("{} changed meanwhile", path.display())));
            }
            write_atomic(faults, dir, &name.to_string_lossy(), &change.replacement)?;
        }
        Ok(())
    }
}

fn is_plain(path: &Path) -> io::Result<bool> {
    let entry = fs::symlink_metadata(path)?;
    Ok(entry.is_file() && entry.len() <= MAX_RECORD_BYTES as u64)
}

/// The instance whose records are in `dir`, by the exact name that the store gives it.
fn instance(dir: &Path) -> Option<Hash32> {
    let name = dir.file_name()?.to_str()?;
    let bytes: [u8; 32] = hex::decode(name).ok()?.try_into().ok()?;
    (hex::encode(bytes) == name).then_some(Hash32(bytes))
}

/// The record in `bytes` and, unless it already has `layout`, its encoding in that layout.
fn target(
    crypto: &dyn Crypto,
    bytes: &[u8],
    layout: Layout,
) -> Result<(SafetyRecord, Option<Vec<u8>>), iroha_sumeragi::safety::RecordError> {
    let former = before_exclusion::adopt(crypto, bytes);
    match layout {
        Layout::Current => match former {
            Ok((record, current)) => Ok((record, Some(current))),
            Err(_) => SafetyRecord::decode(crypto, bytes).map(|record| (record, None)),
        },
        Layout::Former => match former {
            Ok((record, _)) => Ok((record, None)),
            Err(_) => before_exclusion::give_back(crypto, bytes)
                .map(|(record, former)| (record, Some(former))),
        },
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::BTreeMap,
        sync::atomic::{AtomicUsize, Ordering},
    };

    use iroha_sumeragi::{
        safety::{RecordState, read_record},
        testing::{FakeCrypto, TEST_EPOCH},
        types::PublicKey,
    };

    use super::*;
    use crate::sumeragi::{driver::traits::RecordStore as _, records::FsStep};

    struct Crash {
        at: usize,
        seen: AtomicUsize,
    }

    impl Faults for Crash {
        fn before(&self, _: FsStep, _: &Path) -> io::Result<()> {
            if self.seen.fetch_add(1, Ordering::Relaxed) >= self.at {
                return Err(io::Error::other("crash"));
            }
            Ok(())
        }
    }

    const INSTANCES: [Hash32; 3] = [Hash32([1; 32]), Hash32([2; 32]), Hash32([3; 32])];

    fn key() -> PublicKey {
        PublicKey::new(vec![7; 48]).unwrap()
    }

    /// A stopped seat of the former release, with one record per instance.
    fn seat() -> (tempfile::TempDir, FileRecordStore, FakeCrypto) {
        let dir = tempfile::tempdir().unwrap();
        let crypto = FakeCrypto::new();
        let store =
            FileRecordStore::open(dir.path().join("records"), dir.path().join("log")).unwrap();
        for (index, instance) in INSTANCES.iter().enumerate() {
            let height = 5 + index as u64;
            let record = SafetyRecord::fresh(*instance, TEST_EPOCH.id, key(), height, None);
            let current = record.encode(&crypto).unwrap();
            let (_, former) = before_exclusion::give_back(&crypto, &current).unwrap();
            store.write(instance, &key(), &former).unwrap();
        }
        (dir, store, crypto)
    }

    fn files(store: &FileRecordStore) -> BTreeMap<Hash32, Vec<u8>> {
        INSTANCES
            .iter()
            .map(|instance| {
                let path = store.record_path(instance, &key());
                (*instance, fs::read(path).unwrap())
            })
            .collect()
    }

    /// What a start of this release reads for every instance.
    fn starts(store: &FileRecordStore, crypto: &FakeCrypto) -> bool {
        INSTANCES.iter().all(|instance| {
            let state = store.load(instance, &key()).unwrap();
            assert!(matches!(state, RecordState::Present(_)));
            read_record(crypto, instance, &key(), &state).is_ok()
        })
    }

    #[test]
    fn a_stopped_seat_converts_starts_and_returns_byte_for_byte() {
        let (_dir, store, crypto) = seat();
        let original = files(&store);
        assert!(!starts(&store, &crypto));

        let check = |layout| Conversion::check(&crypto, store.records_dir(), layout).unwrap();
        let conversion = check(Layout::Current);
        assert_eq!((conversion.records(), conversion.replaced().len()), (3, 3));
        assert_eq!(files(&store), original, "a check changes nothing");
        conversion.apply().unwrap();
        assert!(starts(&store, &crypto));
        assert!(check(Layout::Current).replaced().is_empty());

        check(Layout::Former).apply().unwrap();
        assert_eq!(files(&store), original);
        assert!(check(Layout::Former).replaced().is_empty());
    }

    #[test]
    fn a_conversion_interrupted_at_any_step_completes_or_reverses() {
        for at in 0..18 {
            for layout in [Layout::Current, Layout::Former] {
                let (_dir, store, crypto) = seat();
                let original = files(&store);
                let crash = Crash {
                    at,
                    seen: AtomicUsize::new(0),
                };
                Conversion::check(&crypto, store.records_dir(), Layout::Current)
                    .unwrap()
                    .apply_with_faults(&crash)
                    .unwrap_err();
                Conversion::check(&crypto, store.records_dir(), layout)
                    .unwrap()
                    .apply()
                    .unwrap();
                assert_eq!(starts(&store, &crypto), layout == Layout::Current);
                assert_eq!(files(&store) == original, layout == Layout::Former);
            }
        }
    }

    #[test]
    fn an_undo_reverses_only_its_own_conversion() {
        for at in 0..=21 {
            let (_dir, store, crypto) = seat();
            // One record already has the current layout, as after an earlier update.
            let kept = SafetyRecord::fresh(INSTANCES[1], TEST_EPOCH.id, key(), 9, None)
                .encode(&crypto)
                .unwrap();
            store.write(&INSTANCES[1], &key(), &kept).unwrap();
            let original = files(&store);
            let conversion =
                Conversion::check(&crypto, store.records_dir(), Layout::Current).unwrap();
            let replaced = conversion.replaced();
            assert_eq!(replaced.len(), 2);
            let crash = Crash {
                at,
                seen: AtomicUsize::new(0),
            };
            let _ = conversion.apply_with_faults(&crash);
            let undo = || Conversion::undo(&crypto, store.records_dir(), &replaced);
            undo().unwrap().apply().unwrap();
            assert_eq!(files(&store), original);
            // It may be repeated, and it refuses a record that signed since.
            assert!(undo().unwrap().replaced().is_empty());
            let instance = instance(replaced[0].file.parent().unwrap()).unwrap();
            store.write(&instance, &key(), &kept).unwrap();
            assert!(undo().is_err());
        }
    }

    #[test]
    fn one_bad_record_stops_the_whole_seat() {
        let last = |store: &FileRecordStore| store.record_path(&INSTANCES[2], &key());
        let damage: [&dyn Fn(&FileRecordStore); 5] = [
            &|store| {
                let mut bytes = fs::read(last(store)).unwrap();
                bytes[40] ^= 1;
                fs::write(last(store), bytes).unwrap();
            },
            // A valid record of another instance.
            &|store| {
                fs::copy(store.record_path(&INSTANCES[0], &key()), last(store)).unwrap();
            },
            // The files of the other hand-over.
            &|store| fs::write(last(store).with_extension("successor"), b"x").unwrap(),
            &|store| fs::create_dir(last(store).with_extension(FENCE_EXTENSION)).unwrap(),
            &|store| {
                fs::rename(last(store), last(store).with_file_name("00.record")).unwrap();
            },
        ];
        for harm in damage {
            let (_dir, store, crypto) = seat();
            harm(&store);
            for layout in [Layout::Current, Layout::Former] {
                assert!(Conversion::check(&crypto, store.records_dir(), layout).is_err());
            }
        }
        let empty = tempfile::tempdir().unwrap();
        for missing in [empty.path().to_path_buf(), empty.path().join("none")] {
            assert!(Conversion::check(&FakeCrypto::new(), &missing, Layout::Current).is_err());
        }
    }

    #[test]
    fn a_record_that_changed_after_the_check_is_kept() {
        let (_dir, store, crypto) = seat();
        let conversion = Conversion::check(&crypto, store.records_dir(), Layout::Current).unwrap();
        let newer = SafetyRecord::fresh(INSTANCES[1], TEST_EPOCH.id, key(), 9, None)
            .encode(&crypto)
            .unwrap();
        store.write(&INSTANCES[1], &key(), &newer).unwrap();
        assert!(conversion.apply().is_err());
        assert_eq!(files(&store)[&INSTANCES[1]], newer);
    }
}
