//! Step 3 of the original Taira network's cut: the snapshot at A+1, on disk but unsigned.
//!
//! [`write_cut_snapshot`] accepts one payload only: the one that operation 4 names, over a store
//! that holds the boundary file, A+2 and the native-context record of A+1. A restore reads that
//! record. The function makes the same checks and the same files as the ordinary writer, less the
//! signature. It reads no key and signs nothing.
//!
//! A start ignores a generation without `snapshot.sig`, so the unsigned files admit nothing.
//! The `current` pointer stays where it is: a start selects the newest signed generation.
//!
//! The generation becomes visible in one rename. A repeated call after a crash completes it with
//! the same bytes. An existing generation is compared and never replaced.

use super::{
    DurableSnapshotGeometryCheckpoint, EmergencyFastSnapshotManifestV1, SNAPSHOT_DIGEST_FILE_NAME,
    SNAPSHOT_DIGEST_MAX_BYTES, SNAPSHOT_FAST_MANIFEST_FILE_NAME, SNAPSHOT_FAST_MANIFEST_MAX_BYTES,
    SNAPSHOT_FAST_MANIFEST_VERSION, SNAPSHOT_FILE_NAME, SNAPSHOT_GENERATIONS_DIR_NAME,
    SNAPSHOT_MERKLE_FILE_NAME, SNAPSHOT_PUBLICATION_LOCK, SNAPSHOT_SIGNATURE_FILE_NAME,
    SnapshotMerkleMetadata, bind_snapshot_file_handle, create_generation_artifact,
    direct_snapshot_directory_identity, geometry_checkpoint_from_snapshot,
    snapshot_bundle_auth_digest, snapshot_merkle_max_bytes, sync_snapshot_directory,
    validate_snapshot_json_resources,
};
use crate::{
    execution_attempt::ExecutionAttemptError,
    kura::{
        Kura,
        taira_append::{TairaAppendError, TairaCutStep, VerifiedTairaCut},
    },
};
use iroha_allocation::AllocationBudget;
use iroha_config::parameters::actual::SnapshotResourcePolicy;
use iroha_data_model::sumeragi_finality::pq::TAIRA_CHAIN_ID_V1;
use norito::{codec::Encode as _, json};
use sha2::{Digest as _, Sha256};
use std::{
    io::ErrorKind,
    num::NonZeroUsize,
    path::{Path, PathBuf},
};

/// Limits of the seat's own snapshot configuration. A start applies the same ones.
#[derive(Clone, Copy, Debug)]
pub struct TairaCutSnapshotBounds {
    /// Configured Merkle chunk size. Another value makes the start refuse the generation.
    pub merkle_chunk_size_bytes: NonZeroUsize,
    /// Configured maximum payload size.
    pub max_payload_bytes: NonZeroUsize,
    /// Configured decoder limits.
    pub resource_policy: SnapshotResourcePolicy,
}

/// The four files of the snapshot at A+1. `snapshot.sig` is still missing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnsignedTairaSnapshot {
    /// Final directory of the generation.
    pub directory: PathBuf,
    /// SHA-256 of the payload, which is also the directory name.
    pub payload_sha256: [u8; 32],
    /// The 32 bytes that the seat's snapshot key signs. The signature belongs into
    /// `snapshot.sig` in lowercase hexadecimal digits without a line end.
    pub signing_digest: [u8; 32],
    /// Whether this call wrote the files.
    pub step: TairaCutStep,
}

/// Refusal of step 3. No generation is published by a refused call.
#[derive(Debug, thiserror::Error)]
pub enum TairaCutSnapshotError {
    /// Step 2 is missing, or the store was opened for another cut.
    #[error("the store was not opened with the boundary file of this cut")]
    Boundary,
    /// Step 1 is missing, or the store has moved on.
    #[error("the store does not end with the verified A+1 and A+2")]
    Successor,
    /// The payload is not a State of this network at A+1 within the configured limits.
    #[error("snapshot payload at A+1: {0}")]
    Payload(String),
    /// Step 1b is missing, or the store holds another record of A+1. A restore would fail.
    #[error("execution record of A+1: {0}")]
    Context(String),
    /// The certified history or operation 4 does not cover this payload.
    #[error("snapshot evidence at A+1: {0}")]
    Evidence(String),
    /// Local memory did not suffice for the verification. The call can be repeated.
    #[error("snapshot verification at A+1 is deferred: {0}")]
    Deferred(String),
    /// The files could not be written, or other files are already there.
    #[error("snapshot publication at A+1: {0}")]
    Publication(String),
}

