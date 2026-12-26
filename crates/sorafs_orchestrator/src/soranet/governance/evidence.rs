//! Portable evidence for a publication and a private archive of verified ones.
use super::{store::Profile, *};
use iroha_data_model::sumeragi_finality::{
    MAX_FINALITY_CHECKPOINT_BYTES, MAX_WORLD_STATE_SNAPSHOT_BYTES_V1, SumeragiFinalityCheckpoint,
    SumeragiFinalityVerifier, WorldStateSnapshotV1, native_world_schema_family_v1,
    world_state_value_hash_v1,
};
use iroha_fs::{FileIdentity, PrivateDirectory, PublishMode};
use std::{io, path::Path};

/// Largest encoded [`DirectoryEvidence`]. The World snapshot dominates it.
pub const MAX_DIRECTORY_EVIDENCE_BYTES: usize = MAX_WORLD_STATE_SNAPSHOT_BYTES_V1 + 8 * 1024 * 1024;
const MAX_ARCHIVED_BYTES: usize = MAX_DIRECTORY_EVIDENCE_BYTES + MAX_FINALITY_CHECKPOINT_BYTES;
// A stopped relay or client can catch up over this many publications.
const RETAINED: usize = 32;
const SUFFIX: &str = ".nrt";

fn invalid(error: impl std::fmt::Display) -> DirectoryError {
    io::Error::new(io::ErrorKind::InvalidData, error.to_string()).into()
}

/// Everything an untrusted mirror may supply for one publication. It proves
/// nothing until the reader's own finality verifier has certified the block.
#[derive(Clone, Debug, PartialEq, NoritoSerialize, NoritoDeserialize, norito::NoritoSchema)]
#[norito_schema(name = "sorafs_orchestrator::soranet::DirectoryEvidenceV1")]
pub struct DirectoryEvidence {
    height: u64,
    world: Vec<u8>,
    parameters: Parameters,
    head: Vec<u8>,
    snapshot: Vec<u8>,
}
impl DirectoryEvidence {
    /// Collect the evidence for a head approved in the World of block `height`.
    ///
    /// # Errors
    /// Refuses parameters that hold another head or belong to another World, and
    /// evidence above [`MAX_DIRECTORY_EVIDENCE_BYTES`].
    pub fn new(
        height: u64,
        world: &WorldStateSnapshotV1,
        parameters: Parameters,
        head: &DirectoryHead,
        snapshot: Vec<u8>,
    ) -> Result<Self, DirectoryError> {
        let approved = head.parameter()?;
        let value = world_state_value_hash_v1(&parameters).map_err(invalid)?;
        if parameters.custom().get(approved.id()) != Some(&approved)
            || !world
                .entries
                .iter()
                .any(|entry| entry.field_id == "world.parameters" && entry.value_hash == value)
        {
            return Err(DirectoryError::Commitment);
        }
        let evidence = Self {
            height,
            world: norito::encode_canonical(world).map_err(invalid)?,
            parameters,
            head: norito::encode_canonical(head).map_err(invalid)?,
            snapshot,
        };
        evidence.encode()?;
        Ok(evidence)
    }

    /// Encode for distribution.
    ///
    /// # Errors
    /// Refuses evidence above [`MAX_DIRECTORY_EVIDENCE_BYTES`].
    pub fn encode(&self) -> Result<Vec<u8>, DirectoryError> {
        let bytes = norito::encode_canonical(self).map_err(invalid)?;
        if bytes.len() > MAX_DIRECTORY_EVIDENCE_BYTES {
            return Err(DirectoryError::Policy);
        }
        Ok(bytes)
    }

    /// Decode bounded canonical evidence without trusting it.
    ///
    /// # Errors
    /// Refuses oversized, malformed and noncanonical input.
    pub fn decode(bytes: &[u8]) -> Result<Self, DirectoryError> {
        if bytes.len() > MAX_DIRECTORY_EVIDENCE_BYTES {
            return Err(DirectoryError::Policy);
        }
        norito::decode_canonical_with_limits(bytes, norito::canonical_decode_limits(bytes.len()))
            .map_err(invalid)
    }

    /// Block that the reader must certify independently.
    pub fn height(&self) -> u64 {
        self.height
    }

    /// Claimed publication number.
    ///
    /// # Errors
    /// Refuses a malformed head.
    pub fn epoch(&self) -> Result<u64, DirectoryError> {
        Ok(DirectoryHead::decode(&self.head)?.epoch)
    }

