//! Durable continuity for an owner-private client profile.
use super::*;
use iroha_fs::{CustodyEntryKind, FileIdentity, PrivateDirectory, PublishMode};
use std::{fs::File, io, path::Path, sync::Arc};

const LOCK: &str = "directory.lock";
const STATE: &str = "directory.nrt";
const MAX_BYTES: usize = 4096;

/// Local custody only. Native identities never enter the governed commitment.
#[derive(NoritoSerialize, NoritoDeserialize, norito::NoritoSchema)]
#[norito_schema(name = "sorafs_orchestrator::soranet::DirectoryProfileV1")]
struct StoredCheckpoint {
    owner: [u8; 32],
    checkpoint: Checkpoint,
}

pub(super) struct Profile {
    root: PrivateDirectory,
    lock: File,
    owner: [u8; 32],
}

impl Profile {
    fn acquire(root: PrivateDirectory, lock: File) -> Result<Self, DirectoryError> {
        lock.try_lock().map_err(io::Error::from)?;
        root.require_same_lock(LOCK, &lock)?;
        let mut hash = blake3::Hasher::new_derive_key("iroha.soranet.directory.profile.v1");
        for identity in [root.identity()?, FileIdentity::of(&lock)?] {
            let (host, volume, object) = identity.local_parts();
            hash.update(&[host])
                .update(&volume.to_le_bytes())
                .update(&object);
        }
        Ok(Self {
            root,
            lock,
            owner: *hash.finalize().as_bytes(),
        })
    }

    fn enroll(root: PrivateDirectory, checkpoint: &Checkpoint) -> Result<Self, DirectoryError> {
        // Refuse a surviving state *before* creating a missing lock. An unsuccessful
        // enrollment must not grant another process ownership of an existing profile.
        if root.read_optional(STATE, MAX_BYTES)?.is_some() {
            return Err(DirectoryError::Continuity);
        }
        let lock = root.create_lock(LOCK)?;
        let profile = Self::acquire(root, lock)?;
        profile.persist(None, checkpoint)?;
        Ok(profile)
    }

    pub(super) fn reopen(root: PrivateDirectory) -> Result<(Self, Checkpoint), DirectoryError> {
        // An enrolling writer may have created the lock but not yet acquired it.
        // Never contend for an incomplete profile. Trust only the post-lock read.
        match root.custody_entry_kind(STATE) {
            Ok(CustodyEntryKind::File) => {}
            Ok(_) => return Err(DirectoryError::Continuity),
            // A lost checkpoint looks the same. Only the operator can tell them apart.
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(DirectoryError::NotEnrolled);
            }
            Err(error) => return Err(error.into()),
        }
        let lock = root.open_existing_lock(LOCK)?;
        let profile = Self::acquire(root, lock)?;
        let stored: StoredCheckpoint = norito::decode_canonical_with_limits(
            &profile.root.read(STATE, MAX_BYTES)?,
            DecodeLimits::new(128, MAX_BYTES, 4096, 8192, 16),
        )
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
        // A canonical but impossible predecessor could otherwise turn a first
        // publication into a successor of an uninitialized epoch zero.
        if stored.owner != profile.owner
            || stored.checkpoint.epoch == 0
            || stored.checkpoint.height == 0
            || stored.checkpoint.network == [0; 32]
            || stored.checkpoint.published < 0
        {
            return Err(DirectoryError::Continuity);
        }
        profile.root.require_same_lock(LOCK, &profile.lock)?;
        Ok((profile, stored.checkpoint))
    }

    fn encode(&self, checkpoint: &Checkpoint) -> Result<Vec<u8>, DirectoryError> {
        norito::encode_canonical(&StoredCheckpoint {
            owner: self.owner,
            checkpoint: checkpoint.clone(),
        })
        .map_err(|_| DirectoryError::Continuity)
    }

    fn require_bytes(&self, bytes: &[u8]) -> Result<(), DirectoryError> {
        if self.root.read(STATE, MAX_BYTES)?.as_slice() != bytes {
            return Err(DirectoryError::Continuity);
        }
        self.root.require_same_lock(LOCK, &self.lock)?;
        Ok(())
    }

    fn persist(
        &self,
        prior: Option<&Checkpoint>,
        current: &Checkpoint,
    ) -> Result<(), DirectoryError> {
        self.root.require_same_lock(LOCK, &self.lock)?;
        let bytes = self.encode(current)?;
        if let Some(prior) = prior {
            self.require_bytes(&self.encode(prior)?)?;
            if current == prior {
                // Reopen can observe a previous rename whose durability was uncertain.
                // Reestablish both fences even when the verified tip has not advanced.
                self.root.sync_custody_file(STATE)?;
                self.root.sync()?;
            } else {
                self.root
                    .write_atomic(STATE, &bytes, PublishMode::Replace)?;
            }
        } else {
            self.root
                .write_atomic(STATE, &bytes, PublishMode::CreateNew)?;
        }
        self.require_bytes(&bytes)
    }
}