use TairaCutSnapshotError as Error;
type Result<T> = std::result::Result<T, Error>;

fn payload_error(error: impl core::fmt::Display) -> Error {
    Error::Payload(error.to_string())
}

fn publication(path: &Path) -> impl Fn(&dyn core::fmt::Display) -> Error + '_ {
    move |error| Error::Publication(format!("{}: {error}", path.display()))
}

/// The boundary file and both new blocks must be in the store before the snapshot.
fn check_store(kura: &Kura, cut: &VerifiedTairaCut) -> Result<()> {
    if kura.taira_encoding_boundary() != Some(cut.boundary()) {
        return Err(Error::Boundary);
    }
    let journal = kura
        .exact_replay_boundary()
        .map_err(|error| Error::Evidence(error.to_string()))?;
    if journal.hashes != cut.hashes() {
        return Err(Error::Successor);
    }
    Ok(())
}

/// The ordinary writer's checks of the bytes, and the identity of the cut.
fn check_payload(
    cut: &VerifiedTairaCut,
    payload: &[u8],
    bounds: TairaCutSnapshotBounds,
) -> Result<DurableSnapshotGeometryCheckpoint> {
    if payload.len() > bounds.max_payload_bytes.get() {
        return Err(payload_error("larger than the configured maximum"));
    }
    let summary =
        validate_snapshot_json_resources(payload, bounds.resource_policy).map_err(payload_error)?;
    if !summary.has_space_directory_manifests {
        return Err(payload_error("no space directory manifest section"));
    }
    let checkpoint = geometry_checkpoint_from_snapshot(payload).map_err(payload_error)?;
    if checkpoint.chain_id.as_ref() != TAIRA_CHAIN_ID_V1
        || checkpoint.network_id != cut.boundary().network
    {
        return Err(payload_error("another network"));
    }
    // Heights 1 to A+1. This also fixes the height and the tip.
    let executed = cut.hashes().split_last().map(|(_, executed)| executed);
    if executed != Some(checkpoint.block_hashes.as_slice()) {
        return Err(payload_error("not the State after A+1 of this cut"));
    }
    Ok(checkpoint)
}

/// Step 3: write the snapshot at A+1 into the seat's snapshot store, without a signature.
///
/// `kura` is the seat's own store after steps 1, 1b and 2, opened in strict mode with its
/// commissioned archive and foundation checkpoint. It keeps the store locked meanwhile. The
/// parent folder of `store_dir` must exist.
///
/// # Errors
/// Refuses a store without the boundary file, without A+2 or without A+1's signed
/// native-context record, a payload other than the one that operation 4 names, incomplete
/// evidence, and a generation with other files. Nothing is written before all of these checks
/// have passed.
pub fn write_cut_snapshot(
    kura: &Kura,
    cut: &VerifiedTairaCut,
    payload: &[u8],
    store_dir: &Path,
    bounds: TairaCutSnapshotBounds,
    budget: &AllocationBudget,
) -> Result<UnsignedTairaSnapshot> {
    check_store(kura, cut)?;
    let checkpoint = check_payload(cut, payload, bounds)?;
    cut.check_context(kura, budget)
        .map_err(|error| match error {
            TairaAppendError::Local { .. } => Error::Deferred(error.to_string()),
            _ => Error::Context(error.to_string()),
        })?;
    checkpoint
        .native_tip
        .verify_taira_write(
            budget,
            &checkpoint.chain_id,
            &checkpoint.network_id,
            &checkpoint.block_hashes,
            kura,
        )
        .map_err(|error| match error {
            ExecutionAttemptError::Rejected(reason) => Error::Evidence(reason),
            ExecutionAttemptError::Deferred(reason) => Error::Deferred(format!("{reason:?}")),
        })?;
    let bundle = UnsignedBundle::new(payload, &checkpoint, bounds.merkle_chunk_size_bytes)?;
    kura.verify_taira_migration_snapshot(checkpoint.height, checkpoint.block_hash, bundle.sha256)
        .map_err(Error::Evidence)?;
    bundle.publish(store_dir)
}

