//! The first retained DA sequence of each paid stream with reclaimed fragments.
//!
//! Reclamation raises this durable floor before it removes any evidence of a
//! fragment. The receipt log starts at the floor after a restart, and an
//! interrupted removal can only leave files below it.

use std::{collections::BTreeMap, io, path::Path};

use iroha_core::da::LaneEpoch;
use iroha_fs::PrivateDirectory;
#[cfg(any(feature = "app_api", test))]
use iroha_fs::PublishMode;
use iroha_model_base::topology::LaneId;

const DIRECTORY: &str = "da-stream-floors";
const RECORDS: &str = "records";
const MAX_BYTES: usize = 512;
/// The configured lane/epoch capacity is far lower. This bounds a damaged directory.
const MAX_STREAMS: usize = 1 << 16;

/// Progress of finalized-time reclamation for one paid stream.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_torii::da::StreamFloor")]
pub(super) struct StreamFloor {
    /// Hash of the signed transaction that opened the stream.
    pub(super) transaction: [u8; 32],
    pub(super) lane: u32,
    pub(super) epoch: u64,
    /// The first DA sequence whose evidence is retained.
    pub(super) sequence: u64,
    /// The first media sequence that can still be published.
    pub(super) media: u64,
    /// The latest finalized deadline of a reclaimed fragment.
    pub(super) deadline: u64,
}