/// Exclusive checkpoint for one private client profile. Stores only global publication
/// metadata and a local binding to the profile directory and its lock. Keep both
/// original filesystem objects across restarts. Every opening reauthenticates the
/// actual snapshot. Independent tip freshness and trusted local custody remain required.
pub struct DirectoryStore {
    profile: Profile,
    current: Arc<DirectoryChain>,
}

impl DirectoryStore {
    /// Enroll a new profile from a trusted current global tip exactly once.
    ///
    /// # Errors
    /// Rejects invalid evidence, existing profiles and unsafe or failed storage.
    pub fn create(
        path: impl AsRef<Path>,
        proof: DirectoryProof<'_>,
        head: DirectoryHead,
        bytes: &[u8],
        now: i64,
    ) -> Result<Self, DirectoryError> {
        let current = DirectoryChain::from_finalized(proof, head, bytes, now)?;
        let profile =
            Profile::enroll(PrivateDirectory::open_or_create(path)?, &current.checkpoint)?;
        Ok(Self {
            profile,
            current: Arc::new(current),
        })
    }

    /// Reopen at the same publication or its immediate successor. The old snapshot
    /// need not still be valid when advancing. Missing files never trigger enrollment.
    ///
    /// # Errors
    /// Rejects stale or conflicting evidence, a competing owner, or missing,
    /// damaged or unsafe local state.
    pub fn resume(
        path: impl AsRef<Path>,
        proof: DirectoryProof<'_>,
        head: DirectoryHead,
        bytes: &[u8],
        now: i64,
    ) -> Result<Self, DirectoryError> {
        Self::resume_with_history(path, std::iter::empty(), proof, head, bytes, now)
    }

    /// Recover after multiple rotations. Supply each missed publication in order
    /// as its certified proof, head and snapshot. Only the last, currently valid
    /// publication is exposed. Failed catch-up never publishes a partial prefix.
    ///
    /// # Errors
    /// Rejects gaps, unverified links, historical snapshots that were invalid
    /// at their certified block time and all [`Self::resume`] failures.
    pub fn resume_with_history<'a>(
        path: impl AsRef<Path>,
        history: impl IntoIterator<Item = (DirectoryProof<'a>, DirectoryHead, &'a [u8])>,
        proof: DirectoryProof<'_>,
        head: DirectoryHead,
        bytes: &[u8],
        now: i64,
    ) -> Result<Self, DirectoryError> {
        let (profile, prior) = Profile::reopen(PrivateDirectory::open(path)?)?;
        Self::follow(profile, prior, history, proof, head, bytes, now)
    }

    pub(super) fn follow<'a>(
        profile: Profile,
        prior: Checkpoint,
        history: impl IntoIterator<Item = (DirectoryProof<'a>, DirectoryHead, &'a [u8])>,
        proof: DirectoryProof<'_>,
        head: DirectoryHead,
        bytes: &[u8],
        now: i64,
    ) -> Result<Self, DirectoryError> {
        let previous = head.previous;
        let current = DirectoryChain::from_finalized(proof, head, bytes, now)?;
        let mut cursor = prior.clone();
        for (evidence, link, snapshot) in history {
            if evidence.tip.height() >= current.height() || link.epoch >= current.checkpoint.epoch {
                return Err(DirectoryError::Continuity);
            }
            let at = i64::try_from(evidence.world.block_time_ms() / 1000)
                .map_err(|_| DirectoryError::Continuity)?;
            if at > now {
                return Err(DirectoryError::Continuity);
            }
            let parent = link.previous;
            let historical = DirectoryChain::from_finalized(evidence, link, snapshot, at)?;
            cursor.verify_next(&historical.checkpoint, parent, false)?;
            cursor = historical.checkpoint;
        }
        cursor.verify_next(&current.checkpoint, previous, true)?;
        profile.persist(Some(&prior), &current.checkpoint)?;
        Ok(Self {
            profile,
            current: Arc::new(current),
        })
    }

    /// Install a fresh proof of the same head or the next finalized publication.
    /// Consumes the handle so any ambiguous write requires a fresh verified reopen.
    ///
    /// # Errors
    /// Refuses rollback, invalid evidence or a changed lock or checkpoint.
    pub fn update(
        mut self,
        proof: DirectoryProof<'_>,
        head: DirectoryHead,
        bytes: &[u8],
        now: i64,
    ) -> Result<Self, DirectoryError> {
        let previous = head.previous;
        let next = DirectoryChain::from_finalized(proof, head, bytes, now)?;
        self.current
            .checkpoint
            .verify_next(&next.checkpoint, previous, true)?;
        self.profile
            .persist(Some(&self.current.checkpoint), &next.checkpoint)?;
        self.current = Arc::new(next);
        Ok(self)
    }

    pub(super) fn into_parts(self) -> (Profile, Checkpoint) {
        (self.profile, self.current.checkpoint.clone())
    }

    /// The authenticated publication. Reads in progress may keep a clone while
    /// this handle retains exclusive ownership of the checkpoint.
    pub fn chain(&self) -> &Arc<DirectoryChain> {
        &self.current
    }
}

#[cfg(test)]
mod tests;