/// The exact bytes of one generation, less its signature.
struct UnsignedBundle<'a> {
    sha256: [u8; 32],
    name: String,
    payload: &'a [u8],
    digest_line: Vec<u8>,
    manifest: Vec<u8>,
    merkle: Vec<u8>,
    merkle_limit: u64,
}

impl<'a> UnsignedBundle<'a> {
    fn new(
        payload: &'a [u8],
        checkpoint: &DurableSnapshotGeometryCheckpoint,
        merkle_chunk_size: NonZeroUsize,
    ) -> Result<Self> {
        let payload_len = u64::try_from(payload.len()).map_err(payload_error)?;
        let sha256: [u8; 32] = Sha256::digest(payload).into();
        let name = hex::encode(sha256);
        let manifest = EmergencyFastSnapshotManifestV1 {
            version: SNAPSHOT_FAST_MANIFEST_VERSION,
            payload_len,
            chain_id: checkpoint.chain_id.clone(),
            network_id: checkpoint.network_id,
            committed_height: checkpoint.height,
            tip_hash: checkpoint.block_hash,
            sccp_policy_hash: checkpoint.sccp_policy_hash,
        };
        manifest.validate().map_err(Error::Payload)?;
        let merkle = json::to_json(&SnapshotMerkleMetadata::from_bytes(
            payload,
            merkle_chunk_size,
        ))
        .map_err(payload_error)?
        .into_bytes();
        Ok(Self {
            sha256,
            digest_line: format!("{name}\n").into_bytes(),
            name,
            payload,
            manifest: manifest.encode(),
            merkle,
            merkle_limit: snapshot_merkle_max_bytes(payload_len, merkle_chunk_size),
        })
    }

    /// Name, bytes and size limit of each file.
    fn files(&self) -> [(&'static str, &[u8], u64); 4] {
        [
            (
                SNAPSHOT_FILE_NAME,
                self.payload,
                u64::try_from(self.payload.len()).unwrap_or(u64::MAX),
            ),
            (
                SNAPSHOT_DIGEST_FILE_NAME,
                &self.digest_line,
                SNAPSHOT_DIGEST_MAX_BYTES,
            ),
            (
                SNAPSHOT_FAST_MANIFEST_FILE_NAME,
                &self.manifest,
                SNAPSHOT_FAST_MANIFEST_MAX_BYTES,
            ),
            (SNAPSHOT_MERKLE_FILE_NAME, &self.merkle, self.merkle_limit),
        ]
    }

    /// Fixed name, so that a repeated call finds the rest of an interrupted one. A start and the
    /// generation cleanup accept only digest names and pass over it.
    fn staging_name(&self) -> String {
        format!(".taira-cut-{}", self.name)
    }

    fn publish(&self, store_dir: &Path) -> Result<UnsignedTairaSnapshot> {
        let _publication = SNAPSHOT_PUBLICATION_LOCK.lock();
        let generations = store_dir.join(SNAPSHOT_GENERATIONS_DIR_NAME);
        let refuse = publication(&generations);
        for directory in [store_dir, generations.as_path()] {
            durable_directory(directory).map_err(|error| refuse(&error))?;
        }
        let store_identity =
            direct_snapshot_directory_identity(store_dir).map_err(|error| refuse(&error))?;
        let identity =
            direct_snapshot_directory_identity(&generations).map_err(|error| refuse(&error))?;
        let directory = generations.join(&self.name);
        let step = match std::fs::symlink_metadata(&directory) {
            Ok(_) => TairaCutStep::AlreadyPresent,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                self.write_generation(&generations)?;
                TairaCutStep::Written
            }
            Err(error) => return Err(refuse(&error)),
        };
        self.verify_generation(&directory)?;
        // A crash can follow the rename and precede these.
        sync_snapshot_directory(&generations, identity).map_err(|error| refuse(&error))?;
        sync_snapshot_directory(store_dir, store_identity).map_err(|error| refuse(&error))?;
        Ok(UnsignedTairaSnapshot {
            directory,
            payload_sha256: self.sha256,
            signing_digest: snapshot_bundle_auth_digest(&self.sha256, &self.manifest),
            step,
        })
    }

