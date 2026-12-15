//! Durable public vote exchange for a commissioned Sumeragi PQ publisher.
//!
//! All inputs are fixed file names relative to retained directory handles.
//! Mirrors supply only standalone votes. The validator never reads a mirror's
//! decision, chooses its keys from the archive, or imports its progress.

use std::{
    fs::File,
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};

use iroha_crypto::Hash;
use iroha_data_model::sumeragi_finality::{MAX_FINALITY_BLOCK_BYTES, VerifiedSumeragiBlock};
use iroha_fs::OwnerDirectory;
use iroha_model_base::topology::{MAX_FAULTS_PER_HEIGHT, MAX_VALIDATORS_PER_HEIGHT};

use super::{
    FinalityReadError, IntentV1, NetworkId, NodeIdentity, PqVoteCollectorV1, PrivateDirectory,
    PublicKey, PublishMode, RecordV1, Signature, SumeragiFinalityProof, SumeragiPqVerifierV1,
    publisher::{PqFinalityPublisherV1, PqPublishedDecisionV1, PqPublisherStepV1},
    service::PqFinalityRuntimeV1,
    transport::VoteFrameV1,
};

const OWNER: &str = "pq-archive.lock";
const BINDING: &str = "pq-archive-binding.norito";
const FRAME_BYTES: usize = PqVoteCollectorV1::MAX_FRAME_BYTES;
const QUORUM_BYTES: usize = 128 * 1024;
const MAX_QUORUM: usize = 2 * MAX_FAULTS_PER_HEIGHT + 1;

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "inconsistent Sumeragi PQ archive",
    )
}

fn vote_name(height: u64) -> String {
    format!("vote-{height:020}.norito")
}

fn quorum_name(height: u64) -> String {
    format!("quorum-{height:020}.norito")
}

fn decision_name(height: u64) -> String {
    format!("decision-{height:020}.norito")
}

/// Public data for a single successor, including its original native proof.
/// Decoding does not authenticate any field. Verify against an independently
/// rooted prefix or supply these fields to the wallet's evidence verifier.
#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::sumeragi::finality::pq::PqArchivedDecisionV1")]
pub struct PqArchivedDecisionV1 {
    /// Original result-bearing native certificate.
    pub proof: SumeragiFinalityProof,
    /// Ordered public keys authorized at this boundary, if any.
    pub next_keys: Option<Vec<PublicKey>>,
    /// Exact ML-DSA-65 quorum in canonical slot order.
    pub votes: Vec<(u8, Signature)>,
}

impl PqArchivedDecisionV1 {
    /// One original native block plus bounded committee and certificate data.
    pub const MAX_BYTES: usize = MAX_FINALITY_BLOCK_BYTES + 1024 * 1024;

    /// Read an untrusted public decision from a local export or replica.
    ///
    /// # Errors
    /// Refuses unsafe paths, links, absent, oversized or noncanonical files,
    /// genesis and any decision stored under the wrong height.
    pub fn read(directory: &Path, height: u64) -> io::Result<Self> {
        if height < 2 {
            return Err(invalid());
        }
        let bytes = OwnerDirectory::open(directory)?
            .read_regular(decision_name(height), Self::MAX_BYTES)?;
        Self::decode(&bytes, height)
    }

    /// Decode one bounded canonical archive frame without granting authority.
    ///
    /// # Errors
    /// Refuses an empty, oversized, malformed or misrouted frame.
    pub fn decode(bytes: &[u8], height: u64) -> io::Result<Self> {
        if height < 2 || !(1..=Self::MAX_BYTES).contains(&bytes.len()) {
            return Err(invalid());
        }
        let decision: Self = norito::decode_canonical_with_limits(
            bytes,
            norito::DecodeLimits::new(
                MAX_FINALITY_BLOCK_BYTES,
                Self::MAX_BYTES,
                Self::MAX_BYTES,
                Self::MAX_BYTES + 4 * 1024 * 1024,
                32,
            ),
        )
        .map_err(|_| invalid())?;
        if decision.proof.height() != height
            || decision.proof.block_wire.len() > MAX_FINALITY_BLOCK_BYTES
            || decision.proof.committee.len() > MAX_VALIDATORS_PER_HEIGHT
            || decision
                .next_keys
                .as_ref()
                .is_some_and(|v| v.len() > MAX_VALIDATORS_PER_HEIGHT)
            || !(1..=MAX_QUORUM).contains(&decision.votes.len())
        {
            return Err(invalid());
        }
        Ok(decision)
    }