    fn open(&self, tip: VerifiedSumeragiBlock) -> Result<Opened, DirectoryError> {
        let world = WorldStateSnapshotV1::decode_bounded_canonical(&self.world).map_err(invalid)?;
        let schema = world.schema_hash;
        if tip.height() != self.height || !native_world_schema_family_v1().contains(&schema) {
            return Err(DirectoryError::Commitment);
        }
        Ok(Opened {
            world: world
                .authenticate(&tip)
                .map_err(|_| DirectoryError::Commitment)?,
            tip: Box::new(tip),
            schema,
            parameters: self.parameters.clone(),
            head: DirectoryHead::decode(&self.head)?,
            snapshot: self.snapshot.clone(),
        })
    }
}

/// Evidence whose block and World are authenticated.
struct Opened {
    /// On the heap: a verified block takes tens of kilobytes of every stack frame it crosses.
    tip: Box<VerifiedSumeragiBlock>,
    world: VerifiedWorldStateSnapshotV1,
    schema: iroha_crypto::Hash,
    parameters: Parameters,
    head: DirectoryHead,
    snapshot: Vec<u8>,
}
impl Opened {
    fn proof<'a>(&'a self, network: NetworkId, chain: &'a str) -> DirectoryProof<'a> {
        DirectoryProof {
            network,
            chain,
            schema: self.schema,
            minimum_height: self.tip.height(),
            tip: &self.tip,
            world: &self.world,
            parameters: &self.parameters,
        }
    }
}

#[derive(NoritoSerialize, NoritoDeserialize, norito::NoritoSchema)]
#[norito_schema(name = "sorafs_orchestrator::soranet::ArchivedDirectoryV1")]
struct Archived {
    checkpoint: Vec<u8>,
    evidence: DirectoryEvidence,
}

/// Identity of the newest archive entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArchiveVersion(u64, FileIdentity);

/// Verified publications of one network in an owner-private directory.
///
/// Whoever writes here has verified each finality checkpoint against a checkpoint
/// it already trusted. A reader trusts these checkpoints through the custody of the
/// directory, as it trusts its own keys, and repeats every other check. One process
/// may append while others read.
pub struct DirectoryArchive {
    root: PrivateDirectory,
    network: NetworkId,
    chain: String,
}
impl DirectoryArchive {
    /// Open the archive for an independently configured network.
    ///
    /// # Errors
    /// Refuses unsafe storage.
    pub fn open(
        path: impl AsRef<Path>,
        network: NetworkId,
        chain: impl Into<String>,
    ) -> Result<Self, DirectoryError> {
        Ok(Self {
            root: PrivateDirectory::open_or_create(path)?,
            network,
            chain: chain.into(),
        })
    }

    fn epochs(&self) -> Result<Vec<u64>, DirectoryError> {
        // Names are sorted, and each is a zero-padded publication number. A temporary
        // file of a concurrent or interrupted writer has another form.
        Ok(self
            .root
            .entries(4 * RETAINED)?
            .iter()
            .filter_map(|name| {
                let epoch = name.to_str()?.strip_suffix(SUFFIX)?;
                (epoch.len() == 20).then(|| epoch.parse().ok()).flatten()
            })
            .collect())
    }

    fn read(&self, epoch: u64) -> Result<(SumeragiFinalityCheckpoint, Opened), DirectoryError> {
        let bytes = self.root.read(name(epoch), MAX_ARCHIVED_BYTES)?;
        let archived: Archived = norito::decode_canonical_with_limits(
            &bytes,
            norito::canonical_decode_limits(bytes.len()),
        )
        .map_err(invalid)?;
        let checkpoint =
            SumeragiFinalityCheckpoint::decode_canonical(&archived.checkpoint).map_err(invalid)?;
        let opened = self.authenticate(&checkpoint, &archived.evidence)?;
        if opened.head.epoch != epoch {
            return Err(DirectoryError::Continuity);
        }
        Ok((checkpoint, opened))
    }

    fn authenticate(
        &self,
        checkpoint: &SumeragiFinalityCheckpoint,
        evidence: &DirectoryEvidence,
    ) -> Result<Opened, DirectoryError> {
        let (_, tip) = SumeragiFinalityVerifier::from_trusted_checkpoint_with_tip(
            checkpoint,
            &self.network,
            &self.chain,
        )
        .map_err(|_| DirectoryError::Commitment)?;
        evidence.open(tip)
    }

    /// Checkpoint of the newest recorded publication, for continuing finality
    /// verification without another trust decision.
    ///
    /// # Errors
    /// Refuses unsafe, damaged and foreign entries.
    pub fn checkpoint(&self) -> Result<Option<SumeragiFinalityCheckpoint>, DirectoryError> {
        self.epochs()?
            .last()
            .map(|epoch| Ok(self.read(*epoch)?.0))
            .transpose()
    }