    fn write_generation(&self, generations: &Path) -> Result<()> {
        let staging = generations.join(self.staging_name());
        let refuse = publication(&staging);
        self.clear_staging(&staging)?;
        private_directory()
            .create(&staging)
            .map_err(|error| refuse(&error))?;
        let identity =
            direct_snapshot_directory_identity(&staging).map_err(|error| refuse(&error))?;
        for (name, bytes, limit) in self.files() {
            create_generation_artifact(&staging, identity, name, bytes, limit)
                .map_err(|error| refuse(&error))?;
        }
        sync_snapshot_directory(&staging, identity).map_err(|error| refuse(&error))?;
        // The seats run Linux. The ordinary writer has another primitive for Windows.
        #[cfg(windows)]
        let published = Err(std::io::Error::from(ErrorKind::Unsupported));
        #[cfg(not(windows))]
        let published =
            super::publish_generation_directory_noreplace(generations, &staging, &self.name);
        published.map_err(|error: std::io::Error| refuse(&error))
    }

    /// Remove what an interrupted call left. Anything that this step does not write is refused.
    fn clear_staging(&self, staging: &Path) -> Result<()> {
        let refuse = publication(staging);
        match std::fs::symlink_metadata(staging) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(refuse(&error)),
            Ok(_) => {}
        }
        direct_snapshot_directory_identity(staging).map_err(|error| refuse(&error))?;
        let mut paths = Vec::new();
        for entry in std::fs::read_dir(staging).map_err(|error| refuse(&error))? {
            let entry = entry.map_err(|error| refuse(&error))?;
            let kind = entry.file_type().map_err(|error| refuse(&error))?;
            let name = entry.file_name();
            if !kind.is_file() || !self.files().iter().any(|(ours, ..)| name == *ours) {
                return Err(refuse(&"unknown entry"));
            }
            paths.push(entry.path());
        }
        for path in paths {
            std::fs::remove_file(path).map_err(|error| refuse(&error))?;
        }
        std::fs::remove_dir(staging).map_err(|error| refuse(&error))
    }

    /// Require exactly these four files. A signature that is already there stays as it is.
    fn verify_generation(&self, directory: &Path) -> Result<()> {
        let refuse = publication(directory);
        direct_snapshot_directory_identity(directory).map_err(|error| refuse(&error))?;
        for entry in std::fs::read_dir(directory).map_err(|error| refuse(&error))? {
            let name = entry.map_err(|error| refuse(&error))?.file_name();
            if name != SNAPSHOT_SIGNATURE_FILE_NAME
                && !self.files().iter().any(|(ours, ..)| name == *ours)
            {
                return Err(refuse(&"unknown entry"));
            }
        }
        for (name, bytes, limit) in self.files() {
            let expected: [u8; 32] = Sha256::digest(bytes).into();
            let found = bind_snapshot_file_handle(&directory.join(name), limit)
                .map_err(|error| refuse(&error))?
                .ok_or_else(|| refuse(&format!("{name} is missing")))?;
            if usize::try_from(found.len).ok() != Some(bytes.len())
                || found.bytes_sha256 != Some(expected)
            {
                return Err(refuse(&format!("{name} holds other bytes")));
            }
        }
        Ok(())
    }
}

/// Create a missing folder and make its name durable. An existing one is synced as well,
/// because a crash can have followed its creation.
fn durable_directory(path: &Path) -> std::io::Result<()> {
    if let Err(error) = private_directory().create(path)
        && error.kind() != ErrorKind::AlreadyExists
    {
        return Err(error);
    }
    // The seats run Linux. Windows cannot sync a folder through a file handle.
    #[cfg(not(windows))]
    {
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        std::fs::File::open(parent)?.sync_all()?;
    }
    Ok(())
}

fn private_directory() -> std::fs::DirBuilder {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder
}

#[cfg(test)]
mod tests {
    use super::{
        super::{
            CapturedStateSnapshot, SNAPSHOT_CURRENT_FILE_NAME, signed_generation_manifest,
            tests::{
                authenticate_native_snapshot, snapshot_read_budget_for_testing,
                strict_snapshot_read_for_custody_test,
            },
            try_write_snapshot, verify_signature_hex,
        },
        *,
    };
    use crate::{
        kura::{
            taira_append::{
                CertifiedContext,
                tests::{Export, Run, evidence, store_first_record},
            },
            taira_fixture::{Startup, configured_kura, store_adopted_journal},
        },
        query::native_context_archive::NativeContextArchive,
        state::{World, native_execution_tip::taira_fixture::AdoptedTairaStore},
        sumeragi::{
            certified_chain::taira_suffix_fixture::PARENT_WORLD,
            test_chain::{CertifiedTestChain, TestChainConfig},
        },
    };
    use iroha_crypto::{Algorithm, Hash, KeyPair, Signature};
    use iroha_data_model::sumeragi_finality::taira_history::migration::TairaMigrationEvidenceV1;
    use std::{collections::BTreeMap, sync::Arc};

