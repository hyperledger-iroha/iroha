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
use iroha_data_model::sumeragi_finality::{
    MAX_FINALITY_BLOCK_BYTES, VerifiedSumeragiBlock,
    pq_beacon::{MAX_FREEZE_BYTES, MAX_OPENING_BYTES},
};
use iroha_fs::OwnerDirectory;
use iroha_model_base::topology::{MAX_FAULTS_PER_HEIGHT, MAX_VALIDATORS_PER_HEIGHT};

use crate::{
    execution_attempt::{ExecutionAttemptError as Attempt, canonical_decode_attempt_error},
    state::{GameSessionProofRetentionV1, State},
};

use super::{
    FinalityReadError, IntentV1, NetworkId, NodeIdentity, PqVoteCollectorV1, PrivateDirectory,
    PublicKey, PublishMode, RecordV1, Signature, SumeragiFinalityProof, SumeragiPqVerifierV1,
    publisher::{PqFinalityPublisherV1, PqPublishedDecisionV1, PqPublisherStepV1},
    service::{PqFinalityRuntimeV1, RecoveredGenesisV1},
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

fn native_name(height: u64) -> String {
    format!("native-{height:020}.norito")
}

const _: () = assert!(MAX_OPENING_BYTES <= MAX_FREEZE_BYTES);

/// Local file for the exact freeze or opening frame at this native height.
#[must_use]
pub fn beacon_name(height: u64) -> String {
    format!("beacon-{height:020}.norito")
}

/// Durably stage the local producer's original public evidence before execution
/// voting. The publisher authenticates it independently against signed genesis
/// and its durable native prefix. A file alone grants no authority.
///
/// # Errors
/// Refuses empty, oversized, misrouted or conflicting frames and storage errors.
/// A retry with identical bytes repeats the directory sync after an ambiguous write.
pub fn publish_beacon(archive: &PrivateDirectory, height: u64, bytes: &[u8]) -> io::Result<()> {
    if height < 2 || !(1..=MAX_FREEZE_BYTES).contains(&bytes.len()) {
        return Err(invalid());
    }
    let name = beacon_name(height);
    match archive.read_optional(&name, MAX_FREEZE_BYTES)? {
        Some(stored) if stored.as_slice() == bytes => {}
        Some(_) => return Err(invalid()),
        None => archive.write_atomic(name, bytes, PublishMode::CreateNew)?,
    }
    archive.sync()?;
    archive.revalidate()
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
    /// Original public freeze or opening bytes, only at a signed PQ beacon slot.
    pub beacon: Option<Vec<u8>>,
}

impl PqArchivedDecisionV1 {
    /// One original native block plus bounded committee and certificate data.
    pub const MAX_NATIVE_BYTES: usize = MAX_FINALITY_BLOCK_BYTES + 1024 * 1024;
    /// One bounded native proof and at most one complete public beacon frame.
    pub const MAX_BYTES: usize = Self::MAX_NATIVE_BYTES + MAX_FREEZE_BYTES;

    /// Read a historical native proof, never a PQ quorum. The caller must
    /// verify it with the explicitly pinned Taira verifier at or below H.
    ///
    /// # Errors
    /// Rejects a missing, unsafe, malformed, oversized or misrouted proof.
    pub fn read_taira_native(directory: &Path, height: u64) -> io::Result<SumeragiFinalityProof> {
        if height < 2 {
            return Err(invalid());
        }
        let archive = OwnerDirectory::open(directory)?;
        if archive
            .open_regular_optional(beacon_name(height))?
            .is_some()
        {
            return Err(invalid());
        }
        let bytes = archive.read_regular(native_name(height), Self::MAX_NATIVE_BYTES)?;
        Self::decode_native(&bytes, height).map_err(|_| invalid())
    }

    // Offline input files are separate from the public native archive, signing
    // custody, and mirrors. Never use a transport file to fill a staging gap.
    pub(crate) fn read_staged_taira(
        history: &PrivateDirectory,
        height: u64,
    ) -> Result<SumeragiFinalityProof, Attempt<io::Error>> {
        if height == 0 || history.read_optional(beacon_name(height), 1)?.is_some() {
            return Err(invalid().into());
        }
        let bytes = history.read(format!("{height}.norito"), Self::MAX_NATIVE_BYTES)?;
        let proof = Self::decode_native(&bytes, height)?;
        history.revalidate()?;
        Ok(proof)
    }

    // Capture the original decoder refusal before leaving its scope. A Kura
    // reader must be able to retry the same slot without declaring it corrupt.
    fn decode_native(
        bytes: &[u8],
        height: u64,
    ) -> Result<SumeragiFinalityProof, Attempt<io::Error>> {
        let proof: SumeragiFinalityProof = norito::decode_canonical_for_admission(
            bytes,
            norito::DecodeLimits::new(
                MAX_FINALITY_BLOCK_BYTES,
                Self::MAX_NATIVE_BYTES,
                Self::MAX_NATIVE_BYTES,
                Self::MAX_NATIVE_BYTES + 4 * 1024 * 1024,
                32,
            ),
        )
        .map_err(|error| canonical_decode_attempt_error(error, |_| invalid()))?;
        if proof.height() != height
            || proof.block_wire.is_empty()
            || proof.block_wire.len() > MAX_FINALITY_BLOCK_BYTES
            || proof.committee.len() > MAX_VALIDATORS_PER_HEIGHT
        {
            return Err(invalid().into());
        }
        Ok(proof)
    }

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
                // Both raw byte sequences count elements and owned storage separately.
                2 * Self::MAX_BYTES + 4 * 1024 * 1024,
                32,
            ),
        )
        .map_err(|_| invalid())?;
        if decision.proof.height() != height
            || decision.proof.block_wire.is_empty()
            || decision.proof.block_wire.len() > MAX_FINALITY_BLOCK_BYTES
            || decision.proof.committee.len() > MAX_VALIDATORS_PER_HEIGHT
            || decision
                .next_keys
                .as_ref()
                .is_some_and(|v| v.len() > MAX_VALIDATORS_PER_HEIGHT)
            || !(1..=MAX_QUORUM).contains(&decision.votes.len())
            || decision
                .beacon
                .as_ref()
                .is_some_and(|bytes| !(1..=MAX_FREEZE_BYTES).contains(&bytes.len()))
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
        verifier.verify_with_beacon(
            &self.proof,
            self.next_keys.as_deref(),
            &self.votes,
            self.beacon.as_deref(),
        )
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
    committed_beacons: Option<PrivateDirectory>,
    owner: File,
    export_decisions: bool,
    mirrors: Vec<OwnerDirectory>,
    progress: Mutex<Progress>,
    retention: Mutex<Option<GameSessionProofRetentionV1>>,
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
        commission: impl FnOnce(&RecoveredGenesisV1, &NodeIdentity) -> io::Result<Self> + Send + 'static,
    ) -> Arc<dyn PqFinalityRuntimeV1> {
        Arc::new(DeferredArchive {
            commission: Mutex::new(Some(commission)),
            attach: None,
            committed: OnceLock::new(),
            history: None,
            active: OnceLock::new(),
        })
    }

    /// Like [`Self::deferred`], with separate public sources. Only a signed PQ
    /// beacon chain attaches the inbox before native replay. Only the exact
    /// Taira network asks for its enrolled history after authenticated startup.
    /// Neither source selects signing keys or supplies execution votes.
    /// Return a retained handle to the public committed evidence directory
    /// attached to State so the publisher reads the very same source.
    pub fn deferred_with_public_sources(
        attach: impl Fn(&State) -> io::Result<PrivateDirectory> + Send + Sync + 'static,
        history: impl Fn() -> io::Result<Option<PrivateDirectory>> + Send + Sync + 'static,
        commission: impl FnOnce(&RecoveredGenesisV1, &NodeIdentity) -> io::Result<Self> + Send + 'static,
    ) -> Arc<dyn PqFinalityRuntimeV1> {
        Arc::new(DeferredArchive {
            commission: Mutex::new(Some(commission)),
            attach: Some(Box::new(attach)),
            committed: OnceLock::new(),
            history: Some(Box::new(history)),
            active: OnceLock::new(),
        })
    }

    /// Omit new duplicate public decision files on a replica. The operator
    /// must retain a complete export elsewhere for cold proof consumers.
    ///
    /// The original voting, verification, replay quorum and beacon paths are
    /// unchanged. Never remove, ignore or replace a previous decision file.
    #[must_use]
    pub fn without_decision_export(mut self) -> Self {
        self.export_decisions = false;
        self
    }

    /// Read original beacon evidence from the native commit path while the
    /// independently verified archive is catching up. No file grants a vote.
    ///
    /// # Errors
    /// Refuses a replacement source or any overlap with custody, output or mirrors.
    pub fn with_committed_beacons(mut self, source: PrivateDirectory) -> io::Result<Self> {
        let identity = source.identity()?;
        if self.committed_beacons.is_some() {
            return Err(invalid());
        }
        for directory in [&self.custody, &self.output] {
            if !disjoint(source.path(), directory.path()) || identity == directory.identity()? {
                return Err(invalid());
            }
        }
        for mirror in &self.mirrors {
            if !disjoint(source.path(), mirror.path()) || identity == mirror.identity()? {
                return Err(invalid());
            }
        }
        self.committed_beacons = Some(source);
        Ok(self)
    }

    /// Request a local keyed session proof export after this archive opens.
    /// This does not grant signing authority or alter the authenticated prefix.
    #[must_use]
    pub fn with_game_session_retention(mut self, plan: GameSessionProofRetentionV1) -> Self {
        self.retention = Mutex::new(Some(plan));
        self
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
            let binding = if let Some(pin) = publisher.taira_binding() {
                // Until H the execution transcript does not exist. Bind the
                // writer to the independently provisioned cut and assignments.
                norito::encode_canonical(&(record.network, pin, validator))
            } else {
                norito::encode_canonical(&(
                    record.network,
                    *genesis.tip_digest().ok_or_else(invalid)?,
                    validator,
                ))
            }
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
            committed_beacons: None,
            owner,
            export_decisions: true,
            mirrors: readers,
            retention: Mutex::new(None),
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
        next.verify_with_beacon(
            &decision.proof,
            decision.next_keys.as_deref(),
            &decision.votes,
            decision.beacon.as_deref(),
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
                || previous.beacon != decision.beacon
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
                beacon: decision.beacon.clone(),
            }
        };
        // Preserve the original sideframe before publishing the replay quorum.
        // On recovery even a different valid panel must not replace those bytes.
        if let Some(evidence) = archived.beacon.as_deref() {
            publish_beacon(&self.output, height, evidence)?;
        } else if self.output.read_optional(beacon_name(height), 1)?.is_some() {
            return Err(invalid());
        }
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
            // The bounded decision is still verified and encodable on every
            // seat. Only the last, redundant file publication is optional.
            if self.export_decisions {
                self.output
                    .write_atomic(name, &bytes, PublishMode::CreateNew)?;
            }
        }
        Ok(next)
    }

    // Keep original history separate from execution votes and decisions.
    // A restart must reproduce the same authenticated native proof.
    fn publish_native(&self, height: u64, proof: &SumeragiFinalityProof) -> io::Result<()> {
        for name in [
            vote_name(height),
            quorum_name(height),
            decision_name(height),
            beacon_name(height),
        ] {
            if self.output.read_optional(name, 1)?.is_some() {
                return Err(invalid());
            }
        }
        let encoded = norito::encode_canonical(proof).map_err(|_| invalid())?;
        if encoded.len() > PqArchivedDecisionV1::MAX_NATIVE_BYTES {
            return Err(invalid());
        }
        let name = native_name(height);
        match self
            .output
            .read_optional(&name, PqArchivedDecisionV1::MAX_NATIVE_BYTES)?
        {
            Some(stored) if stored.as_slice() == encoded => Ok(()),
            Some(_) => Err(invalid()),
            None => self
                .output
                .write_atomic(name, &encoded, PublishMode::CreateNew),
        }
    }

    fn deliver(&self, step: &PqPublisherStepV1) -> io::Result<()> {
        let mut state = self.progress.lock().map_err(|_| invalid())?;
        let height = step.height;
        let tip = state.latest.authenticated_height().ok_or_else(invalid)?;
        let native = state
            .latest
            .taira_activation_height()
            .is_some_and(|cut| height <= cut);
        if state.publisher.is_some()
            || height < 2
            || (height != tip && tip.checked_add(1) != Some(height))
            || (step.local_frame.is_none() && !step.advances())
            || native != step.native_history.is_some()
            || (native && (step.local_frame.is_some() || step.finalized.is_some()))
        {
            return Err(invalid());
        }
        self.output.require_same_lock(OWNER, &self.owner)?;
        if let Some(frame) = &step.local_frame {
            self.publish_vote(height, frame)?;
        }
        let advance = if step.advances() {
            let (base, expected) = if height == tip {
                (
                    state.previous.as_ref().ok_or_else(invalid)?,
                    state.latest.tip_digest(),
                )
            } else {
                (&state.latest, None)
            };
            if let Some(proof) = &step.native_history {
                let mut next = base.clone();
                if next.uses_taira_archive(height) {
                    next.verify_taira_archive_step(proof)
                        .map_err(|_| invalid())?;
                } else {
                    next.verify(proof, None, &[]).map_err(|_| invalid())?;
                }
                if proof.height() != height
                    || expected.is_some_and(|digest| next.tip_digest() != Some(digest))
                {
                    return Err(invalid());
                }
                self.publish_native(height, proof)?;
                Some(next)
            } else {
                Some(self.publish_decision(
                    height,
                    step.finalized.as_ref().ok_or_else(invalid)?,
                    base,
                    expected,
                )?)
            }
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
    fn game_session_retention(&self) -> Option<GameSessionProofRetentionV1> {
        self.retention.lock().ok()?.take()
    }

    fn open(
        &self,
        genesis: &RecoveredGenesisV1,
        identity: &NodeIdentity,
    ) -> io::Result<PqFinalityPublisherV1> {
        self.output.require_same_lock(OWNER, &self.owner)?;
        let mut state = self.progress.lock().map_err(|_| invalid())?;
        let network = genesis.network;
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

    fn beacon(&self, network: NetworkId, height: u64) -> io::Result<Option<Vec<u8>>> {
        if network != self.network || height < 2 {
            return Err(invalid());
        }
        self.output.require_same_lock(OWNER, &self.owner)?;
        let name = beacon_name(height);
        let mut bytes = self.output.read_optional(&name, MAX_FREEZE_BYTES)?;
        if bytes.is_none()
            && let Some(source) = &self.committed_beacons
        {
            bytes = source.read_optional(&name, MAX_FREEZE_BYTES)?;
        }
        self.output.require_same_lock(OWNER, &self.owner)?;
        Ok(bytes.map(|mut bytes| std::mem::take(&mut *bytes)))
    }

    fn votes(&self, network: NetworkId, height: u64) -> Vec<Vec<u8>> {
        if network != self.network || height < 2 {
            return Vec::new();
        }
        let tick = {
            let Ok(mut state) = self.progress.lock() else {
                return Vec::new();
            };
            if state
                .latest
                .taira_activation_height()
                .is_some_and(|cut| height <= cut)
            {
                return Vec::new();
            }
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

type BeaconAttachment = dyn Fn(&State) -> io::Result<PrivateDirectory> + Send + Sync;

struct DeferredArchive<F> {
    commission: Mutex<Option<F>>,
    attach: Option<Box<BeaconAttachment>>,
    committed: OnceLock<PrivateDirectory>,
    history: Option<Box<dyn Fn() -> io::Result<Option<PrivateDirectory>> + Send + Sync>>,
    active: OnceLock<PqFinalityArchiveV1>,
}

impl<F> PqFinalityRuntimeV1 for DeferredArchive<F>
where
    F: FnOnce(&RecoveredGenesisV1, &NodeIdentity) -> io::Result<PqFinalityArchiveV1> + Send,
{
    fn attach_beacon_inbox(&self, state: &State) -> io::Result<()> {
        if let Some(attach) = &self.attach {
            if self.committed.get().is_some() || self.active.get().is_some() {
                return Err(invalid());
            }
            self.committed.set(attach(state)?).map_err(|_| invalid())?;
        }
        Ok(())
    }

    fn taira_history(&self) -> io::Result<Option<PrivateDirectory>> {
        self.history.as_ref().map_or(Ok(None), |open| open())
    }

    fn game_session_retention(&self) -> Option<GameSessionProofRetentionV1> {
        self.active.get()?.game_session_retention()
    }

    fn open(
        &self,
        genesis: &RecoveredGenesisV1,
        identity: &NodeIdentity,
    ) -> io::Result<PqFinalityPublisherV1> {
        let commission = self
            .commission
            .lock()
            .map_err(|_| invalid())?
            .take()
            .ok_or_else(invalid)?;
        let mut archive = commission(genesis, identity)?;
        if let Some(source) = self.committed.get() {
            archive = archive.with_committed_beacons(source.retain()?)?;
        }
        let publisher = archive.open(genesis, identity)?;
        self.active.set(archive).map_err(|_| invalid())?;
        Ok(publisher)
    }

    fn beacon(&self, network: NetworkId, height: u64) -> io::Result<Option<Vec<u8>>> {
        self.active
            .get()
            .ok_or_else(invalid)?
            .beacon(network, height)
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
    fn public_source_survives_deferred_commission_without_opening_custody_early() {
        let root = tempfile::tempdir().unwrap();
        let chain = fixture();
        let keys = roster();
        let genesis = initialized(&chain, &keys);
        let network = chain.network_id();
        let source = RecoveredGenesisV1::read(&chain.state().view()).unwrap();
        let validator = identity(&chain, 0);
        let committed = OwnerDirectory::open(root.path())
            .unwrap()
            .create_private_child("beacon-committed")
            .unwrap();
        let original = Arc::downgrade(chain.state());
        let custody = root.path().join("signer");
        let output = root.path().join("output");
        let signer_path = custody.clone();
        let runtime = PqFinalityArchiveV1::deferred_with_public_sources(
            move |state| {
                assert!(std::ptr::eq(state, original.upgrade().unwrap().as_ref()));
                publish_beacon(&committed, 2, b"public input")?;
                committed.retain()
            },
            || panic!("native attachment opened the Taira source"),
            move |_, identity| {
                let signer =
                    PqFinalitySignerV1::create(&signer_path, network, identity, keys[0].clone())
                        .unwrap();
                let publisher =
                    PqFinalityPublisherV1::new(signer, genesis, Default::default()).unwrap();
                PqFinalityArchiveV1::new(publisher, &output, &[])
            },
        );
        runtime.attach_beacon_inbox(chain.state()).unwrap();
        assert!(runtime.attach_beacon_inbox(chain.state()).is_err());
        assert!(!custody.exists());
        assert!(runtime.beacon(network, 2).is_err());
        let _publisher = runtime.open(&source, &validator).unwrap();
        assert_eq!(
            runtime.beacon(network, 2).unwrap().unwrap(),
            b"public input"
        );
    }

    #[test]
    fn original_freeze_survives_staging_and_archive_replay() {
        use iroha_crypto::{Algorithm, KeyPair};
        use iroha_data_model::sumeragi_finality::{
            pq_beacon::fixture::proposal, test_fixtures::NativeFinalityFixture,
        };

        let root = tempfile::tempdir().unwrap();
        let dir = OwnerDirectory::open(root.path())
            .unwrap()
            .create_private_child("archive")
            .unwrap();
        let mut chain = NativeFinalityFixture::start_pq_beacon("pq-archive-freeze");
        let keys: Vec<_> = (111..=114u8)
            .map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::MlDsa))
            .collect();
        let mut verifier = SumeragiPqVerifierV1::new(
            chain.genesis(),
            chain.network_id(),
            chain.chain_id(),
            chain.genesis_proof().committee.clone(),
            keys.iter().map(|key| key.public_key().clone()).collect(),
        )
        .unwrap();
        verifier.verify_genesis(chain.genesis_proof()).unwrap();
        assert_eq!(verifier.required_beacon_height(), Some(2));
        let signer = PqFinalitySignerV1::create_for_validator(
            &root.path().join("custody"),
            chain.network_id(),
            &chain.genesis_proof().committee[0].public_key,
            keys[0].clone(),
        )
        .unwrap();
        let publisher =
            PqFinalityPublisherV1::new(signer, verifier.clone(), Default::default()).unwrap();
        // A first native replay can commit the sideframe before a publisher
        // has opened signing custody and bound its empty output archive.
        let committed = OwnerDirectory::open(root.path())
            .unwrap()
            .create_private_child("beacon-committed")
            .unwrap();
        let round = chain.pq_beacon_round();
        let freeze = norito::encode_canonical(&proposal(&round)).unwrap();
        let marker = round.freeze_marker(&freeze).unwrap();
        let block = chain.block_with_submitted_work(chain.next_header());
        let proof = chain.certify_beacon_freeze(block, &marker);
        assert!(publish_beacon(&committed, 1, &freeze).is_err());
        assert!(publish_beacon(&committed, 2, &[]).is_err());
        publish_beacon(&committed, 2, &freeze).unwrap();
        publish_beacon(&committed, 2, &freeze).unwrap();
        let mut altered = freeze.clone();
        *altered.last_mut().unwrap() ^= 1;
        assert!(publish_beacon(&committed, 2, &altered).is_err());
        let archive = PqFinalityArchiveV1::new(publisher, dir.path(), &[]).unwrap();
        assert!(archive.beacon(chain.network_id(), 2).unwrap().is_none());
        let archive = archive
            .with_committed_beacons(committed.retain().unwrap())
            .unwrap();
        let staged = archive.beacon(chain.network_id(), 2).unwrap().unwrap();
        assert_eq!(staged.as_slice(), freeze);
        assert!(
            dir.read_optional(beacon_name(2), MAX_FREEZE_BYTES)
                .unwrap()
                .is_none()
        );
        assert!(verifier.challenge(&proof, None).is_err());
        assert!(
            verifier
                .challenge_with_beacon(&proof, None, Some(&altered))
                .is_err()
        );
        let challenge = verifier
            .challenge_with_beacon(&proof, None, Some(staged.as_slice()))
            .unwrap();
        let mut live = verifier.clone();
        let mut collector =
            PqVoteCollectorV1::new_with_beacon(&mut live, &proof, None, Some(&staged)).unwrap();
        for (seat, key) in keys.iter().take(challenge.quorum()).enumerate() {
            let intent = IntentV1 {
                height: 2,
                slot: u8::try_from(seat).unwrap(),
                message: *challenge.message(),
            };
            let signature = Signature::try_new(key.private_key(), challenge.message()).unwrap();
            let frame = VoteFrameV1::encode(chain.network_id(), intent, &signature).unwrap();
            collector.accept(&frame).unwrap();
        }
        let (block, votes) = collector.finish().unwrap();
        let decision = PqPublishedDecisionV1 {
            proof,
            next_keys: None,
            votes,
            beacon: Some(freeze),
            block,
        };
        let restored = archive
            .publish_decision(2, &decision, &verifier, live.tip_digest())
            .unwrap();
        assert_eq!(restored.tip_digest(), live.tip_digest());
        // Once independently verified, output takes precedence over a later
        // replacement of the original staging input.
        committed
            .write_atomic(beacon_name(2), &altered, PublishMode::Replace)
            .unwrap();
        assert_eq!(
            archive.beacon(chain.network_id(), 2).unwrap().unwrap(),
            staged
        );
        let mut retained = PqArchivedDecisionV1::read(dir.path(), 2).unwrap();
        let original = retained.beacon.take().unwrap();
        assert_eq!(original.as_slice(), staged.as_slice());
        assert!(retained.verify(&mut verifier).is_err());
        retained.beacon = Some(altered);
        assert!(retained.verify(&mut verifier).is_err());
        assert_eq!(verifier.authenticated_height(), Some(1));
        assert_eq!(verifier.required_beacon_height(), Some(2));
        retained.beacon = Some(original);
        assert_eq!(retained.verify(&mut verifier).unwrap().height(), 2);
        assert_eq!(verifier.required_beacon_height(), Some(3));
        assert_eq!(verifier.tip_digest(), Some(challenge.message()));
    }

    #[test]
    fn staged_taira_decode_distinguishes_an_enclosing_refusal_from_bad_storage() {
        let root = tempfile::tempdir().unwrap();
        let dir = OwnerDirectory::open(root.path())
            .unwrap()
            .create_private_child("taira-history")
            .unwrap();
        let bytes = include_bytes!("../../../../../../fixtures/sumeragi/taira-adoption/2.norito");
        dir.write_atomic("2.norito", bytes, PublishMode::CreateNew)
            .unwrap();
        let read = || PqArchivedDecisionV1::read_staged_taira(&dir, 2);
        let limited = norito::with_decode_limits_scope(
            norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, 64),
            read,
        );
        let Err(Attempt::Deferred(original)) = limited else {
            panic!("original enclosing decoder refusal must survive staging");
        };
        assert_eq!(
            original.decode_refusal().unwrap().kind(),
            norito::core::DecodeLocalRefusalKind::EnclosingLimit
        );
        assert_eq!(read().unwrap().height(), 2);
        dir.write_atomic("2.norito", &bytes[..bytes.len() - 1], PublishMode::Replace)
            .unwrap();
        assert!(
            matches!(read(), Err(Attempt::Rejected(error)) if error.kind() == io::ErrorKind::InvalidData)
        );
    }

    #[test]
    fn local_staging_requires_a_canonical_proof_at_the_requested_height() {
        let root = tempfile::tempdir().unwrap();
        let dir = OwnerDirectory::open(root.path())
            .unwrap()
            .create_private_child("taira-history")
            .unwrap();
        let chain = fixture();
        let source = RecoveredGenesisV1::read(&chain.state().view()).unwrap();
        assert!(PqArchivedDecisionV1::read_staged_taira(&dir, 1).is_err());
        let bytes = norito::encode_canonical(&source.proof).unwrap();
        for name in ["1.norito", "2.norito"] {
            dir.write_atomic(name, &bytes, PublishMode::CreateNew)
                .unwrap();
        }
        assert_eq!(
            PqArchivedDecisionV1::read_staged_taira(&dir, 1).unwrap(),
            source.proof
        );
        dir.write_atomic(beacon_name(1), b"x", PublishMode::CreateNew)
            .unwrap();
        assert!(PqArchivedDecisionV1::read_staged_taira(&dir, 1).is_err());
        assert!(dir.remove_private(beacon_name(1)).unwrap());
        assert!(PqArchivedDecisionV1::read_staged_taira(&dir, 0).is_err());
        assert!(PqArchivedDecisionV1::read_staged_taira(&dir, 2).is_err());
        let mut changed = bytes;
        changed.push(0);
        dir.write_atomic("1.norito", &changed, PublishMode::Replace)
            .unwrap();
        assert!(PqArchivedDecisionV1::read_staged_taira(&dir, 1).is_err());
        let runtime = PqFinalityArchiveV1::deferred_with_public_sources(
            |_| panic!("history recovery must not attach a beacon source"),
            move || PrivateDirectory::open(dir.path()).map(Some),
            |_, _| Err(invalid()),
        );
        assert!(runtime.taira_history().unwrap().is_some());
    }

    #[test]
    fn publishes_public_votes_and_replays_archived_quorums_across_crashes() {
        let root = tempfile::tempdir().unwrap();
        let mut chain = fixture();
        chain.commit(Vec::new());
        chain.commit(Vec::new());
        let keys = roster();
        let genesis = initialized(&chain, &keys);
        let network = chain.network_id();
        let source = RecoveredGenesisV1::read(&chain.state().view()).unwrap();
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
            let worker = archive.open(&source, &validator).unwrap();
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
            let mut worker = peer.open(&source, &identity(&chain, slot)).unwrap();
            let pending = worker.step(&view, &[]).unwrap();
            assert!(pending.finalized.is_none());
            assert!(peer.publish(network, &pending));
            assert!(PqArchivedDecisionV1::read(path, 2).is_err());
        }
        let signer =
            PqFinalitySignerV1::create(&custody, network, &validator, keys[0].clone()).unwrap();
        let archive = PqFinalityArchiveV1::new(publisher(signer), &output, &mirrors).unwrap();
        assert!(archive.open(&source, &identity(&chain, 1)).is_err());
        let mut worker = archive.open(&source, &validator).unwrap();
        assert!(archive.open(&source, &validator).is_err());
        // The local reader never imports a mirror's sideframe.
        let foreign = PrivateDirectory::open(&mirrors[0]).unwrap();
        publish_beacon(&foreign, 2, b"untrusted mirror frame").unwrap();
        assert!(archive.beacon(network, 2).unwrap().is_none());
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
        assert!(archive.publish_native(2, &retrieved.proof).is_err());
        let history = PrivateDirectory::open_or_create(root.path().join("history")).unwrap();
        let bytes = norito::encode_canonical(&retrieved.proof).unwrap();
        history
            .write_atomic(native_name(2), &bytes, PublishMode::CreateNew)
            .unwrap();
        history
            .write_atomic(native_name(3), &bytes, PublishMode::CreateNew)
            .unwrap();
        assert_eq!(
            PqArchivedDecisionV1::read_taira_native(history.path(), 2).unwrap(),
            retrieved.proof
        );
        assert!(PqArchivedDecisionV1::read_taira_native(history.path(), 1).is_err());
        assert!(PqArchivedDecisionV1::read_taira_native(history.path(), 3).is_err());
        assert!(PqArchivedDecisionV1::read(history.path(), 2).is_err());
        publish_beacon(&history, 2, b"surplus").unwrap();
        assert!(PqArchivedDecisionV1::read_taira_native(history.path(), 2).is_err());
        assert!(genesis.clone().verify(&retrieved.proof, None, &[]).is_err());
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
        let mut worker = archive.open(&source, &validator).unwrap();
        assert!(archive.open(&source, &validator).is_err());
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
        // A replica with no separate decision export must recover twice
        // without a mirror, a new vote, or a write of the missing decision.
        let original_quorum = read(quorum_name(2));
        for _ in 0..2 {
            let (archive, mut worker) = reopen();
            let archive = archive.without_decision_export();
            let replay = archive.votes(network, 2);
            let step = worker
                .step(&view, &replay.iter().map(Vec::as_slice).collect::<Vec<_>>())
                .unwrap();
            assert!(step.local_frame.is_none() && step.finalized.is_some());
            assert!(archive.publish(network, &step));
            assert!(archive.publish(network, &step));
            assert_eq!(read(quorum_name(2)), original_quorum);
            assert_eq!(read(vote_name(2)), original_vote);
            assert!(!output.join(decision_name(2)).exists());
            assert_eq!(worker.next_height(), Some(3));
        }
        // Full output remains the default and can reconstruct the same bytes.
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
        let source = RecoveredGenesisV1::read(&chain.state().view()).unwrap();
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
        let mut worker = archive.open(&source, &identity(&chain, 0)).unwrap();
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