    /// Authenticate and advance exactly one height.
    ///
    /// # Errors
    /// Refuses an invalid native execution, transition or post-quantum quorum.
    pub fn verify(
        &self,
        verifier: &mut SumeragiPqVerifierV1,
    ) -> Result<VerifiedSumeragiBlock, FinalityReadError> {
        verifier.verify(&self.proof, self.next_keys.as_deref(), &self.votes)
    }
}

struct Progress {
    publisher: Option<PqFinalityPublisherV1>,
    // Retain one predecessor to verify duplicate deliveries of the latest
    // decision. Neither verifier is ever initialized from stored bytes.
    latest: SumeragiPqVerifierV1,
    previous: Option<SumeragiPqVerifierV1>,
    cursor: (u64, usize),
}

/// One private writer, one local public archive and a bounded set of read-only
/// mirror inputs. Replicate only vote, quorum and decision files. See
/// `docs/source/sumeragi_pq_archive.md` for deployment and recovery.
pub struct PqFinalityArchiveV1 {
    network: NetworkId,
    signing_key: PublicKey,
    custody: PrivateDirectory,
    output: PrivateDirectory,
    owner: File,
    mirrors: Vec<OwnerDirectory>,
    progress: Mutex<Progress>,
}

fn disjoint(a: &Path, b: &Path) -> bool {
    !a.starts_with(b) && !b.starts_with(a)
}

impl PqFinalityArchiveV1 {
    /// Maximum number of independently replicated input directories.
    pub const MAX_MIRRORS: usize = MAX_VALIDATORS_PER_HEIGHT;

    /// Prepare a deployment launcher without opening signing custody. The
    /// supervisor invokes `commission` once, only after successful native
    /// recovery. Open the existing signer and construct [`Self::new`] there.
    pub fn deferred(
        commission: impl FnOnce(NetworkId, &NodeIdentity) -> io::Result<Self> + Send + 'static,
    ) -> Arc<dyn PqFinalityRuntimeV1> {
        Arc::new(DeferredArchive {
            commission: Mutex::new(Some(commission)),
            active: OnceLock::new(),
        })
    }