    /// Verify and record evidence at a checkpoint that the caller has authenticated:
    /// the first publication, its successor, or a later proof of the newest one.
    /// Returns the publication number.
    ///
    /// # Errors
    /// Refuses invalid evidence, gaps, forks and rollback without changing the archive.
    pub fn record(
        &self,
        checkpoint: &SumeragiFinalityCheckpoint,
        evidence: DirectoryEvidence,
        now: i64,
    ) -> Result<u64, DirectoryError> {
        let opened = self.authenticate(checkpoint, &evidence)?;
        let epoch = opened.head.epoch;
        let previous = opened.head.previous;
        let chain = self.chain_at(opened, now)?;
        let epochs = self.epochs()?;
        if let Some(newest) = epochs.last() {
            let (_, prior) = self.read(*newest)?;
            self.chain_at(prior, now)?
                .checkpoint
                .verify_next(&chain.checkpoint, previous, true)?;
        }
        let bytes = norito::encode_canonical(&Archived {
            checkpoint: checkpoint.encode_canonical().map_err(invalid)?,
            evidence,
        })
        .map_err(invalid)?;
        self.root
            .write_atomic(name(epoch), &bytes, PublishMode::Replace)?;
        for expired in epochs.iter().rev().skip(RETAINED - 1) {
            self.root.remove_private(name(*expired))?;
        }
        Ok(epoch)
    }

    // A superseded snapshot may have expired since. It was valid when certified.
    fn chain_at(&self, opened: Opened, now: i64) -> Result<DirectoryChain, DirectoryError> {
        let certified = i64::try_from(opened.world.block_time_ms() / 1000)
            .map_err(|_| DirectoryError::Policy)?;
        DirectoryChain::from_finalized(
            opened.proof(self.network, &self.chain),
            opened.head.clone(),
            &opened.snapshot,
            now.min(certified),
        )
    }

    /// Identify the newest entry cheaply. It changes with every recorded proof.
    ///
    /// # Errors
    /// Refuses unsafe storage.
    pub fn version(&self) -> Result<Option<ArchiveVersion>, DirectoryError> {
        self.epochs()?
            .last()
            .map(|epoch| {
                let file = self.root.open_read(name(*epoch))?;
                Ok(ArchiveVersion(*epoch, FileIdentity::of(&file)?))
            })
            .transpose()
    }

    /// Reopen the durable checkpoint at `path` with the newest publication, verifying
    /// every archived one that it has not seen. Enrolls only when `path` does not exist.
    ///
    /// # Errors
    /// Refuses an empty archive, gaps, and all [`DirectoryStore`] failures.
    pub fn open_store(
        &self,
        path: impl AsRef<Path>,
        now: i64,
    ) -> Result<DirectoryStore, DirectoryError> {
        let path = path.as_ref();
        match PrivateDirectory::open(path) {
            Ok(root) => {
                let (profile, prior) = Profile::reopen(root)?;
                return self.follow(profile, prior, now);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let newest = *self.epochs()?.last().ok_or(DirectoryError::Continuity)?;
        let (_, opened) = self.read(newest)?;
        DirectoryStore::create(
            path,
            opened.proof(self.network, &self.chain),
            opened.head.clone(),
            &opened.snapshot,
            now,
        )
    }

    /// Advance an open store to the newest publication or its newest proof.
    ///
    /// # Errors
    /// Consumes the store on failure, as [`DirectoryStore::update`] does.
    pub fn refresh_store(
        &self,
        store: DirectoryStore,
        now: i64,
    ) -> Result<DirectoryStore, DirectoryError> {
        let (profile, prior) = store.into_parts();
        self.follow(profile, prior, now)
    }

    fn follow(
        &self,
        profile: Profile,
        prior: Checkpoint,
        now: i64,
    ) -> Result<DirectoryStore, DirectoryError> {
        let mut missed = self
            .epochs()?
            .into_iter()
            .filter(|epoch| *epoch >= prior.epoch)
            .map(|epoch| Ok(self.read(epoch)?.1))
            .collect::<Result<Vec<_>, DirectoryError>>()?;
        let newest = missed.pop().ok_or(DirectoryError::Continuity)?;
        missed.retain(|link| link.head.epoch > prior.epoch);
        DirectoryStore::follow(
            profile,
            prior,
            missed.iter().map(|link| {
                (
                    link.proof(self.network, &self.chain),
                    link.head.clone(),
                    &link.snapshot[..],
                )
            }),
            newest.proof(self.network, &self.chain),
            newest.head.clone(),
            &newest.snapshot,
            now,
        )
    }
}

fn name(epoch: u64) -> String {
    format!("{epoch:020}{SUFFIX}")
}