impl StreamFloor {
    pub(super) fn lane_epoch(&self) -> LaneEpoch {
        LaneEpoch::new(LaneId::new(self.lane), self.epoch)
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn name(lane_epoch: LaneEpoch) -> String {
    format!(
        "{:08x}-{:016x}.norito",
        lane_epoch.lane_id.as_u32(),
        lane_epoch.epoch
    )
}

fn directory(spool: &Path) -> io::Result<Option<PrivateDirectory>> {
    if spool.as_os_str().is_empty() {
        return Ok(None);
    }
    match PrivateDirectory::open(spool.join(DIRECTORY)) {
        Ok(directory) => directory.open_child_optional(RECORDS),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn decode(bytes: &[u8], file: &str) -> io::Result<StreamFloor> {
    let floor: StreamFloor = norito::decode_canonical_with_limits(
        bytes,
        norito::DecodeLimits::new(64, MAX_BYTES, MAX_BYTES * 2, MAX_BYTES * 4, 8),
    )
    .map_err(io::Error::other)?;
    if floor.sequence == 0 || floor.deadline == 0 || name(floor.lane_epoch()) != file {
        return Err(invalid("invalid DA stream floor"));
    }
    Ok(floor)
}

#[cfg(any(feature = "app_api", test))]
pub(super) fn load(spool: &Path, lane_epoch: LaneEpoch) -> io::Result<Option<StreamFloor>> {
    let Some(directory) = directory(spool)? else {
        return Ok(None);
    };
    let file = name(lane_epoch);
    directory
        .read_optional(&file, MAX_BYTES)?
        .map(|bytes| decode(&bytes, &file))
        .transpose()
}

pub(super) fn load_all(spool: &Path) -> io::Result<BTreeMap<LaneEpoch, StreamFloor>> {
    let Some(directory) = directory(spool)? else {
        return Ok(BTreeMap::new());
    };
    directory
        .entries(MAX_STREAMS)?
        .iter()
        .map(|entry| {
            let file = entry
                .to_str()
                .ok_or_else(|| invalid("unexpected DA stream floor entry"))?;
            let floor = decode(&directory.read(file, MAX_BYTES)?, file)?;
            Ok((floor.lane_epoch(), floor))
        })
        .collect()
}

/// The usable floors, and the number of entries that are damaged or do not belong here.
#[cfg(any(feature = "app_api", test))]
pub(super) fn scan(spool: &Path) -> io::Result<(Vec<StreamFloor>, usize)> {
    let mut floors = Vec::new();
    let mut damaged = 0;
    if let Some(directory) = directory(spool)? {
        for entry in directory.entries(MAX_STREAMS)? {
            let floor = entry
                .to_str()
                .ok_or_else(|| invalid("unexpected DA stream floor entry"))
                .and_then(|file| decode(&directory.read(file, MAX_BYTES)?, file));
            match floor {
                Ok(floor) => floors.push(floor),
                Err(error) => {
                    iroha_logger::warn!(?entry, %error, "unusable DA stream floor");
                    damaged += 1;
                }
            }
        }
    }
    Ok((floors, damaged))
}

/// Raise a floor. It never moves back, so a stale writer cannot revive evidence.
#[cfg(any(feature = "app_api", test))]
pub(super) fn store(spool: &Path, floor: &StreamFloor) -> io::Result<()> {
    if let Some(current) = load(spool, floor.lane_epoch())?
        && (current.transaction != floor.transaction
            || current.sequence > floor.sequence
            || current.media > floor.media
            || current.deadline > floor.deadline)
    {
        return Err(invalid("a DA stream floor cannot move back"));
    }
    let bytes = norito::encode_canonical(floor).map_err(io::Error::other)?;
    let root = PrivateDirectory::open_or_create(spool.join(DIRECTORY))?;
    // An interrupted write stays out of the record inventory.
    let staging = root.ensure_child("staging")?;
    let lock = staging.open_lock("writer")?;
    lock.lock()?;
    staging.require_same_lock("writer", &lock)?;
    staging.reconcile_atomic_staging(&["writer"], 1, 1, MAX_BYTES)?;
    root.ensure_child(RECORDS)?.write_atomic_from_staging(
        &staging,
        name(floor.lane_epoch()),
        &bytes,
        PublishMode::Replace,
    )
}

/// Forget a stream whose replay window has already been retired.
#[cfg(any(feature = "app_api", test))]
pub(super) fn remove(spool: &Path, lane_epoch: LaneEpoch) -> io::Result<()> {
    if let Some(directory) = directory(spool)? {
        let file = name(lane_epoch);
        if directory.read_optional(&file, MAX_BYTES)?.is_some() {
            directory.remove_private(&file)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_floor_is_durable_monotonic_and_bound_to_its_stream() {
        let temp = tempfile::tempdir().unwrap();
        let spool = temp.path().canonicalize().unwrap();
        let floor = StreamFloor {
            transaction: [7; 32],
            lane: 3,
            epoch: 0xfa00_0000_0000_0009,
            sequence: 5,
            media: 2,
            deadline: 100,
        };
        assert!(load_all(&spool).unwrap().is_empty());
        assert!(load(&spool, floor.lane_epoch()).unwrap().is_none());
        store(&spool, &floor).unwrap();
        let next = StreamFloor {
            sequence: 6,
            ..floor
        };
        store(&spool, &next).unwrap();
        assert_eq!(load(&spool, floor.lane_epoch()).unwrap(), Some(next));
        for changed in [
            floor,
            StreamFloor { media: 1, ..next },
            StreamFloor {
                deadline: 99,
                ..next
            },
            StreamFloor {
                transaction: [8; 32],
                ..next
            },
        ] {
            assert!(store(&spool, &changed).is_err());
        }
        assert_eq!(load_all(&spool).unwrap()[&floor.lane_epoch()], next);

        // A record filed under another stream is damage, not a usable floor.
        let records = spool.join(DIRECTORY).join(RECORDS);
        let other = LaneEpoch::new(LaneId::new(4), floor.epoch);
        std::fs::copy(
            records.join(name(floor.lane_epoch())),
            records.join(name(other)),
        )
        .unwrap();
        assert!(load(&spool, other).is_err());
        assert!(load_all(&spool).is_err());
        // Reclamation goes on with the floors that are still usable.
        assert_eq!(scan(&spool).unwrap(), (vec![next], 1));
        std::fs::remove_file(records.join(name(other))).unwrap();
        assert_eq!(scan(&spool).unwrap(), (vec![next], 0));
        remove(&spool, floor.lane_epoch()).unwrap();
        remove(&spool, floor.lane_epoch()).unwrap();
        assert!(load_all(&spool).unwrap().is_empty());
    }
}