    /// Commission an unopened publisher rooted at the original genesis.
    /// Use a dedicated empty private output directory or its original archive.
    /// Each mirror must be an already provisioned, distinct local directory.
    ///
    /// # Errors
    /// Rejects unsafe or overlapping signing/output locations, excess or
    /// duplicate mirrors, an active writer, or a different network or owner.
    pub fn new(
        publisher: PqFinalityPublisherV1,
        output: &Path,
        mirrors: &[PathBuf],
    ) -> io::Result<Self> {
        let (signer, genesis) = publisher.archive_inputs();
        if mirrors.len() > Self::MAX_MIRRORS || genesis.authenticated_height() != Some(1) {
            return Err(invalid());
        }
        let custody = signer.directory.retain()?;
        if !disjoint(custody.path(), &std::path::absolute(output)?) {
            return Err(invalid());
        }
        let output = PrivateDirectory::open_or_create(output)?;
        let mut identities = vec![custody.identity()?, output.identity()?];
        if identities[0] == identities[1] || !disjoint(custody.path(), output.path()) {
            return Err(invalid());
        }
        let mut readers = Vec::with_capacity(mirrors.len());
        for path in mirrors {
            let reader = OwnerDirectory::open(path)?;
            let id = reader.identity()?;
            if identities.contains(&id)
                || !disjoint(reader.path(), custody.path())
                || !disjoint(reader.path(), output.path())
            {
                return Err(invalid());
            }
            identities.push(id);
            readers.push(reader);
        }
        let (network, signing_key, binding) = {
            let record = signer.record.lock().map_err(|_| invalid())?;
            signer.recheck(&record).map_err(|_| invalid())?;
            let validator = Hash::new(record.validator.try_to_bytes().map_err(|_| invalid())?.1);
            let binding = norito::encode_canonical(&(
                record.network,
                *genesis.tip_digest().ok_or_else(invalid)?,
                validator,
            ))
            .map_err(|_| invalid())?;
            (record.network, record.signing_key.clone(), binding)
        };
        let owner = if output.read_optional(BINDING, 512)?.is_some() {
            output.open_existing_lock(OWNER)?
        } else {
            match output.entries(1)?.as_slice() {
                [] => output.create_lock(OWNER)?,
                [name] if name.as_os_str() == std::ffi::OsStr::new(OWNER) => {
                    output.open_existing_lock(OWNER)?
                }
                _ => return Err(invalid()),
            }
        };
        owner.try_lock().map_err(io::Error::from)?;
        output.require_same_lock(OWNER, &owner)?;
        match output.read_optional(BINDING, 512)? {
            Some(stored) if stored.as_slice() == binding => {}
            Some(_) => return Err(invalid()),
            None => {
                if output.entries(1)?.len() != 1 {
                    return Err(invalid());
                }
                output.write_atomic(BINDING, &binding, PublishMode::CreateNew)?;
            }
        }
        output.sync()?;
        output.require_same_lock(OWNER, &owner)?;
        let latest = genesis.clone();
        Ok(Self {
            network,
            signing_key,
            custody,
            output,
            owner,
            mirrors: readers,
            progress: Mutex::new(Progress {
                publisher: Some(publisher),
                latest,
                previous: None,
                cursor: (0, 0),
            }),
        })
    }

    fn read_votes(&self, height: u64, tick: usize) -> Vec<Vec<u8>> {
        // One complete archive per call, starting locally. Direct votes always
        // retain room even if a mirror sends a full bundle of invalid signatures.
        let index = tick % (self.mirrors.len() + 1);
        let name = quorum_name(height);
        let bundle = if index == 0 {
            self.output.read(&name, QUORUM_BYTES)
        } else {
            self.mirrors[index - 1].read_regular(&name, QUORUM_BYTES)
        };
        let mut votes = Vec::with_capacity(MAX_VALIDATORS_PER_HEIGHT);
        let routed = |bytes: &[u8]| VoteFrameV1::decode(bytes, self.network, height).is_ok();
        if let Ok(bytes) = bundle
            && let Ok(frames) = norito::decode_canonical_with_limits::<Vec<Vec<u8>>>(
                &bytes,
                norito::DecodeLimits::new(FRAME_BYTES, QUORUM_BYTES, QUORUM_BYTES, 512 * 1024, 8),
            )
            && frames.len() <= MAX_QUORUM
        {
            votes.extend(frames.into_iter().filter(|frame| routed(frame)));
        }
        let name = vote_name(height);
        if let Ok(frame) = self.output.read(&name, FRAME_BYTES)
            && routed(&frame)
        {
            votes.push(frame.to_vec());
        }
        for offset in 0..self.mirrors.len() {
            if votes.len() == MAX_VALIDATORS_PER_HEIGHT {
                break;
            }
            let source = &self.mirrors[tick.wrapping_add(offset) % self.mirrors.len()];
            if let Ok(frame) = source.read_regular(&name, FRAME_BYTES)
                && routed(&frame)
            {
                votes.push(frame.to_vec());
            }
        }
        votes
    }