    const CHUNK: NonZeroUsize = NonZeroUsize::new(1024).unwrap();

    fn bounds() -> TairaCutSnapshotBounds {
        TairaCutSnapshotBounds {
            merkle_chunk_size_bytes: CHUNK,
            max_payload_bytes: iroha_config::parameters::defaults::snapshot::MAX_PAYLOAD_BYTES,
            resource_policy: SnapshotResourcePolicy::default(),
        }
    }

    /// An ordinary chain of two blocks. Its payload is good for every step after the evidence.
    fn ordinary_chain() -> CertifiedTestChain {
        let mut world = World::new();
        crate::runtime::keyed_state::install_for_test(&mut world);
        let mut chain = CertifiedTestChain::start(TestChainConfig::new(world, 1_000)).unwrap();
        chain.commit(Vec::new());
        chain
    }

    fn payload(state: &crate::state::State) -> Vec<u8> {
        let captured = CapturedStateSnapshot::capture(state).unwrap();
        captured.as_json().as_bytes().to_vec()
    }

    fn files(directory: &Path) -> BTreeMap<String, Vec<u8>> {
        std::fs::read_dir(directory)
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                (
                    entry.file_name().into_string().unwrap(),
                    std::fs::read(entry.path()).unwrap(),
                )
            })
            .collect()
    }

    fn names(directory: &Path) -> Vec<String> {
        let mut names = std::fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect::<Vec<_>>();
        names.sort();
        names
    }

    /// The seat signs `signing_digest` elsewhere. With that signature the generation is the one
    /// that the ordinary writer makes, and a start can select it. Without it, a start cannot.
    #[test]
    fn the_unsigned_files_are_those_of_the_ordinary_writer() {
        let chain = ordinary_chain();
        let home = tempfile::tempdir().unwrap();
        let (ordinary, ours) = (home.path().join("ordinary"), home.path().join("ours"));
        let key = KeyPair::from_seed(vec![9; 32], Algorithm::Ed25519);
        try_write_snapshot(chain.state(), &ordinary, &key, CHUNK).unwrap();

        let payload = payload(chain.state());
        let checkpoint = geometry_checkpoint_from_snapshot(&payload).unwrap();
        let bundle = UnsignedBundle::new(&payload, &checkpoint, CHUNK).unwrap();
        let written = bundle.publish(&ours).unwrap();
        assert_eq!(written.step, TairaCutStep::Written);
        assert_eq!(names(&ours), [SNAPSHOT_GENERATIONS_DIR_NAME]);
        assert!(!ours.join(SNAPSHOT_CURRENT_FILE_NAME).exists());
        assert_eq!(
            names(&ours.join(SNAPSHOT_GENERATIONS_DIR_NAME)),
            [hex::encode(written.payload_sha256)]
        );

        let mut signed = files(
            &ordinary
                .join(SNAPSHOT_GENERATIONS_DIR_NAME)
                .join(hex::encode(written.payload_sha256)),
        );
        let signature = signed.remove(SNAPSHOT_SIGNATURE_FILE_NAME).unwrap();
        assert_eq!(files(&written.directory), signed);
        verify_signature_hex(
            std::str::from_utf8(&signature).unwrap(),
            &written.signing_digest,
            key.public_key(),
        )
        .unwrap();

        assert!(signed_generation_manifest(&written.directory, key.public_key()).is_none());
        let path = written.directory.join(SNAPSHOT_SIGNATURE_FILE_NAME);
        std::fs::write(&path, &signature).unwrap();
        let manifest = signed_generation_manifest(&written.directory, key.public_key()).unwrap();
        assert_eq!(manifest.committed_height, 2);
        // A later call leaves the signature alone.
        let again = bundle.publish(&ours).unwrap();
        assert_eq!(again.step, TairaCutStep::AlreadyPresent);
        assert_eq!(again.signing_digest, written.signing_digest);
        assert_eq!(std::fs::read(path).unwrap(), signature);
    }

    #[test]
    fn a_repeated_call_completes_every_interrupted_one_with_the_same_files() {
        let chain = ordinary_chain();
        let payload = payload(chain.state());
        let checkpoint = geometry_checkpoint_from_snapshot(&payload).unwrap();
        let bundle = UnsignedBundle::new(&payload, &checkpoint, CHUNK).unwrap();
        let home = tempfile::tempdir().unwrap();
        let whole = bundle.publish(&home.path().join("whole")).unwrap();
        let expected = files(&whole.directory);
        assert_eq!(expected.len(), 4);

        // Interrupted while file `count` was written, for each file, and before the rename.
        for count in 0..=4 {
            let store = home.path().join(format!("store-{count}"));
            let generations = store.join(SNAPSHOT_GENERATIONS_DIR_NAME);
            let staging = generations.join(bundle.staging_name());
            private_directory()
                .recursive(true)
                .create(&staging)
                .unwrap();
            for (index, (name, bytes, _)) in bundle.files().into_iter().enumerate().take(count + 1)
            {
                let length = if index < count { bytes.len() } else { 1 };
                std::fs::write(staging.join(name), &bytes[..length]).unwrap();
            }
            let written = bundle.publish(&store).unwrap();
            assert_eq!(written.step, TairaCutStep::Written, "{count}");
            assert_eq!(files(&written.directory), expected, "{count}");
            assert_eq!(names(&generations), [hex::encode(written.payload_sha256)]);
            let again = bundle.publish(&store).unwrap();
            assert_eq!(again.step, TairaCutStep::AlreadyPresent, "{count}");
            assert_eq!(files(&again.directory), expected, "{count}");
        }

        // Files of somebody else are neither removed nor replaced.
        let store = home.path().join("foreign");
        let staging = store
            .join(SNAPSHOT_GENERATIONS_DIR_NAME)
            .join(bundle.staging_name());
        private_directory()
            .recursive(true)
            .create(&staging)
            .unwrap();
        std::fs::write(staging.join("notes"), b"kept").unwrap();
        assert!(matches!(bundle.publish(&store), Err(Error::Publication(_))));
        assert_eq!(names(&staging), ["notes"]);
        for (name, change) in [
            (SNAPSHOT_FAST_MANIFEST_FILE_NAME, &b"other"[..]),
            (SNAPSHOT_FILE_NAME, &payload[1..]),
            ("notes", &b"unknown"[..]),
        ] {
            let path = whole.directory.join(name);
            std::fs::write(&path, change).unwrap();
            let refusal = bundle.publish(&home.path().join("whole"));
            assert!(matches!(refusal, Err(Error::Publication(_))), "{name}");
            assert_eq!(std::fs::read(&path).unwrap(), change);
            match expected.get(name) {
                Some(original) => std::fs::write(&path, original).unwrap(),
                None => std::fs::remove_file(&path).unwrap(),
            }
        }
        std::fs::remove_file(whole.directory.join(SNAPSHOT_MERKLE_FILE_NAME)).unwrap();
        assert!(matches!(
            bundle.publish(&home.path().join("whole")),
            Err(Error::Publication(_))
        ));
    }

    /// The unsigned files alone do not start a node. With a signature by the seat's key a restore
    /// accepts them, but only if the store also holds the execution record of the snapshot's last
    /// block. Before the cut's step 1b nobody has written that record into a seat's store.
    ///
    /// This is an ordinary chain. A State over the original archive cannot be restored here: the
    /// real records of heights 1 to 3 are not public and no State executed the fixture blocks.
    #[tokio::test]
    async fn a_state_is_restored_from_the_signed_files_only_with_the_record_of_its_last_block() {
        let mut chain = ordinary_chain();
        let home = tempfile::tempdir().unwrap();
        let store = home.path().join("snapshot");
        let payload = payload(chain.state());
        let checkpoint = geometry_checkpoint_from_snapshot(&payload).unwrap();
        let bundle = UnsignedBundle::new(&payload, &checkpoint, CHUNK).unwrap();
        let written = bundle.publish(&store).unwrap();
        // The certified successor, as A+2 is for A+1.
        chain.commit(Vec::new());

        let committed = chain.committed(2);
        let context = CertifiedContext {
            network: chain.network_id(),
            height: 2,
            block: committed.block().hash(),
            writes: committed.commitment().execution.ordinary_writes_root,
        };
        let root = chain.kura().store_root();
        let maximum = chain.kura().native_context_archive_max_bytes();
        let budget = snapshot_read_budget_for_testing();
        let read_record = || {
            NativeContextArchive::open_read_only(&root, budget.clone(), maximum)
                .unwrap()
                .read_exact(2, context.block)
        };
        let record = read_record().unwrap().as_slice().to_vec();
        // The record of a block that a State really executed passes the check of step 1b.
        context.check(&record, &budget).unwrap();

        let key = KeyPair::from_seed(vec![9; 32], Algorithm::Ed25519);
        let restore = || {
            strict_snapshot_read_for_custody_test(
                &store,
                chain.state(),
                chain.kura(),
                &key,
                &budget,
                &|_| Ok(()),
            )
        };
        assert!(restore().is_err(), "nobody has signed the files yet");
        let signature = Signature::try_new(key.private_key(), &written.signing_digest).unwrap();
        std::fs::write(
            written.directory.join(SNAPSHOT_SIGNATURE_FILE_NAME),
            hex::encode(signature.payload()),
        )
        .unwrap();

        let folder = root.join("native-contexts");
        let name = format!(
            "{:020}-{}.nrt",
            context.height,
            hex::encode(context.block.as_ref())
        );
        std::fs::remove_file(folder.join(name)).unwrap();
        assert!(read_record().is_err());
        assert!(restore().is_err(), "the record of the last block is needed");

        let step = context.store(&root, &record, maximum, &budget).unwrap();
        assert_eq!(step, TairaCutStep::Written);
        let mut restored = restore().expect("the store and the snapshot are complete");
        assert_eq!(restored.committed_height(), 2);
        authenticate_native_snapshot(chain.state(), &mut restored);
    }

    /// The order of the steps. Each refusal comes before the payload is looked at and
    /// before anything is written.
    #[test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    fn the_snapshot_waits_for_the_boundary_file_and_for_a_plus_2() {
        let store = AdoptedTairaStore::new(2, 1);
        let export = Export::new();
        let cut = export.verify(&Run::of(store.blocks.clone())).unwrap();
        let home = tempfile::tempdir().unwrap();
        let target = home.path().join("snapshot");
        let write = |kura: &Kura, cut: &VerifiedTairaCut| {
            let budget = store.state().ivm_execution_budget();
            write_cut_snapshot(kura, cut, b"", &target, bounds(), &budget).unwrap_err()
        };
        // No boundary file: the store was opened without a commissioned archive.
        let plain = Kura::blank_kura_for_testing();
        assert!(matches!(write(&plain, &cut), Error::Boundary));
        // The boundary file of another run.
        let other = export.verify(&export.run(7_101)).unwrap();
        assert!(matches!(write(store.kura(), &other), Error::Boundary));
        // The boundary file is there and A+1 as well, but not A+2.
        let (hashes, first) = (cut.hashes(), store.blocks[0].block.clone());
        let archive = store.archive.open(&store.pins).unwrap();
        let short = configured_kura(archive, hashes, &store.frames, Startup::Complete);
        store_adopted_journal(&short, &hashes[..4], &store.frames, &[first]);
        assert!(matches!(write(&short, &cut), Error::Successor));
        // With both in place the empty payload is the next refusal.
        assert!(matches!(write(store.kura(), &cut), Error::Payload(_)));
        assert!(!target.exists());
    }

    /// The store after steps 1 and 2, with these facts in place of the signed ones. No test holds
    /// the keys of the real committee, so only the four signatures are not checked.
    fn commissioned(
        store: &AdoptedTairaStore,
        cut: &VerifiedTairaCut,
        facts: TairaMigrationEvidenceV1,
    ) -> Arc<Kura> {
        let mut archive = store.archive.open(&store.pins).unwrap();
        archive.commission_unsigned_for_tests(facts);
        let kura = configured_kura(archive, cut.hashes(), &store.frames, Startup::Complete);
        let blocks = store
            .blocks
            .iter()
            .map(|entry| entry.block.clone())
            .collect::<Vec<_>>();
        store_adopted_journal(&kura, cut.hashes(), &store.frames, &blocks);
        kura
    }

    #[test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    fn the_payload_of_the_signed_facts_is_written_and_no_other() {
        let store = AdoptedTairaStore::new(2, 1);
        let cut = Export::new()
            .verify(&Run::of(store.blocks.clone()))
            .unwrap();
        let home = tempfile::tempdir().unwrap();
        let target = home.path().join("snapshot");
        let budget = store.state().ivm_execution_budget();
        let right = payload(store.state());
        let sha256: [u8; 32] = Sha256::digest(&right).into();
        // Every fixture block claims to have executed on this one World root.
        let world: [u8; 32] = Hash::new(PARENT_WORLD).into();
        let facts = TairaMigrationEvidenceV1 {
            published_source: world,
            published_target: world,
            target_snapshot: sha256,
            ..evidence(cut.facts())
        };
        let write = |facts: TairaMigrationEvidenceV1, recorded: bool| {
            let kura = commissioned(&store, &cut, facts);
            if recorded {
                store_first_record(&kura, &cut);
            }
            write_cut_snapshot(&kura, &cut, &right, &target, bounds(), &budget)
        };

        // Another payload, another A+2, and another World in the signed facts.
        let mut other = [facts; 4];
        other[0].target_snapshot[0] ^= 1;
        other[1].successor_block = cut.facts().first;
        other[2].successor_result[0] ^= 1;
        other[3].published_target[0] ^= 1;
        let reasons = [
            "differs from the commissioned payload",
            "differs from the signed migration facts",
            "differs from the signed migration facts",
            "published World",
        ];
        for (facts, reason) in other.into_iter().zip(reasons) {
            let refusal = write(facts, true).unwrap_err();
            assert!(
                matches!(&refusal, Error::Evidence(found) if found.contains(reason)),
                "{reason}: {refusal}"
            );
        }
        // Without A+1's record the snapshot could not be restored.
        assert!(matches!(write(facts, false), Err(Error::Context(_))));
        assert!(!target.exists(), "a refused call writes nothing");

        let written = write(facts, true).unwrap();
        assert_eq!(written.step, TairaCutStep::Written);
        assert_eq!(written.payload_sha256, sha256);
        let generations = target.join(SNAPSHOT_GENERATIONS_DIR_NAME);
        assert_eq!(written.directory, generations.join(hex::encode(sha256)));
        let found = files(&written.directory);
        assert_eq!(found[SNAPSHOT_FILE_NAME], right);
        assert!(!found.contains_key(SNAPSHOT_SIGNATURE_FILE_NAME));
        assert_eq!(found.len(), 4);
        // What the seat signs is computed from the written files alone.
        assert_eq!(
            written.signing_digest,
            snapshot_bundle_auth_digest(&sha256, &found[SNAPSHOT_FAST_MANIFEST_FILE_NAME])
        );
        let again = write(facts, true).unwrap();
        assert_eq!(again.step, TairaCutStep::AlreadyPresent);
        assert_eq!(files(&again.directory), found);
    }

    /// This store has no signed facts, so the walk ends at A, where it asks for them.
    #[test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    fn only_the_state_after_a_plus_1_reaches_the_certificate_and_it_is_required() {
        let store = AdoptedTairaStore::new(2, 1);
        let cut = Export::new()
            .verify(&Run::of(store.blocks.clone()))
            .unwrap();
        let home = tempfile::tempdir().unwrap();
        let target = home.path().join("snapshot");
        let write = |payload: &[u8], bounds| {
            let budget = store.state().ivm_execution_budget();
            write_cut_snapshot(store.kura(), &cut, payload, &target, bounds, &budget).unwrap_err()
        };
        let right = payload(store.state());
        assert!(matches!(write(&right, bounds()), Error::Context(_)));
        store_first_record(store.kura(), &cut);
        let refusal = write(&right, bounds());
        assert!(
            matches!(&refusal, Error::Evidence(reason) if reason.contains("uncommissioned")),
            "{refusal}"
        );
        // The State after A+2, another network, and damaged or oversized bytes.
        let later = payload(AdoptedTairaStore::new(2, 2).state());
        let foreign = payload(ordinary_chain().state());
        for wrong in [
            &later[..],
            &foreign[..],
            &right[..right.len() - 1],
            &b"{}"[..],
        ] {
            let refusal = write(wrong, bounds());
            assert!(matches!(refusal, Error::Payload(_)), "{refusal}");
        }
        let mut small = bounds();
        small.max_payload_bytes = NonZeroUsize::new(right.len() - 1).unwrap();
        assert!(matches!(write(&right, small), Error::Payload(_)));
        assert!(!target.exists());
    }
}
