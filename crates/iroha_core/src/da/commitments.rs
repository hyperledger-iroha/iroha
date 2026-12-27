//! DA commitment spool helpers.
//!
//! This module reads Torii-emitted `da-commitment-*.norito` files from the configured spool
//! directory and assembles a deterministic bundle ready to embed into a block payload.
use crate::da::ReplayFingerprint;
#[cfg(test)]
use crate::da::commitment_store::DaCommitmentStore;
#[cfg(test)]
use iroha_data_model::da::commitment::{DaCommitmentBundle, DaCommitmentRecord};
use iroha_data_model::da::types::StorageTicketId;
use iroha_model_base::topology::LaneId;
#[cfg(test)]
use norito::decode_from_bytes;
use std::path::PathBuf;
#[cfg(test)]
use std::{collections::BTreeMap, path::Path};
use thiserror::Error;
/// Errors encountered while loading DA commitment artefacts from disk.
#[derive(Debug, Error)]
pub enum DaSpoolError {
    /// Directory does not exist or cannot be read.
    #[error("failed to read DA spool directory `{path}`: {source}")]
    ReadDir {
        /// Path that failed.
        path: PathBuf,
        /// Source error from the filesystem.
        #[source]
        source: std::io::Error,
    },
    /// Failed to read a directory entry while scanning the spool.
    #[error("failed to read DA spool entry in `{path}`: {source}")]
    ReadEntry {
        /// Spool path being scanned.
        path: PathBuf,
        /// Source error from the filesystem.
        #[source]
        source: std::io::Error,
    },
    /// Failed to read a commitment file.
    #[error("failed to read DA commitment `{path}`: {source}")]
    ReadFile {
        /// Path that failed.
        path: PathBuf,
        /// Source error from the filesystem.
        #[source]
        source: std::io::Error,
    },
    /// Failed to decode a commitment file.
    #[error("failed to decode DA commitment `{path}`: {source}")]
    Decode {
        /// Path that failed.
        path: PathBuf,
        /// Source decode error.
        #[source]
        source: norito::core::Error,
    },
    /// Commitment filename does not contain the expected lane/epoch/sequence/ticket/fingerprint tuple.
    #[error("malformed DA commitment filename at {path}")]
    MalformedFilename {
        /// Path that failed.
        path: PathBuf,
    },
    /// Commitment filename tuple does not match the decoded commitment body.
    #[error(
        "DA commitment filename tuple {filename_lane:?}/{filename_epoch}/{filename_sequence}/{filename_ticket:?} mismatches body {record_lane:?}/{record_epoch}/{record_sequence}/{record_ticket:?} at {path}"
    )]
    FilenameMismatch {
        /// Path that failed.
        path: Box<std::path::Path>,
        /// Lane identifier parsed from the filename.
        filename_lane: LaneId,
        /// Epoch parsed from the filename.
        filename_epoch: u64,
        /// Sequence parsed from the filename.
        filename_sequence: u64,
        /// Storage ticket parsed from the filename.
        filename_ticket: StorageTicketId,
        /// Lane identifier decoded from the commitment body.
        record_lane: LaneId,
        /// Epoch decoded from the commitment body.
        record_epoch: u64,
        /// Sequence decoded from the commitment body.
        record_sequence: u64,
        /// Storage ticket decoded from the commitment body.
        record_ticket: StorageTicketId,
    },
    /// The same commitment body appeared under multiple replay fingerprints.
    #[error(
        "duplicate DA commitment fingerprint conflict for lane {lane:?} epoch {epoch} sequence {sequence}"
    )]
    DuplicateFingerprintConflict {
        /// Lane identifier that conflicted.
        lane: LaneId,
        /// Epoch that conflicted.
        epoch: u64,
        /// Sequence that conflicted.
        sequence: u64,
        /// Replay fingerprint first observed for this commitment body.
        expected: ReplayFingerprint,
        /// Replay fingerprint observed on the duplicate filename.
        observed: ReplayFingerprint,
    },
    /// Multiple commitment bodies claimed the same lane/epoch/sequence key.
    #[error("duplicate DA commitment key for lane {lane:?} epoch {epoch} sequence {sequence}")]
    DuplicateCommitmentKey {
        /// Lane identifier that conflicted.
        lane: LaneId,
        /// Epoch that conflicted.
        epoch: u64,
        /// Sequence that conflicted.
        sequence: u64,
    },
}
#[cfg(test)]
/// Load all DA commitment records from the spool directory.
///
/// Commitment-record files are filtered by filename (`da-commitment-*.norito`,
/// excluding `da-commitment-schedule-*` sidecar entries), checked against their
/// advertised lane/epoch/sequence/ticket tuple, decoded using Norito, sorted
/// deterministically, and wrapped into a [`DaCommitmentBundle`]. When the
/// directory is missing or no records are present, this returns `Ok(None)`.
///
/// # Errors
///
/// Returns a [`DaSpoolError`] if the spool directory or any matching commitment file cannot be
/// read, decoded, or matched against its advertised filename tuple.
pub fn load_commitment_bundle(
    spool_dir: &Path,
) -> Result<Option<DaCommitmentBundle>, DaSpoolError> {
    let mut records = Vec::new();
    let mut seen_bodies: BTreeMap<(u32, u64, u64), Vec<(DaCommitmentRecord, ReplayFingerprint)>> =
        BTreeMap::new();
    let mut seen_keys: BTreeMap<(u32, u64, u64), DaCommitmentRecord> = BTreeMap::new();
    let Some(dir_entries) = open_commitment_spool_dir(spool_dir)? else {
        return Ok(None);
    };
    let mut paths = Vec::new();
    for entry in dir_entries {
        let entry = entry.map_err(|source| DaSpoolError::ReadEntry {
            path: spool_dir.to_path_buf(),
            source,
        })?;
        let path = entry.path();
        if !is_da_commitment_file(&path)? {
            continue;
        }
        paths.push(path);
    }
    paths.sort();
    for path in paths {
        let bytes = read_regular_commitment_file(&path)?;
        let (filename_key, record) = decode_commitment_record(&bytes, &path)?;
        let duplicate_bodies = seen_bodies
            .entry((record.lane_id.as_u32(), record.epoch, record.sequence))
            .or_default();
        for (duplicate, expected) in duplicate_bodies.iter() {
            if duplicate == &record && *expected != filename_key.fingerprint {
                return Err(DaSpoolError::DuplicateFingerprintConflict {
                    lane: record.lane_id,
                    epoch: record.epoch,
                    sequence: record.sequence,
                    expected: *expected,
                    observed: filename_key.fingerprint,
                });
            }
        }
        duplicate_bodies.push((record.clone(), filename_key.fingerprint));
        let record_key = (record.lane_id.as_u32(), record.epoch, record.sequence);
        if seen_keys
            .insert(record_key, record.clone())
            .is_some_and(|previous| previous != record)
        {
            return Err(DaSpoolError::DuplicateCommitmentKey {
                lane: record.lane_id,
                epoch: record.epoch,
                sequence: record.sequence,
            });
        }
        records.push(record);
    }
    if records.is_empty() {
        return Ok(None);
    }
    records.sort();
    Ok(Some(DaCommitmentBundle::new(records)))
}
#[cfg(test)]
fn open_commitment_spool_dir(spool_dir: &Path) -> Result<Option<std::fs::ReadDir>, DaSpoolError> {
    let metadata = match std::fs::symlink_metadata(spool_dir) {
        Ok(metadata) => metadata,
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(DaSpoolError::ReadDir {
                path: spool_dir.to_path_buf(),
                source,
            });
        }
    };
    if !metadata.file_type().is_dir() {
        return Err(DaSpoolError::ReadDir {
            path: spool_dir.to_path_buf(),
            source: std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "DA commitment spool path is not a directory",
            ),
        });
    }
    std::fs::read_dir(spool_dir)
        .map(Some)
        .map_err(|source| DaSpoolError::ReadDir {
            path: spool_dir.to_path_buf(),
            source,
        })
}
#[cfg(test)]
fn read_regular_commitment_file(path: &Path) -> Result<Vec<u8>, DaSpoolError> {
    let metadata = std::fs::symlink_metadata(path).map_err(|source| DaSpoolError::ReadFile {
        path: path.to_path_buf(),
        source,
    })?;
    if !metadata.file_type().is_file() {
        return Err(DaSpoolError::ReadFile {
            path: path.to_path_buf(),
            source: std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "DA commitment artifact is not a regular file",
            ),
        });
    }
    let bytes = std::fs::read(path).map_err(|source| DaSpoolError::ReadFile {
        path: path.to_path_buf(),
        source,
    })?;
    revalidate_regular_commitment_file(path, &metadata, bytes.len())?;
    Ok(bytes)
}
#[cfg(test)]
fn revalidate_regular_commitment_file(
    path: &Path,
    metadata: &std::fs::Metadata,
    bytes_len: usize,
) -> Result<(), DaSpoolError> {
    let current_metadata =
        std::fs::symlink_metadata(path).map_err(|source| DaSpoolError::ReadFile {
            path: path.to_path_buf(),
            source,
        })?;
    if !current_metadata.file_type().is_file() {
        return Err(DaSpoolError::ReadFile {
            path: path.to_path_buf(),
            source: std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "DA commitment artifact changed to a non-regular file while reading",
            ),
        });
    }
    if current_metadata.len() != metadata.len()
        || u64::try_from(bytes_len).ok() != Some(metadata.len())
    {
        return Err(DaSpoolError::ReadFile {
            path: path.to_path_buf(),
            source: std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "DA commitment artifact changed while reading",
            ),
        });
    }
    Ok(())
}
#[cfg(test)]
/// Load commitments from disk and build an in-memory index for query paths.
///
/// Returns an empty store if no commitments are present. See
/// [`load_commitment_bundle`] for error semantics.
///
/// # Errors
///
/// Propagates [`DaSpoolError`] when the spool directory cannot be read.
pub fn load_commitment_store(spool_dir: &Path) -> Result<DaCommitmentStore, DaSpoolError> {
    load_commitment_bundle(spool_dir)?.map_or_else(
        || Ok(DaCommitmentStore::default()),
        |bundle| Ok(DaCommitmentStore::from_bundle(bundle.commitments())),
    )
}
#[cfg(test)]
fn is_da_commitment_file(path: &Path) -> Result<bool, DaSpoolError> {
    let Some(name) = path.file_name() else {
        return Ok(false);
    };
    if let Some(name) = name.to_str() {
        return Ok(name.starts_with("da-commitment-")
            && !name.starts_with("da-commitment-schedule-")
            && name.ends_with(".norito"));
    }
    if non_utf8_artifact_name_matches(name, b"da-commitment-schedule-", b".norito") {
        return Ok(false);
    }
    if non_utf8_artifact_name_matches(name, b"da-commitment-", b".norito") {
        return Err(malformed_filename(path));
    }
    Ok(false)
}
#[cfg(test)]
#[cfg(unix)]
fn non_utf8_artifact_name_matches(name: &std::ffi::OsStr, prefix: &[u8], suffix: &[u8]) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let bytes = name.as_bytes();
    bytes.starts_with(prefix) && bytes.ends_with(suffix)
}
#[cfg(all(test, not(unix)))]
fn non_utf8_artifact_name_matches(_name: &std::ffi::OsStr, _prefix: &[u8], _suffix: &[u8]) -> bool {
    false
}
#[cfg(test)]
#[derive(Clone, Copy)]
struct CommitmentFileKey {
    lane_id: LaneId,
    epoch: u64,
    sequence: u64,
    storage_ticket: StorageTicketId,
    fingerprint: ReplayFingerprint,
}
#[cfg(test)]
fn parse_commitment_file_key(path: &Path) -> Result<CommitmentFileKey, DaSpoolError> {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return Err(malformed_filename(path));
    };
    let Some(rest) = name
        .strip_prefix("da-commitment-")
        .and_then(|name| name.strip_suffix(".norito"))
    else {
        return Err(malformed_filename(path));
    };
    let mut fields = rest.split('-');
    let Some(lane_hex) = fields.next() else {
        return Err(malformed_filename(path));
    };
    let Some(epoch_hex) = fields.next() else {
        return Err(malformed_filename(path));
    };
    let Some(sequence_hex) = fields.next() else {
        return Err(malformed_filename(path));
    };
    let Some(ticket_hex) = fields.next() else {
        return Err(malformed_filename(path));
    };
    let Some(fingerprint_hex) = fields.next() else {
        return Err(malformed_filename(path));
    };
    if fields.next().is_some() {
        return Err(malformed_filename(path));
    }
    let lane_id = parse_fixed_hex_u32(lane_hex, 8, path).map(LaneId::new)?;
    let epoch = parse_fixed_hex_u64(epoch_hex, 16, path)?;
    let sequence = parse_fixed_hex_u64(sequence_hex, 16, path)?;
    let storage_ticket = StorageTicketId::new(parse_fixed_hex_32(ticket_hex, path)?);
    let fingerprint = ReplayFingerprint::from(parse_fixed_hex_32(fingerprint_hex, path)?);
    Ok(CommitmentFileKey {
        lane_id,
        epoch,
        sequence,
        storage_ticket,
        fingerprint,
    })
}
#[cfg(test)]
fn parse_fixed_hex_u32(value: &str, width: usize, path: &Path) -> Result<u32, DaSpoolError> {
    if value.len() != width || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(malformed_filename(path));
    }
    u32::from_str_radix(value, 16).map_err(|_| malformed_filename(path))
}
#[cfg(test)]
fn parse_fixed_hex_u64(value: &str, width: usize, path: &Path) -> Result<u64, DaSpoolError> {
    if value.len() != width || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(malformed_filename(path));
    }
    u64::from_str_radix(value, 16).map_err(|_| malformed_filename(path))
}
#[cfg(test)]
fn parse_fixed_hex_32(value: &str, path: &Path) -> Result<[u8; 32], DaSpoolError> {
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(malformed_filename(path));
    }
    let mut bytes = [0; 32];
    hex::decode_to_slice(value, &mut bytes).map_err(|_| malformed_filename(path))?;
    Ok(bytes)
}
#[cfg(test)]
fn malformed_filename(path: &Path) -> DaSpoolError {
    DaSpoolError::MalformedFilename {
        path: path.to_path_buf(),
    }
}
#[cfg(test)]
fn decode_commitment_record(
    data: &[u8],
    path: &Path,
) -> Result<(CommitmentFileKey, DaCommitmentRecord), DaSpoolError> {
    let filename_key = parse_commitment_file_key(path)?;
    let record =
        decode_from_bytes::<DaCommitmentRecord>(data).map_err(|source| DaSpoolError::Decode {
            path: path.to_path_buf(),
            source,
        })?;
    if filename_key.lane_id != record.lane_id
        || filename_key.epoch != record.epoch
        || filename_key.sequence != record.sequence
        || filename_key.storage_ticket != record.storage_ticket
    {
        return Err(DaSpoolError::FilenameMismatch {
            path: path.into(),
            filename_lane: filename_key.lane_id,
            filename_epoch: filename_key.epoch,
            filename_sequence: filename_key.sequence,
            filename_ticket: filename_key.storage_ticket,
            record_lane: record.lane_id,
            record_epoch: record.epoch,
            record_sequence: record.sequence,
            record_ticket: record.storage_ticket,
        });
    }
    Ok((filename_key, record))
}
#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Hash, Signature};
    use iroha_data_model::{
        da::{
            commitment::{DaCommitmentRecord, DaProofScheme, RetentionClass},
            types::{BlobDigest, StorageTicketId},
        },
        sorafs::pin_registry::ManifestDigest,
    };
    use iroha_model_base::topology::LaneId;
    use norito::to_bytes;
    use tempfile::tempdir;
    fn sample_record(lane: u32, seq: u64) -> DaCommitmentRecord {
        DaCommitmentRecord::new(
            LaneId::new(lane),
            1,
            seq,
            BlobDigest::new([0x11; 32]),
            ManifestDigest::new([0x22; 32]),
            DaProofScheme::SorafsPorBlake3,
            BlobDigest::new([0x33; 32]),
            Some(Hash::prehashed([0x55; 32])),
            RetentionClass::default(),
            StorageTicketId::new([0x66; 32]),
            Signature::try_from_bytes(&[0x77; 64])
                .expect("checked core DA commitment persistence signature fixture"),
        )
    }
    fn commitment_file_name(record: &DaCommitmentRecord, fingerprint: [u8; 32]) -> String {
        format!(
            "da-commitment-{lane:08x}-{epoch:016x}-{sequence:016x}-{ticket}-{fingerprint}.norito",
            lane = record.lane_id.as_u32(),
            epoch = record.epoch,
            sequence = record.sequence,
            ticket = hex::encode(record.storage_ticket.as_ref()),
            fingerprint = hex::encode(fingerprint)
        )
    }
    fn commitment_schedule_file_name(record: &DaCommitmentRecord, fingerprint: [u8; 32]) -> String {
        format!(
            "da-commitment-schedule-{lane:08x}-{epoch:016x}-{sequence:016x}-{ticket}-{fingerprint}.norito",
            lane = record.lane_id.as_u32(),
            epoch = record.epoch,
            sequence = record.sequence,
            ticket = hex::encode(record.storage_ticket.as_ref()),
            fingerprint = hex::encode(fingerprint)
        )
    }
    #[test]
    fn returns_none_for_missing_dir() {
        let missing = PathBuf::from("this-path-should-not-exist-da-spool");
        assert!(load_commitment_bundle(&missing).unwrap().is_none());
    }
    #[test]
    fn loads_and_sorts_commitments() {
        let dir = tempdir().expect("tempdir");
        let record_a = sample_record(2, 5);
        let record_b = sample_record(1, 1);
        let bytes_a = to_bytes(&record_a).expect("encode record a");
        let bytes_b = to_bytes(&record_b).expect("encode record b");
        let file_a = dir.path().join(commitment_file_name(&record_a, [0xaa; 32]));
        let file_b = dir.path().join(commitment_file_name(&record_b, [0xbb; 32]));
        std::fs::write(file_a, bytes_a).expect("write a");
        std::fs::write(file_b, bytes_b).expect("write b");
        let bundle = load_commitment_bundle(dir.path())
            .expect("load bundle")
            .expect("bundle present");
        assert_eq!(bundle.commitments().len(), 2);
        // Sorted by lane then sequence, so record_b should come first.
        assert_eq!(bundle.commitments()[0].lane_id, LaneId::new(1));
        assert_eq!(bundle.commitments()[0].sequence, 1);
    }
    #[test]
    fn ignores_commitment_schedule_sidecars() {
        let dir = tempdir().expect("tempdir");
        let record = sample_record(1, 1);
        let schedule_path = dir
            .path()
            .join(commitment_schedule_file_name(&record, [0x12; 32]));
        std::fs::write(&schedule_path, b"schedule bytes are not commitment records")
            .expect("write schedule sidecar");
        assert!(
            load_commitment_bundle(dir.path())
                .expect("load schedule-only spool")
                .is_none(),
            "schedule-only spools should not look like commitment work"
        );
        let record_path = dir.path().join(commitment_file_name(&record, [0x13; 32]));
        std::fs::write(record_path, to_bytes(&record).expect("encode record"))
            .expect("write commitment record");
        let bundle = load_commitment_bundle(dir.path())
            .expect("load bundle")
            .expect("bundle present");
        assert_eq!(bundle.commitments(), vec![record]);
        assert!(
            schedule_path.exists(),
            "sidecar should be left for its owner"
        );
    }
    #[test]
    fn commitment_store_builds_from_spool() {
        let dir = tempdir().expect("tempdir");
        let record = sample_record(1, 1);
        let path = dir.path().join(commitment_file_name(&record, [0xcc; 32]));
        let bytes = to_bytes(&record).expect("encode");
        std::fs::write(&path, bytes).expect("write");
        let store = load_commitment_store(dir.path()).expect("load store");
        let fetched = store
            .get_by_lane_epoch_sequence(1, 1, 1)
            .expect("commitment present");
        assert_eq!(fetched.commitment.storage_ticket, record.storage_ticket);
    }
    #[test]
    fn commitment_bundle_rejects_corrupt_entries() {
        let dir = tempdir().expect("tempdir");
        let record = sample_record(1, 1);
        let bytes = to_bytes(&record).expect("encode record");
        let valid_path = dir.path().join(commitment_file_name(&record, [0xdd; 32]));
        let mut corrupt_record = sample_record(1, 2);
        corrupt_record.storage_ticket = record.storage_ticket;
        let corrupt_path = dir
            .path()
            .join(commitment_file_name(&corrupt_record, [0xee; 32]));
        std::fs::write(valid_path, bytes).expect("write valid");
        std::fs::write(corrupt_path, b"corrupt").expect("write corrupt");
        assert!(
            matches!(
                load_commitment_bundle(dir.path()),
                Err(DaSpoolError::Decode { .. })
            ),
            "corrupt commitment artifacts must reject the whole spool load"
        );
    }
    #[test]
    fn commitment_bundle_rejects_commitment_shaped_directory() {
        let dir = tempdir().expect("tempdir");
        let record = sample_record(1, 1);
        let path = dir.path().join(commitment_file_name(&record, [0x7a; 32]));
        std::fs::create_dir(&path).expect("create commitment-shaped directory");
        assert!(
            matches!(
                load_commitment_bundle(dir.path()),
                Err(DaSpoolError::ReadFile { path: observed, .. }) if observed == path
            ),
            "commitment-shaped non-files must reject the whole spool load"
        );
    }
    #[cfg(unix)]
    #[test]
    fn commitment_bundle_rejects_commitment_shaped_symlink() {
        use std::os::unix::fs::symlink;
        let dir = tempdir().expect("tempdir");
        let record = sample_record(1, 1);
        let target = dir.path().join("commitment-target.bin");
        std::fs::write(&target, to_bytes(&record).expect("encode record"))
            .expect("write target record");
        let path = dir.path().join(commitment_file_name(&record, [0x7a; 32]));
        symlink(&target, &path).expect("create commitment-shaped symlink");
        assert!(
            matches!(
                load_commitment_bundle(dir.path()),
                Err(DaSpoolError::ReadFile { path: observed, .. }) if observed == path
            ),
            "commitment-shaped symlinks must reject the whole spool load"
        );
    }
    #[cfg(unix)]
    #[test]
    fn commitment_bundle_rejects_spool_dir_symlink() {
        use std::os::unix::fs::symlink;
        let dir = tempdir().expect("tempdir");
        let target = dir.path().join("commitment-spool-target");
        std::fs::create_dir(&target).expect("create target directory");
        let spool = dir.path().join("commitment-spool-link");
        symlink(&target, &spool).expect("create commitment spool symlink");
        let err =
            load_commitment_bundle(&spool).expect_err("symlinked commitment spool must reject");
        match err {
            DaSpoolError::ReadDir {
                path: observed,
                source,
            } => {
                assert_eq!(observed, spool);
                assert_eq!(source.kind(), std::io::ErrorKind::InvalidData);
                assert!(
                    source.to_string().contains("spool path is not a directory"),
                    "unexpected error: {source}"
                );
            }
            other => panic!("unexpected error: {other:?}"),
        }
        assert!(
            std::fs::symlink_metadata(&spool)
                .expect("inspect spool symlink")
                .file_type()
                .is_symlink(),
            "failed load should leave spool symlink visible"
        );
        assert!(
            target.exists(),
            "spool symlink target should not be removed"
        );
    }
    #[test]
    fn commitment_read_revalidation_rejects_length_change() {
        let dir = tempdir().expect("tempdir");
        let record = sample_record(1, 1);
        let path = dir.path().join(commitment_file_name(&record, [0x7d; 32]));
        std::fs::write(&path, b"old").expect("write initial commitment");
        let metadata = std::fs::symlink_metadata(&path).expect("inspect initial commitment");
        std::fs::write(&path, b"new-longer").expect("replace commitment bytes");
        let err = revalidate_regular_commitment_file(&path, &metadata, 3)
            .expect_err("post-read length changes must reject DA commitment artifacts");
        match err {
            DaSpoolError::ReadFile {
                path: observed,
                source,
            } => {
                assert_eq!(observed, path);
                assert_eq!(source.kind(), std::io::ErrorKind::InvalidData);
                assert!(
                    source.to_string().contains("changed while reading"),
                    "unexpected revalidation error: {source}"
                );
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }
    #[cfg(unix)]
    #[test]
    fn commitment_read_revalidation_rejects_symlink_replacement() {
        use std::os::unix::fs::symlink;
        let dir = tempdir().expect("tempdir");
        let record = sample_record(1, 1);
        let path = dir.path().join(commitment_file_name(&record, [0x7e; 32]));
        std::fs::write(&path, b"old").expect("write initial commitment");
        let metadata = std::fs::symlink_metadata(&path).expect("inspect initial commitment");
        let target = dir.path().join("commitment-replacement-target");
        std::fs::write(&target, b"old").expect("write symlink target");
        std::fs::remove_file(&path).expect("remove inspected commitment");
        symlink(&target, &path).expect("replace commitment with symlink");
        let err = revalidate_regular_commitment_file(&path, &metadata, 3)
            .expect_err("post-read symlink replacement must reject DA commitment artifacts");
        match err {
            DaSpoolError::ReadFile {
                path: observed,
                source,
            } => {
                assert_eq!(observed, path);
                assert_eq!(source.kind(), std::io::ErrorKind::InvalidData);
                assert!(
                    source.to_string().contains("non-regular file"),
                    "unexpected revalidation error: {source}"
                );
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }
    #[cfg(unix)]
    #[test]
    fn commitment_file_matcher_rejects_non_utf8_commitment_shaped_filename() {
        use std::{ffi::OsString, os::unix::ffi::OsStringExt};
        let schedule_path = PathBuf::from(OsString::from_vec(
            b"da-commitment-schedule-\xFF.norito".to_vec(),
        ));
        assert!(
            !is_da_commitment_file(&schedule_path).expect("non-UTF8 schedule sidecar is ignored"),
            "schedule sidecars are owned by the schedule loader, not the commitment bundle loader"
        );
        let path = PathBuf::from(OsString::from_vec(b"da-commitment-\xFF.norito".to_vec()));
        let err = is_da_commitment_file(&path).expect_err("non-UTF8 shaped artifact rejects");
        match err {
            DaSpoolError::MalformedFilename { path: seen } => assert_eq!(seen, path),
            _ => panic!("expected malformed filename for non-UTF8 DA artifact, got {err:?}"),
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn commitment_bundle_rejects_non_utf8_commitment_shaped_filename() {
        use std::{ffi::OsString, os::unix::ffi::OsStringExt};
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join(PathBuf::from(OsString::from_vec(
            b"da-commitment-\xFF.norito".to_vec(),
        )));
        std::fs::write(&path, b"ignored").expect("write invalid utf8 filename");
        let err = load_commitment_bundle(dir.path()).expect_err("non-UTF8 DA artifact rejects");
        match err {
            DaSpoolError::MalformedFilename { path: seen } => assert_eq!(seen, path),
            _ => panic!("expected malformed filename for non-UTF8 DA artifact, got {err:?}"),
        }
    }
    #[test]
    fn commitment_bundle_rejects_malformed_filenames() {
        let dir = tempdir().expect("tempdir");
        let record = sample_record(1, 1);
        let bytes = to_bytes(&record).expect("encode record");
        let malformed_path = dir
            .path()
            .join("da-commitment-00000001-0000000000000001-0000000000000001.norito");
        std::fs::write(malformed_path, bytes).expect("write malformed filename record");
        assert!(
            matches!(
                load_commitment_bundle(dir.path()),
                Err(DaSpoolError::MalformedFilename { .. })
            ),
            "malformed commitment filenames must reject the whole spool load"
        );
    }
    #[test]
    fn commitment_bundle_rejects_filename_tuple_mismatches() {
        let dir = tempdir().expect("tempdir");
        let record = sample_record(1, 1);
        let bytes = to_bytes(&record).expect("encode record");
        let mut file_key = record.clone();
        file_key.sequence = 2;
        let mismatch_path = dir.path().join(commitment_file_name(&file_key, [0x99; 32]));
        std::fs::write(mismatch_path, bytes).expect("write mismatch record");
        assert!(
            matches!(
                load_commitment_bundle(dir.path()),
                Err(DaSpoolError::FilenameMismatch { .. })
            ),
            "commitment filename/body tuple mismatches must reject the whole spool load"
        );
    }
    #[test]
    fn commitment_bundle_rejects_filename_ticket_mismatches() {
        let dir = tempdir().expect("tempdir");
        let record = sample_record(1, 1);
        let bytes = to_bytes(&record).expect("encode record");
        let mut file_key = record.clone();
        file_key.storage_ticket = StorageTicketId::new([0x99; 32]);
        let mismatch_path = dir.path().join(commitment_file_name(&file_key, [0x88; 32]));
        std::fs::write(mismatch_path, bytes).expect("write ticket mismatch record");
        assert!(
            matches!(
                load_commitment_bundle(dir.path()),
                Err(DaSpoolError::FilenameMismatch { .. })
            ),
            "commitment filename/body ticket mismatches must reject the whole spool load"
        );
    }
    #[test]
    fn commitment_bundle_rejects_same_record_under_different_fingerprint() {
        let dir = tempdir().expect("tempdir");
        let record = sample_record(1, 1);
        let bytes = to_bytes(&record).expect("encode record");
        for fingerprint in [[0x45; 32], [0x44; 32]] {
            let path = dir.path().join(commitment_file_name(&record, fingerprint));
            std::fs::write(path, &bytes).expect("write duplicate-fingerprint record");
        }
        let err = load_commitment_bundle(dir.path())
            .expect_err("same commitment body under different fingerprints must reject");
        match err {
            DaSpoolError::DuplicateFingerprintConflict {
                lane,
                epoch,
                sequence,
                expected,
                observed,
            } => {
                assert_eq!(lane, record.lane_id);
                assert_eq!(epoch, record.epoch);
                assert_eq!(sequence, record.sequence);
                assert_eq!(expected, ReplayFingerprint::from([0x44; 32]));
                assert_eq!(observed, ReplayFingerprint::from([0x45; 32]));
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }
    #[test]
    fn commitment_bundle_rejects_duplicate_key_with_different_record() {
        let dir = tempdir().expect("tempdir");
        let record = sample_record(1, 1);
        let mut conflicting = sample_record(1, 1);
        conflicting.manifest_hash = ManifestDigest::new([0x23; 32]);
        conflicting.storage_ticket = StorageTicketId::new([0x67; 32]);
        let record_path = dir.path().join(commitment_file_name(&record, [0x46; 32]));
        let conflicting_path = dir
            .path()
            .join(commitment_file_name(&conflicting, [0x47; 32]));
        std::fs::write(record_path, to_bytes(&record).expect("encode record"))
            .expect("write record");
        std::fs::write(
            conflicting_path,
            to_bytes(&conflicting).expect("encode conflicting record"),
        )
        .expect("write conflicting record");
        let err = load_commitment_bundle(dir.path())
            .expect_err("duplicate commitment keys with different bodies must reject");
        assert!(matches!(
            err,
            DaSpoolError::DuplicateCommitmentKey {
                lane,
                epoch: 1,
                sequence: 1
            } if lane == record.lane_id
        ));
    }
}