    fn publish_vote(&self, height: u64, bytes: &[u8]) -> io::Result<()> {
        let intent = |frame: &[u8]| {
            VoteFrameV1::decode(frame, self.network, height)
                .and_then(|vote| vote.signed_intent(&self.signing_key))
                .map_err(|_| invalid())
        };
        let signed = intent(bytes)?;
        let record = RecordV1::read(&self.custody).map_err(|_| invalid())?;
        if record.network != self.network
            || record.signing_key != self.signing_key
            || record.last != Some(signed)
        {
            return Err(invalid());
        }
        let name = vote_name(height);
        // Randomized ML-DSA retry signatures can differ. Keep the first valid
        // bytes only if the key, route, slot and signed decision agree.
        match self.output.read_optional(&name, FRAME_BYTES)? {
            Some(stored) if intent(&stored)? == signed => Ok(()),
            Some(_) => Err(invalid()),
            None => self
                .output
                .write_atomic(&name, bytes, PublishMode::CreateNew),
        }
    }

    fn publish_decision(
        &self,
        height: u64,
        decision: &PqPublishedDecisionV1,
        base: &SumeragiPqVerifierV1,
        expected: Option<&[u8; 48]>,
    ) -> io::Result<SumeragiPqVerifierV1> {
        if decision.proof.height() != height
            || decision.block.header() != decision.proof.block_header
        {
            return Err(invalid());
        }
        let mut next = base.clone();
        next.verify(
            &decision.proof,
            decision.next_keys.as_deref(),
            &decision.votes,
        )
        .map_err(|_| invalid())?;
        let message = *next.tip_digest().ok_or_else(invalid)?;
        if expected.is_some_and(|digest| digest != &message) {
            return Err(invalid());
        }
        let name = decision_name(height);
        let stored = self
            .output
            .read_optional(&name, PqArchivedDecisionV1::MAX_BYTES)?;
        let archived = if let Some(bytes) = &stored {
            // A retry may collect another honest subset. Recheck the original
            // proof and all original votes before preserving its exact bytes.
            let previous = PqArchivedDecisionV1::decode(bytes, height)?;
            if previous.proof != decision.proof
                || previous.next_keys != decision.next_keys
                || previous.votes != decision.votes
            {
                let mut replay = base.clone();
                previous.verify(&mut replay).map_err(|_| invalid())?;
                if replay.tip_digest() != Some(&message) {
                    return Err(invalid());
                }
            }
            previous
        } else {
            PqArchivedDecisionV1 {
                proof: decision.proof.clone(),
                next_keys: decision.next_keys.clone(),
                votes: decision.votes.clone(),
            }
        };
        let frames = archived
            .votes
            .iter()
            .map(|(slot, signature)| {
                VoteFrameV1::encode(
                    self.network,
                    IntentV1 {
                        height,
                        slot: *slot,
                        message,
                    },
                    signature,
                )
                .map_err(|_| invalid())
            })
            .collect::<io::Result<Vec<_>>>()?;
        let quorum = norito::encode_canonical(&frames).map_err(|_| invalid())?;
        if quorum.len() > QUORUM_BYTES {
            return Err(invalid());
        }
        // Publish the replay cache first. A crash before the decision becomes
        // visible leaves enough votes to reconstruct it from durable Kura.
        let cache = quorum_name(height);
        match self.output.read_optional(&cache, QUORUM_BYTES)? {
            Some(old) if old.as_slice() == quorum => {}
            Some(_) => self
                .output
                .write_atomic(&cache, &quorum, PublishMode::Replace)?,
            None => self
                .output
                .write_atomic(&cache, &quorum, PublishMode::CreateNew)?,
        }
        if stored.is_none() {
            let bytes = norito::encode_canonical(&archived).map_err(|_| invalid())?;
            if bytes.len() > PqArchivedDecisionV1::MAX_BYTES {
                return Err(invalid());
            }
            self.output
                .write_atomic(name, &bytes, PublishMode::CreateNew)?;
        }
        Ok(next)
    }

