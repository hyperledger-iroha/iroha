//! Durable continuity for an owner-private client profile.
use super::*;
use iroha_fs::{PrivateDirectory, PublishMode};
use std::{fs::File, io, path::Path};

const LOCK: &str = "directory.lock";
const STATE: &str = "directory.nrt";
const MAX_BYTES: usize = 4096;

impl Checkpoint {
    fn encode(&self) -> Result<Vec<u8>, DirectoryError> {
        norito::encode_canonical(self).map_err(|_| DirectoryError::Continuity)
    }
    fn decode(bytes: &[u8]) -> Result<Self, DirectoryError> {
        // Canonical Norito validates the frame, schema and checksum. Rollback
        // resistance still requires owner custody and an independent fresh tip.
        norito::decode_canonical_with_limits(
            bytes,
            DecodeLimits::new(128, MAX_BYTES, 4096, 8192, 16),
        )
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()).into())
    }
}

/// Exclusive directory checkpoint for one client profile. Only global publication
/// metadata is persisted. Every opening reauthenticates the actual snapshot.
pub struct DirectoryStore {
    root: PrivateDirectory,
    lock: File,
    current: DirectoryChain,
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
        let root = PrivateDirectory::open_or_create(path)?;
        let lock = root.create_lock(LOCK)?;
        lock.try_lock().map_err(io::Error::from)?;
        root.require_same_lock(LOCK, &lock)?;
        root.write_atomic(STATE, &current.checkpoint.encode()?, PublishMode::CreateNew)?;
        root.require_same_lock(LOCK, &lock)?;
        Ok(Self {
            root,
            lock,
            current,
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
        let root = PrivateDirectory::open(path)?;
        let lock = root.open_existing_lock(LOCK)?;
        lock.try_lock().map_err(io::Error::from)?;
        root.require_same_lock(LOCK, &lock)?;
        let prior = Checkpoint::decode(&root.read(STATE, MAX_BYTES)?)?;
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
        let store = Self {
            root,
            lock,
            current,
        };
        store.persist(&prior)?;
        Ok(store)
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
        let prior = std::mem::replace(&mut self.current, next);
        self.persist(&prior.checkpoint)?;
        Ok(self)
    }

    fn persist(&self, prior: &Checkpoint) -> Result<(), DirectoryError> {
        self.root.require_same_lock(LOCK, &self.lock)?;
        if self.root.read(STATE, MAX_BYTES)?.as_slice() != prior.encode()? {
            return Err(DirectoryError::Continuity);
        }
        if prior != &self.current.checkpoint {
            self.root.write_atomic(
                STATE,
                &self.current.checkpoint.encode()?,
                PublishMode::Replace,
            )?;
        }
        self.root.require_same_lock(LOCK, &self.lock)?;
        Ok(())
    }

    /// Borrow the authenticated publication while retaining exclusive ownership.
    pub fn chain(&self) -> &DirectoryChain {
        &self.current
    }
}