    fn deliver(&self, step: &PqPublisherStepV1) -> io::Result<()> {
        let mut state = self.progress.lock().map_err(|_| invalid())?;
        let height = step.height;
        let tip = state.latest.authenticated_height().ok_or_else(invalid)?;
        if state.publisher.is_some()
            || height < 2
            || (height != tip && tip.checked_add(1) != Some(height))
            || (step.local_frame.is_none() && step.finalized.is_none())
        {
            return Err(invalid());
        }
        self.output.require_same_lock(OWNER, &self.owner)?;
        if let Some(frame) = &step.local_frame {
            self.publish_vote(height, frame)?;
        }
        let advance = if let Some(decision) = &step.finalized {
            let (base, expected) = if height == tip {
                (
                    state.previous.as_ref().ok_or_else(invalid)?,
                    state.latest.tip_digest(),
                )
            } else {
                (&state.latest, None)
            };
            Some(self.publish_decision(height, decision, base, expected)?)
        } else {
            None
        };
        // Reconcile an ambiguous post-rename error even on an exact retry.
        self.output.sync()?;
        self.output.require_same_lock(OWNER, &self.owner)?;
        if height != tip
            && let Some(next) = advance
        {
            state.previous = Some(std::mem::replace(&mut state.latest, next));
        }
        Ok(())
    }
}

impl PqFinalityRuntimeV1 for PqFinalityArchiveV1 {
    fn open(
        &self,
        network: NetworkId,
        identity: &NodeIdentity,
    ) -> io::Result<PqFinalityPublisherV1> {
        self.output.require_same_lock(OWNER, &self.owner)?;
        let mut state = self.progress.lock().map_err(|_| invalid())?;
        if network != self.network
            || !state
                .publisher
                .as_ref()
                .is_some_and(|p| p.matches(network, identity))
        {
            return Err(invalid());
        }
        state.publisher.take().ok_or_else(invalid)
    }

    fn votes(&self, network: NetworkId, height: u64) -> Vec<Vec<u8>> {
        if network != self.network || height < 2 {
            return Vec::new();
        }
        let tick = {
            let Ok(mut state) = self.progress.lock() else {
                return Vec::new();
            };
            let tick = if state.cursor.0 == height {
                state.cursor.1
            } else {
                0
            };
            state.cursor = (height, tick.wrapping_add(1));
            tick
        };
        self.read_votes(height, tick)
    }

    fn publish(&self, network: NetworkId, step: &PqPublisherStepV1) -> bool {
        network == self.network && self.deliver(step).is_ok()
    }
}

struct DeferredArchive<F> {
    commission: Mutex<Option<F>>,
    active: OnceLock<PqFinalityArchiveV1>,
}

impl<F> PqFinalityRuntimeV1 for DeferredArchive<F>
where
    F: FnOnce(NetworkId, &NodeIdentity) -> io::Result<PqFinalityArchiveV1> + Send,
{
    fn open(
        &self,
        network: NetworkId,
        identity: &NodeIdentity,
    ) -> io::Result<PqFinalityPublisherV1> {
        let commission = self
            .commission
            .lock()
            .map_err(|_| invalid())?
            .take()
            .ok_or_else(invalid)?;
        let archive = commission(network, identity)?;
        let publisher = archive.open(network, identity)?;
        self.active.set(archive).map_err(|_| invalid())?;
        Ok(publisher)
    }

    fn votes(&self, network: NetworkId, height: u64) -> Vec<Vec<u8>> {
        self.active
            .get()
            .map_or_else(Vec::new, |archive| archive.votes(network, height))
    }

    fn publish(&self, network: NetworkId, step: &PqPublisherStepV1) -> bool {
        self.active
            .get()
            .is_some_and(|archive| archive.publish(network, step))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        PqFinalitySignerV1,
        tests::{fixture, identity, initialized, roster},
    };
    use super::*;

    #[test]
    fn publishes_public_votes_and_replays_archived_quorums_across_crashes() {
        let root = tempfile::tempdir().unwrap();
        let mut chain = fixture();
        chain.commit(Vec::new());
        chain.commit(Vec::new());
        let keys = roster();
        let genesis = initialized(&chain, &keys);
        let network = chain.network_id();
        let validator = identity(&chain, 0);
        let custody = root.path().join("signer");
        let output = root.path().join("output");
        let mirrors = [root.path().join("one"), root.path().join("two")];
        let view = chain.state().view();
        let publisher = |signer| {
            PqFinalityPublisherV1::new(signer, genesis.clone(), Default::default()).unwrap()
        };
        let reopen = || {
            let signer = PqFinalitySignerV1::open(&custody, &validator, keys[0].clone()).unwrap();
            let archive = PqFinalityArchiveV1::new(publisher(signer), &output, &[]).unwrap();
            let worker = archive.open(network, &validator).unwrap();
            (archive, worker)
        };
        for (slot, path) in (1..=2).zip(&mirrors) {
            let signer = PqFinalitySignerV1::create(
                &root.path().join(format!("peer-{slot}")),
                network,
                &identity(&chain, slot),
                keys[slot].clone(),
            )
            .unwrap();
            let peer = PqFinalityArchiveV1::new(publisher(signer), path, &[]).unwrap();
            let mut worker = peer.open(network, &identity(&chain, slot)).unwrap();
            let pending = worker.step(&view, &[]).unwrap();
            assert!(pending.finalized.is_none());
            assert!(peer.publish(network, &pending));
            assert!(PqArchivedDecisionV1::read(path, 2).is_err());
        }
        let signer =
            PqFinalitySignerV1::create(&custody, network, &validator, keys[0].clone()).unwrap();
        let archive = PqFinalityArchiveV1::new(publisher(signer), &output, &mirrors).unwrap();
        assert!(archive.open(network, &identity(&chain, 1)).is_err());
        let mut worker = archive.open(network, &validator).unwrap();
        assert!(archive.open(network, &validator).is_err());
        let frames = archive.votes(network, 2);
        assert_eq!(frames.len(), 2);
        let mut step = worker.step(&view, &[&frames[0], &frames[1]]).unwrap();
        assert!(step.local_frame.is_some() && step.finalized.is_some());
        let missing = step.finalized.as_mut().unwrap().votes.pop().unwrap();
        assert!(!archive.publish(network, &step));
        assert!(PqArchivedDecisionV1::read(&output, 2).is_err());
        step.finalized.as_mut().unwrap().votes.push(missing);
        assert!(archive.publish(network, &step));
        assert!(archive.publish(network, &step));
        let read = |name: String| {
            OwnerDirectory::open(&output)
                .unwrap()
                .read_regular(name, PqArchivedDecisionV1::MAX_BYTES)
                .unwrap()
                .to_vec()
        };
        let original_vote = read(vote_name(2));
        let original = read(decision_name(2));
        assert!(PqArchivedDecisionV1::decode(&original, 3).is_err());
        let retrieved = PqArchivedDecisionV1::read(&output, 2).unwrap();
        assert_eq!(retrieved.verify(&mut genesis.clone()).unwrap().height(), 2);
        assert_eq!(archive.output.entries(5).unwrap().len(), 5);
        drop((worker, archive));

        // Recover without mirrors. A fresh randomized signature for the same
        // intent must not replace an already delivered vote or decision.
        let archive = {
            let key = keys[0].clone();
            let genesis = genesis.clone();
            let custody = custody.clone();
            let output = output.clone();
            PqFinalityArchiveV1::deferred(move |_, identity| {
                let signer = PqFinalitySignerV1::open(&custody, identity, key).unwrap();
                let publisher =
                    PqFinalityPublisherV1::new(signer, genesis, Default::default()).unwrap();
                PqFinalityArchiveV1::new(publisher, &output, &[])
            })
        };
        assert!(archive.votes(network, 2).is_empty());
        let mut worker = archive.open(network, &validator).unwrap();
        assert!(archive.open(network, &validator).is_err());
        let replay = archive.votes(network, 2);
        assert_eq!(replay.len(), 4);
        let step = worker
            .step(&view, &replay.iter().map(Vec::as_slice).collect::<Vec<_>>())
            .unwrap();
        assert!(step.local_frame.is_some() && step.finalized.is_some());
        assert!(archive.publish(network, &step));
        assert_eq!(read(vote_name(2)), original_vote);
        assert_eq!(read(decision_name(2)), original);
        let pending = worker.step(&view, &[]).unwrap();
        assert_eq!(pending.height, 3);
        assert!(pending.finalized.is_none());
        assert!(archive.publish(network, &pending));
        // Model interruption after quorum publication but before the immutable
        // decision became visible. Recovery must use the votes, never re-sign H2.
        drop((worker, archive));
        assert!(
            PrivateDirectory::open(&output)
                .unwrap()
                .remove_private(decision_name(2))
                .unwrap()
        );
        let (archive, mut worker) = reopen();
        let replay = archive.votes(network, 2);
        let step = worker
            .step(&view, &replay.iter().map(Vec::as_slice).collect::<Vec<_>>())
            .unwrap();
        assert!(step.local_frame.is_none() && step.finalized.is_some());
        assert!(archive.publish(network, &step));
        assert_eq!(read(decision_name(2)), original);
        assert!(PqArchivedDecisionV1::read(&output, 3).is_err());
    }

    #[test]
    fn ownership_and_bounded_reads_survive_untrusted_peer_files() {
        let root = tempfile::tempdir().unwrap();
        let mut chain = fixture();
        chain.commit(Vec::new());
        let keys = roster();
        let genesis = initialized(&chain, &keys);
        let network = chain.network_id();
        let output = root.path().join("output");
        let mirror = root.path().join("mirror");
        let hostile = PrivateDirectory::open_or_create(&mirror).unwrap();
        let provision = |slot: usize, name: &str| {
            let signer = PqFinalitySignerV1::create(
                &root.path().join(name),
                network,
                &identity(&chain, slot),
                keys[slot].clone(),
            )
            .unwrap();
            PqFinalityPublisherV1::new(signer, genesis.clone(), Default::default()).unwrap()
        };
        let custody = root.path().join("private");
        assert!(PqFinalityArchiveV1::new(provision(0, "private"), &custody, &[]).is_err());
        assert!(
            PqFinalityArchiveV1::new(
                provision(1, "duplicate"),
                &output,
                &[mirror.clone(), mirror.clone()]
            )
            .is_err()
        );
        let archive = PqFinalityArchiveV1::new(
            provision(0, "owner"),
            &output,
            std::slice::from_ref(&mirror),
        )
        .unwrap();
        assert!(PqFinalityArchiveV1::new(provision(1, "busy"), &output, &[]).is_err());
        hostile
            .write_atomic(
                vote_name(2),
                &vec![0; FRAME_BYTES + 1],
                PublishMode::CreateNew,
            )
            .unwrap();
        hostile
            .write_atomic(
                quorum_name(2),
                &vec![0; QUORUM_BYTES + 1],
                PublishMode::CreateNew,
            )
            .unwrap();
        assert!(archive.votes(network, 2).is_empty());
        assert!(archive.votes(network, 2).is_empty());
        let mut worker = archive.open(network, &identity(&chain, 0)).unwrap();
        let pending = worker.step(&chain.state().view(), &[]).unwrap();
        let public = pending.local_frame.as_ref().unwrap();
        hostile
            .write_atomic(vote_name(3), public, PublishMode::CreateNew)
            .unwrap();
        assert!(archive.votes(network, 3).is_empty());
        assert!(hostile.remove_private(vote_name(2)).unwrap());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(mirror.join(vote_name(3)), mirror.join(vote_name(2)))
                .unwrap();
            assert!(archive.votes(network, 2).is_empty());
        }
        let bundle = norito::encode_canonical(&vec![public.clone()]).unwrap();
        hostile
            .write_atomic(quorum_name(2), &bundle, PublishMode::Replace)
            .unwrap();
        // Restart the cursor at another height. A readable peer quorum remains
        // discoverable even when the direct vote file cannot be trusted.
        assert!(archive.votes(network, 3).is_empty());
        assert!(archive.votes(network, 2).is_empty());
        assert_eq!(archive.votes(network, 2), vec![public.clone()]);
        drop((archive, worker));
        assert!(PqFinalityArchiveV1::new(provision(1, "wrong-owner"), &output, &[]).is_err());
    }
}
