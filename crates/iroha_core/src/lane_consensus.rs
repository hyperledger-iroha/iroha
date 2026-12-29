//! Lane-local block vote validation, session caching, and QC aggregation helpers.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::Instant;

use iroha_crypto::PrivateKey;
use iroha_crypto::{Algorithm, Hash, HashOf, PublicKey, Signature};
use iroha_data_model::merge::MergeSignerProof;
use iroha_data_model::{
    block::{
        AUTONOMOUS_LANE_PAYLOAD_ENVELOPE_VERSION_V1, AutonomousLanePayloadEnvelopeV1, BlockHeader,
        consensus::{
            CertPhase, LaneBlockProposalPayloadHintV1, LaneBlockProposalV1, LaneBlockQcV1,
            LaneBlockVoteBodyV1, LanePayloadAvailabilityBodyV1, LanePayloadAvailabilityQcV1,
            NativeAmxReceipt, SumeragiLanePayloadOwnership,
        },
        consensus_v2::HeightContextId,
    },
    consensus::VALIDATOR_SET_HASH_VERSION_V1,
    merge::{
        LaneDrainCertificateBodyV1, LaneDrainCertificateV1, LaneDrainFrontierV1, LaneDrainIntentV1,
        MAX_MERGE_EXECUTION_AUTONOMOUS_SOURCE_BYTES, MAX_MERGE_EXECUTION_ENTRYPOINTS,
        MAX_MERGE_EXECUTION_SOURCE_BUNDLE_BYTES, lane_drain_empty_unresolved_evidence_root,
    },
    nexus::{DataSpaceId, LaneId},
    peer::PeerId,
    transaction::signed::TransactionEntrypoint,
};
use iroha_logger::prelude::*;
use norito::codec::{Decode, Encode};
use thiserror::Error;

use crate::{
    json_macros::{JsonDeserialize, JsonSerialize},
    kura::LaneReadyAuthorization,
    queue::{LaneQueueReservationKeyV2, RouteLegRole, RoutingPlan},
    tx::AcceptedTransaction,
};

/// Maximum executable entrypoints retained in one autonomous lane payload.
///
/// The proposal path applies tighter configured block limits. This hard ceiling
/// is a final defence for artifacts recovered from untrusted storage or future
/// lane-local transport.
pub(crate) const MAX_LANE_EXECUTABLE_ENTRYPOINTS: usize = MAX_MERGE_EXECUTION_ENTRYPOINTS;

/// Maximum lane validators admitted into one vote or certificate.
pub(crate) const MAX_LANE_BLOCK_VALIDATORS: usize =
    iroha_data_model::consensus::MAX_LANE_CONSENSUS_VALIDATORS;
/// Canonical compressed BLS-normal signature and proof-of-possession length.
pub(crate) const LANE_BLS_PROOF_BYTES: usize = 96;
/// Maximum canonical READY body bytes before signing or hashing.
pub(crate) const MAX_LANE_PAYLOAD_AVAILABILITY_BODY_BYTES: usize = 4 * 1024;
/// Maximum self-contained READY QC bytes admitted from wire or storage.
pub(crate) const MAX_LANE_PAYLOAD_AVAILABILITY_QC_BYTES: usize = 64 * 1024;
/// Maximum self-contained lane drain certificate bytes admitted from wire or storage.
pub(crate) const MAX_LANE_DRAIN_CERTIFICATE_BYTES: usize = 64 * 1024;
/// Maximum canonical lane drain vote bytes admitted before signature verification.
pub(crate) const MAX_LANE_DRAIN_VOTE_BYTES: usize = 16 * 1024;
/// Maximum UTF-8 bytes retained for the READY consensus-domain tag.
const MAX_LANE_AVAILABILITY_QC_MODE_TAG_BYTES: usize = 256;
const MAX_LANE_NEW_VIEW_QC_MODE_TAG_BYTES: usize = 256;

/// Bytes reserved below the default consensus frame cap for the authenticated
/// view/QC envelope and the later globally certified merge transcript.
#[cfg(test)]
pub(crate) const LANE_EXECUTABLE_ENVELOPE_HEADROOM_BYTES: usize =
    iroha_config::parameters::defaults::network::MAX_FRAME_BYTES_CONSENSUS.get()
        - MAX_LANE_EXECUTABLE_PAYLOAD_BYTES;
/// Maximum canonical Norito body bytes retained for one autonomous lane payload.
///
/// The payload body is at most half of one authenticated source bundle because
/// that bundle also carries availability, view-change, prepare, commit, and PoP
/// evidence. The global merge batch then has a separate bounded budget for the
/// repeated executable transcript, deterministic results, and settlement.
pub(crate) const MAX_LANE_EXECUTABLE_PAYLOAD_BYTES: usize =
    MAX_MERGE_EXECUTION_SOURCE_BUNDLE_BYTES / 2;

/// Resource budget for decoding one untrusted canonical payload frame.
const AUTONOMOUS_LANE_PAYLOAD_DECODE_LIMITS: norito::DecodeLimits = norito::DecodeLimits::new(
    MAX_LANE_EXECUTABLE_ENTRYPOINTS,
    MAX_MERGE_EXECUTION_AUTONOMOUS_SOURCE_BYTES,
    MAX_LANE_EXECUTABLE_ENTRYPOINTS * 256,
    MAX_MERGE_EXECUTION_SOURCE_BUNDLE_BYTES * 4,
    128,
);

/// Current producer-authenticated executable payload layout.
///
/// Version two removes the advisory global block hint from both authenticated
/// preimages. Version one and unknown versions fail closed.
pub(crate) const LANE_EXECUTABLE_PAYLOAD_VERSION_V2: u8 = 2;

/// Return the unique height-rotated author for an autonomous lane block.
///
/// Autonomous authorship is independent of the global carrier view. A zero
/// lane height or empty committee has no valid author and therefore fails
/// closed at every caller.
pub(crate) fn deterministic_lane_author(
    validator_set: &[PeerId],
    lane_block_height: u64,
) -> Option<&PeerId> {
    let author_offset = lane_block_height.checked_sub(1)?;
    let validator_count = u64::try_from(validator_set.len()).ok()?;
    if validator_count == 0 {
        return None;
    }
    let author_index = usize::try_from(author_offset % validator_count).ok()?;
    validator_set.get(author_index)
}

/// Maximum authenticated view transitions retained for one lane height.
pub(crate) const MAX_LANE_NEW_VIEW_CERTIFICATES: usize = 256;

/// Canonical, producer-authenticated executable payload for one lane height.
///
/// `payload_hash` deliberately excludes the advisory global proposal hint, the
/// lane view cursor, and the producer. It is therefore stable when the
/// finalized carrier hint is attached or an authenticated NewView certificate
/// advances the synthetic retransmission cursor. The producer signature also
/// excludes only the advisory hint while separately binding the payload hash
/// to the immutable certification proposal.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct LaneExecutablePayloadV1 {
    /// Artifact schema version. Only version two is accepted.
    pub version: u8,
    /// Hash of the chain identifier that owns this payload.
    pub chain_id_hash: Hash,
    /// Consensus epoch at the proposal height.
    pub epoch: u64,
    /// First canonical proposal that advertised this executable payload.
    pub origin_proposal: LaneBlockProposalV1,
    /// Canonical hashes of `entrypoints`, in descriptor order.
    pub entrypoint_hashes: Vec<Hash>,
    /// Executable transaction entrypoints owned by the lane.
    pub entrypoints: Vec<TransactionEntrypoint>,
    /// Exact queue reservation identities in entrypoint order. Every payload
    /// binds one reservation per entrypoint.
    pub reservation_keys: Vec<LaneQueueReservationKeyV2>,
    /// Full coordinator/participant routing plans in entrypoint order.
    pub routing_plans: Vec<RoutingPlan>,
    /// Native AMX certificates aligned exactly with entrypoints and routing plans.
    ///
    /// Autonomous payloads carry one element per entrypoint: `Some` for a
    /// cross-dataspace native AMX plan and `None` for a single-route plan.
    pub native_amx_receipts: Vec<Option<NativeAmxReceipt>>,
    /// View-neutral digest of chain, epoch, lane coordinates, predecessor,
    /// committee, and every exact entrypoint/reservation/routing/receipt tuple.
    pub payload_hash: Hash,
    /// Lane committee member that authenticated the origin payload.
    pub producer: PeerId,
    /// BLS-normal signature over the producer-bound payload preimage.
    pub producer_signature: Vec<u8>,
}

#[derive(Clone, Debug, Encode)]
struct LaneExecutablePayloadPreimage {
    purpose: String,
    version: u8,
    chain_id_hash: Hash,
    epoch: u64,
    lane_id: LaneId,
    dataspace_id: DataSpaceId,
    lane_incarnation: Hash,
    proposal_height: u64,
    previous_lane_block_height: u64,
    previous_lane_block_descriptor_hash: Option<Hash>,
    lane_block_height: u64,
    accepted_candidate_indices: Vec<u64>,
    accepted_transaction_hashes: Vec<Hash>,
    validator_set_hash_version: u16,
    validator_set_hash: HashOf<Vec<PeerId>>,
    validator_set: Vec<PeerId>,
    validator_count: u32,
    min_quorum: u32,
    qc_mode_tag: String,
    entrypoints: Vec<TransactionEntrypoint>,
    reservation_keys: Vec<LaneQueueReservationKeyV2>,
    routing_plans: Vec<RoutingPlan>,
    native_amx_receipts: Vec<Option<NativeAmxReceipt>>,
}

#[derive(Clone, Debug, Encode)]
struct LaneExecutablePayloadSignaturePreimage {
    purpose: String,
    version: u8,
    chain_id_hash: Hash,
    epoch: u64,
    origin_proposal_hash: Hash,
    origin_descriptor_hash: Hash,
    origin_lane_block_view: u64,
    payload_hash: Hash,
    producer: PeerId,
}

/// Authenticated request to advance one lane height to the next view while
/// retaining the exact executable payload.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Encode, Decode)]
pub struct LaneBlockNewViewBodyV1 {
    /// Certificate schema version. Only version one is accepted.
    pub version: u8,
    /// Hash of the chain identifier that owns this transition.
    pub chain_id_hash: Hash,
    /// Consensus epoch at the proposal height.
    pub epoch: u64,
    /// Lane whose view advances.
    pub lane_id: LaneId,
    /// Dataspace bound to the lane.
    pub dataspace_id: DataSpaceId,
    /// Exact active lane incarnation commitment.
    pub lane_incarnation: Hash,
    /// Global compatibility height that selected the lane work.
    pub proposal_height: u64,
    /// Lane-local height whose view advances.
    pub lane_block_height: u64,
    /// Synthetic cursor view containing the retained origin identity.
    pub from_view: u64,
    /// Exact next view authorized by this body.
    pub target_view: u64,
    /// Cursor proposal digest retained across the transition.
    pub locked_proposal_hash: Hash,
    /// Cursor descriptor digest retained across the transition.
    pub locked_descriptor_hash: Hash,
    /// View-neutral executable payload digest retained across the transition.
    pub executable_payload_hash: Hash,
    /// Version of the validator-set hashing scheme.
    pub validator_set_hash_version: u16,
    /// Hash of the canonical lane committee.
    pub validator_set_hash: HashOf<Vec<PeerId>>,
    /// Number of validators in the lane committee.
    pub validator_count: u32,
    /// Minimum distinct signers required for this transition.
    pub min_quorum: u32,
    /// Lane consensus domain tag.
    pub qc_mode_tag: String,
}

impl LaneBlockNewViewBodyV1 {
    /// Canonical, chain-bound BLS signature preimage.
    ///
    /// # Errors
    ///
    /// Returns [`LaneAutonomousArtifactError::InvalidNewViewBody`] if the
    /// canonical encoder rejects the body.
    pub(crate) fn signature_preimage(&self) -> Result<Vec<u8>, LaneAutonomousArtifactError> {
        let mut out = Vec::with_capacity(512);
        out.extend_from_slice(b"iroha:nexus:lane-new-view:v1");
        let encoded = norito::encode_canonical(self)
            .map_err(|_| LaneAutonomousArtifactError::InvalidNewViewBody)?;
        out.extend_from_slice(&encoded);
        Ok(out)
    }
}

/// Individual committee vote for a lane-local view transition.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct LaneBlockNewViewVoteV1 {
    /// Common body signed by the committee member.
    pub body: LaneBlockNewViewBodyV1,
    /// Committee member producing the vote.
    pub signer: PeerId,
    /// BLS-normal signature over `body.signature_preimage()`.
    pub bls_signature: Vec<u8>,
}

/// Individual authoritative-lane-committee vote closing an incarnation at an
/// exact globally merged frontier.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct LaneDrainVoteV1 {
    /// Common drain body signed by the committee member.
    pub body: LaneDrainCertificateBodyV1,
    /// Committee member producing the vote.
    pub signer: PeerId,
    /// BLS proof of possession for `signer`, retained for restart-safe aggregation.
    pub proof_of_possession: Vec<u8>,
    /// BLS-normal signature over `body.signature_preimage()`.
    pub bls_signature: Vec<u8>,
}

/// Immutable identity used to detect one drain signer's conflicting decisions.
///
/// The intent hash deliberately excludes the mutable final frontier: a signer
/// may refresh its vote only when that frontier advances monotonically for the
/// same immutable drain intent.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct LaneDrainRemoteSignerContext {
    intent_hash: HashOf<LaneDrainIntentV1>,
    signer: PeerId,
}

/// Most recent accepted frontier decision for one signer and drain intent.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LaneDrainRemoteSignerDecision {
    body_digest: Hash,
    final_frontier: LaneDrainFrontierV1,
    last_seen: Instant,
}

/// Bounded in-memory collector for votes over one canonical lane-drain body.
///
/// Signer decisions survive a monotonic frontier refresh for the same intent,
/// so a same-height conflict or frontier regression remains quarantined even
/// after the active body changes. A distinct intent starts a fresh lifecycle.
#[derive(Debug)]
pub(crate) struct LaneDrainVoteState {
    active_body: Option<LaneDrainCertificateBodyV1>,
    votes: BTreeMap<PeerId, LaneDrainVoteV1>,
    remote_signers: BTreeMap<LaneDrainRemoteSignerContext, LaneDrainRemoteSignerDecision>,
    remote_equivocators: BTreeMap<LaneDrainRemoteSignerContext, Instant>,
    certificate: Option<LaneDrainCertificateV1>,
}

/// Return the canonical, duplicate-free union of lane and global recipients.
///
/// The local peer is excluded because its vote is inserted directly before the
/// network broadcast. `BTreeSet` ordering makes the fan-out deterministic.
pub(crate) fn lane_drain_vote_recipients(
    lane_committee: &[PeerId],
    global_committee: &[PeerId],
    local_peer: &PeerId,
) -> Vec<PeerId> {
    lane_committee
        .iter()
        .chain(global_committee)
        .filter(|peer| *peer != local_peer)
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

impl LaneDrainVoteState {
    const MAX_REMOTE_SIGNERS: usize = 4_096;

    /// Create an empty drain-vote collector.
    pub(crate) fn new() -> Self {
        Self {
            active_body: None,
            votes: BTreeMap::new(),
            remote_signers: BTreeMap::new(),
            remote_equivocators: BTreeMap::new(),
            certificate: None,
        }
    }

    /// Return the exact body currently eligible to receive votes.
    pub(crate) fn active_body(&self) -> Option<&LaneDrainCertificateBodyV1> {
        self.active_body.as_ref()
    }

    /// Return accepted votes keyed by their unique signer.
    pub(crate) fn votes(&self) -> &BTreeMap<PeerId, LaneDrainVoteV1> {
        &self.votes
    }

    /// Return the aggregate certificate, when the caller has sealed one.
    pub(crate) fn certificate(&self) -> Option<&LaneDrainCertificateV1> {
        self.certificate.as_ref()
    }

    /// Install the aggregate certificate for the active body.
    pub(crate) fn set_certificate(&mut self, certificate: LaneDrainCertificateV1) {
        self.certificate = Some(certificate);
    }

    fn body_digest(body: &LaneDrainCertificateBodyV1) -> Hash {
        Hash::new(body.signature_preimage())
    }

    /// Select the canonical body, resetting per-body votes and certificates.
    ///
    /// Decisions and quarantines are retained only while the immutable drain
    /// intent remains identical, allowing strictly higher frontier refreshes
    /// without forgetting prior signer behavior.
    pub(crate) fn retain_body(&mut self, body: Option<LaneDrainCertificateBodyV1>) {
        if self.active_body.as_ref() == body.as_ref() {
            return;
        }
        let retains_intent_decisions = self
            .active_body
            .as_ref()
            .zip(body.as_ref())
            .is_some_and(|(active, next)| active.intent == next.intent);
        self.active_body = body;
        self.votes.clear();
        // A final frontier can advance while pre-close, already-certified work
        // is globally applied. Keep signer decisions for the same immutable
        // intent so same-height drift and frontier regression remain detectable;
        // `insert_vote` permits only a strictly higher refreshed frontier. A
        // different/no intent is a distinct lifecycle and drops the cache.
        if !retains_intent_decisions {
            self.remote_signers.clear();
            self.remote_equivocators.clear();
        }
        self.certificate = None;
    }

    /// Insert a vote for the active canonical body.
    ///
    /// A signer may replace its decision only with a strictly higher frontier
    /// for the same immutable intent. Same-height drift and regression remove
    /// its vote and quarantine it for that intent's remaining lifetime.
    pub(crate) fn insert_vote(
        &mut self,
        vote: LaneDrainVoteV1,
        now: Instant,
    ) -> Result<bool, &'static str> {
        vote.validate_ingress()
            .map_err(|_| "vote failed lane-drain ingress validation")?;
        let context = LaneDrainRemoteSignerContext {
            intent_hash: vote.body.intent.canonical_hash(),
            signer: vote.signer.clone(),
        };
        if self.remote_equivocators.contains_key(&context) {
            return Err("signer already equivocated for this drain intent");
        }
        let body_digest = Self::body_digest(&vote.body);
        if let Some(existing) = self.remote_signers.get(&context)
            && existing.body_digest != body_digest
        {
            if vote.body.final_frontier.lane_block_height
                <= existing.final_frontier.lane_block_height
            {
                self.remote_signers.remove(&context);
                self.remote_equivocators.insert(context.clone(), now);
                self.votes.remove(&context.signer);
                self.certificate = None;
                self.prune_remote_signers();
                return Err("signer equivocated or regressed across drain bodies");
            }
        }
        if self.active_body.as_ref() != Some(&vote.body) {
            return Err("vote does not match the active canonical drain body");
        }
        self.remote_signers.insert(
            context,
            LaneDrainRemoteSignerDecision {
                body_digest,
                final_frontier: vote.body.final_frontier,
                last_seen: now,
            },
        );
        let changed = self
            .votes
            .insert(vote.signer.clone(), vote.clone())
            .as_ref()
            != Some(&vote);
        self.prune_remote_signers();
        Ok(changed)
    }

    fn prune_remote_signers(&mut self) {
        while self.remote_signers.len() > Self::MAX_REMOTE_SIGNERS {
            let oldest = self
                .remote_signers
                .iter()
                .min_by_key(|(context, decision)| (decision.last_seen, (*context).clone()))
                .map(|(context, _)| context.clone());
            let Some(oldest) = oldest else { break };
            self.remote_signers.remove(&oldest);
            self.votes.remove(&oldest.signer);
        }
        while self.remote_equivocators.len() > Self::MAX_REMOTE_SIGNERS {
            let oldest = self
                .remote_equivocators
                .iter()
                .min_by_key(|(context, observed)| (**observed, (*context).clone()))
                .map(|(context, _)| context.clone());
            let Some(oldest) = oldest else { break };
            self.remote_equivocators.remove(&oldest);
        }
    }
}

/// Individual READY vote for one exact autonomous lane executable payload.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, JsonSerialize, JsonDeserialize)]
pub struct LanePayloadAvailabilityVoteV1 {
    /// Exact payload/session body signed by the committee member.
    pub body: LanePayloadAvailabilityBodyV1,
    /// Committee member that durably retained the payload before signing.
    pub signer: PeerId,
    /// PoPs aligned with the exact historical committee order.
    pub validator_set_pops: Vec<Vec<u8>>,
    /// BLS-normal signature over `body.signature_preimage()`.
    pub bls_signature: Vec<u8>,
}

/// Quorum certificate authorizing one lane-local view transition.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct LaneBlockNewViewCertificateV1 {
    /// Body certified by the aggregate signature.
    pub body: LaneBlockNewViewBodyV1,
    /// Canonical validator order indexed by `signers_bitmap`.
    pub validator_set: Vec<PeerId>,
    /// Compact signer bitmap (LSB-first).
    pub signers_bitmap: Vec<u8>,
    /// BLS12-381 aggregate signature bytes.
    pub bls_aggregate_signature: Vec<u8>,
}

/// Persistable NewView certificate plus the exact PoPs needed to verify it
/// after restart without trusting current mutable topology state.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub(crate) struct DurableLaneBlockNewViewCertificateV1 {
    /// Authenticated lane-local NewView certificate.
    pub(crate) certificate: LaneBlockNewViewCertificateV1,
    /// Proofs of possession for exactly the selected certificate signers.
    pub(crate) signer_pops: BTreeMap<PublicKey, Vec<u8>>,
}

/// Restart-verifiable lane payload availability certificate.
///
/// An autonomous prepare vote carries a separate, domain-separated READY
/// signature only after the signer validates and durably persists the exact
/// producer-authenticated payload. The prepare QC embeds the aggregate READY
/// certificate and historical signer PoPs, so no unsigned sidecar field is
/// trusted after restart. This certificate always names
/// [`LaneExecutablePayloadV1::origin_proposal`]: NewView certificates may move
/// a synthetic lane-local cursor, but must never create a second availability
/// or certification subject for the immutable payload.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub(crate) struct DurableLanePayloadAvailabilityCertificateV1 {
    /// Prepare QC containing the exact aggregate READY certificate.
    pub(crate) certificate: LaneBlockQcV1,
}

/// Restart-verifiable compaction point for an authenticated lane view chain.
///
/// The quorum certificate signs the exact `source_proposal` and authorizes the
/// exact next-view `target_proposal`. Both proposals are retained so restart
/// validation never has to trust a mutable topology, an implicit view number,
/// or certificates that were deliberately compacted away.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub(crate) struct DurableLaneBlockViewCheckpointV1 {
    /// Synthetic cursor proposal locked by the compacting NewView quorum.
    pub(crate) source_proposal: LaneBlockProposalV1,
    /// Synthetic next-view cursor authorized by `certificate`.
    pub(crate) target_proposal: LaneBlockProposalV1,
    /// Quorum-authenticated transition, including restart-verifiable PoPs.
    pub(crate) certificate: DurableLaneBlockNewViewCertificateV1,
}

/// Failure while building or validating a lane drain vote or certificate.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub(crate) enum LaneDrainCertificateError {
    /// The intent or certificate uses an unsupported schema version.
    #[error("unsupported lane drain certificate version")]
    UnsupportedVersion,
    /// Intent coordinates, frontier, or committee shape are malformed.
    #[error("lane drain intent is malformed")]
    InvalidIntent,
    /// The certified final frontier precedes the frontier recorded by the intent.
    #[error("lane drain certificate regresses the initial merged frontier")]
    FrontierRegression,
    /// A zero/non-zero frontier was paired with the wrong optional descriptor hash shape.
    #[error("lane drain frontier descriptor hash shape is invalid")]
    FrontierHashMismatch,
    /// Frontier route/incarnation differs from its enclosing intent.
    #[error("lane drain frontier route or incarnation is invalid")]
    FrontierRouteMismatch,
    /// Native evidence is malformed or inconsistent with the bound frontier.
    #[error("lane drain Native frontier evidence is invalid")]
    InvalidFrontierEvidence,
    /// The frontier does not certify the canonical empty unresolved-evidence root.
    #[error("lane drain frontier still binds unresolved evidence")]
    UnresolvedEvidence,
    /// The supplied validator set does not match the intent's exact committee commitment.
    #[error("lane drain validator set is invalid")]
    InvalidValidatorSet,
    /// A vote signer is absent from the exact drain committee.
    #[error("lane drain vote signer is not in committee")]
    SignerNotInCommittee,
    /// The same drain signer appeared more than once.
    #[error("duplicate lane drain vote signer")]
    DuplicateSigner,
    /// Drain votes certify different bodies.
    #[error("lane drain vote body mismatch")]
    BodyMismatch,
    /// An individual drain vote signature is malformed or invalid.
    #[error("lane drain vote signature is invalid")]
    InvalidVoteSignature,
    /// A lane drain vote exceeds its control-plane byte envelope.
    #[error("lane drain vote exceeds its byte limit")]
    VoteTooLarge,
    /// The signer bitmap is malformed, has padding bits, or names an out-of-range signer.
    #[error("lane drain signer bitmap is invalid")]
    InvalidBitmap,
    /// The drain certificate does not contain enough distinct committee signatures.
    #[error("lane drain certificate quorum is not met")]
    QuorumNotMet,
    /// A selected signer's PoP is absent, reordered, malformed, or invalid.
    #[error("lane drain signer proof of possession is invalid")]
    InvalidProofOfPossession,
    /// Aggregate signature construction or verification failed.
    #[error("lane drain aggregate signature is invalid")]
    InvalidAggregateSignature,
    /// The self-contained certificate exceeds its protocol byte limit.
    #[error("lane drain certificate exceeds its byte limit")]
    CertificateTooLarge,
}

/// Failure while building or validating an autonomous lane payload or NewView proof.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub(crate) enum LaneAutonomousArtifactError {
    /// An unsupported artifact version was supplied.
    #[error("unsupported autonomous lane artifact version")]
    UnsupportedVersion,
    /// The embedded standalone lane proposal is invalid.
    #[error("invalid autonomous lane proposal")]
    InvalidProposal,
    /// The artifact belongs to another chain or epoch.
    #[error("autonomous lane artifact chain or epoch mismatch")]
    ChainOrEpochMismatch,
    /// Entrypoint count exceeds the defensive hard limit.
    #[error("autonomous lane payload entrypoint limit exceeded")]
    EntrypointLimitExceeded,
    /// Canonical entrypoint bytes exceed the defensive hard limit.
    #[error("autonomous lane payload byte limit exceeded")]
    PayloadByteLimitExceeded,
    /// Entrypoints do not match the descriptor hashes.
    #[error("autonomous lane payload entrypoints do not match descriptor")]
    EntrypointMismatch,
    /// Durable queue reservations do not exactly bind the executable payload.
    #[error("autonomous lane payload reservation bindings do not match payload")]
    ReservationMismatch,
    /// Full routing plans do not exactly bind coordinator-owned execution.
    #[error("autonomous lane payload routing plans do not match payload")]
    RoutingPlanMismatch,
    /// Native AMX receipts are missing, extra, reordered, or do not bind the exact session.
    #[error("autonomous lane payload native AMX receipts do not match payload")]
    NativeAmxReceiptMismatch,
    /// Canonical payload hashing failed or the stored digest mismatched.
    #[error("autonomous lane payload hash mismatch")]
    PayloadHashMismatch,
    /// Payload producer is not a member of the lane committee.
    #[error("autonomous lane payload producer is not in committee")]
    ProducerNotInCommittee,
    /// Payload producer is not the height-rotated lane author.
    #[error("autonomous lane payload producer is not the deterministic lane author")]
    ProducerNotDeterministicAuthor,
    /// Payload producer is not a BLS-normal consensus identity.
    #[error("autonomous lane payload producer is not BLS-normal")]
    ProducerNotBlsNormal,
    /// Producer signature is missing, malformed, or invalid.
    #[error("autonomous lane payload producer signature is invalid")]
    InvalidProducerSignature,
    /// A global block hint was attached where canonical pre-anchor bytes were required.
    #[error("autonomous lane payload global anchor hint is invalid")]
    InvalidGlobalAnchorHint,
    /// Canonical payload bytes are malformed, non-canonical, or contain trailing data.
    #[error("autonomous lane payload canonical encoding is invalid")]
    InvalidCanonicalPayloadEncoding,
    /// Envelope identity fields do not exactly match the authenticated payload.
    #[error("autonomous lane payload envelope identity mismatch")]
    PayloadEnvelopeMismatch,
    /// The complete framed payload or envelope exceeds its protocol budget.
    #[error("autonomous lane payload envelope byte limit exceeded")]
    PayloadEnvelopeByteLimitExceeded,
    /// NewView body is malformed, stale, or skips a view.
    #[error("lane NewView body is malformed")]
    InvalidNewViewBody,
    /// NewView signer is not in the certified committee.
    #[error("lane NewView signer is not in committee")]
    NewViewSignerNotInCommittee,
    /// NewView vote signature is invalid.
    #[error("lane NewView vote signature is invalid")]
    InvalidNewViewSignature,
    /// The same signer appeared more than once.
    #[error("duplicate lane NewView signer")]
    DuplicateNewViewSigner,
    /// Votes or certificate signers do not reach the bound quorum.
    #[error("lane NewView quorum is not met")]
    NewViewQuorumNotMet,
    /// Certificate bitmap is malformed.
    #[error("lane NewView signer bitmap is malformed")]
    InvalidNewViewBitmap,
    /// Required signer proof of possession is absent or invalid.
    #[error("lane NewView signer proof of possession is invalid")]
    InvalidNewViewPop,
    /// Aggregate signature is missing, malformed, or invalid.
    #[error("lane NewView aggregate signature is invalid")]
    InvalidNewViewAggregate,
    /// Votes certify different NewView bodies.
    #[error("lane NewView vote body mismatch")]
    NewViewBodyMismatch,
    /// NewView body does not bind the supplied source proposal and payload.
    #[error("lane NewView transition source mismatch")]
    NewViewSourceMismatch,
    /// Target proposal is not the deterministic next-view form of the source.
    #[error("lane NewView target proposal mismatch")]
    NewViewTargetMismatch,
    /// View arithmetic overflowed.
    #[error("lane NewView target overflow")]
    NewViewOverflow,
    /// BLS aggregation failed.
    #[error("lane NewView signature aggregation failed")]
    NewViewAggregation,
    /// Availability certificate does not bind the exact executable payload.
    #[error("lane payload availability certificate does not match payload")]
    AvailabilityMismatch,
    /// Availability body is malformed or exceeds defensive limits.
    #[error("lane payload availability body is invalid")]
    InvalidAvailabilityBody,
    /// READY signer is not in the exact certified lane committee.
    #[error("lane payload availability signer is not in committee")]
    AvailabilitySignerNotInCommittee,
    /// READY signer appeared more than once.
    #[error("duplicate lane payload availability signer")]
    DuplicateAvailabilitySigner,
    /// READY votes certify different payload/session bodies.
    #[error("lane payload availability vote body mismatch")]
    AvailabilityBodyMismatch,
    /// READY signer proof of possession is missing, malformed, or invalid.
    #[error("lane payload availability signer proof of possession is invalid")]
    InvalidAvailabilityPop,
    /// READY vote signature is missing, malformed, or invalid.
    #[error("lane payload availability vote signature is invalid")]
    InvalidAvailabilitySignature,
    /// READY votes do not satisfy the exact committee quorum.
    #[error("lane payload availability quorum is not met")]
    AvailabilityQuorumNotMet,
    /// READY signer bitmap is malformed or has trailing bits set.
    #[error("lane payload availability signer bitmap is invalid")]
    InvalidAvailabilityBitmap,
    /// READY aggregate signature construction or verification failed.
    #[error("lane payload availability aggregate signature is invalid")]
    InvalidAvailabilityAggregate,
    /// Move-only durable-input authority does not match the READY signing request.
    #[error("lane payload availability durable authorization does not match signing request")]
    AvailabilityAuthorizationMismatch,
    /// Availability certificate is not a valid aggregate prepare QC.
    #[error("lane payload availability certificate is invalid")]
    InvalidAvailabilityCertificate,
}

impl LaneExecutablePayloadV1 {
    /// Construct and sign an autonomous payload with exact durable queue
    /// ownership, routing-plan, and Native AMX receipt-slot bindings.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new_signed_with_reservations(
        chain_id_hash: Hash,
        epoch: u64,
        origin_proposal: LaneBlockProposalV1,
        entrypoints: Vec<TransactionEntrypoint>,
        reservation_keys: Vec<LaneQueueReservationKeyV2>,
        routing_plans: Vec<RoutingPlan>,
        native_amx_receipts: Vec<Option<NativeAmxReceipt>>,
        producer: PeerId,
        private_key: &PrivateKey,
    ) -> Result<Self, LaneAutonomousArtifactError> {
        validate_lane_block_proposal(&origin_proposal)
            .map_err(|_| LaneAutonomousArtifactError::InvalidProposal)?;
        let entrypoint_hashes = entrypoints
            .iter()
            .map(|entrypoint| Hash::from(entrypoint.hash()))
            .collect::<Vec<_>>();
        let mut payload = Self {
            version: LANE_EXECUTABLE_PAYLOAD_VERSION_V2,
            chain_id_hash,
            epoch,
            origin_proposal,
            entrypoint_hashes,
            entrypoints,
            reservation_keys,
            routing_plans,
            native_amx_receipts,
            payload_hash: Hash::prehashed([0; Hash::LENGTH]),
            producer,
            producer_signature: Vec::new(),
        };
        payload.payload_hash = payload.computed_payload_hash()?;
        payload.producer_signature =
            Signature::try_new(private_key, &payload.producer_signature_preimage())
                .map_err(|_| LaneAutonomousArtifactError::InvalidProducerSignature)?
                .payload()
                .to_vec();
        payload.validate(chain_id_hash, epoch)?;
        Ok(payload)
    }

    /// Compute the canonical view-neutral executable payload digest.
    pub(crate) fn computed_payload_hash(&self) -> Result<Hash, LaneAutonomousArtifactError> {
        compute_lane_executable_payload_hash(
            self.version,
            self.chain_id_hash,
            self.epoch,
            &self.origin_proposal,
            &self.entrypoints,
            &self.reservation_keys,
            &self.routing_plans,
            &self.native_amx_receipts,
        )
    }

    fn producer_signature_preimage(&self) -> Vec<u8> {
        let descriptor = &self.origin_proposal.descriptor;
        norito::encode_canonical(&LaneExecutablePayloadSignaturePreimage {
            purpose: "nexus:lane-executable-payload-signature:v2".to_owned(),
            version: self.version,
            chain_id_hash: self.chain_id_hash,
            epoch: self.epoch,
            origin_proposal_hash: self.origin_proposal.proposal_hash,
            origin_descriptor_hash: descriptor.descriptor_hash,
            origin_lane_block_view: descriptor.lane_block_view,
            payload_hash: self.payload_hash,
            producer: self.producer.clone(),
        })
        .expect("lane executable payload signature preimage must encode")
    }

    /// Validate shape, chain/epoch binding, transaction hashes, producer
    /// authority, canonical digest, and producer signature.
    pub(crate) fn validate(
        &self,
        expected_chain_id_hash: Hash,
        expected_epoch: u64,
    ) -> Result<(), LaneAutonomousArtifactError> {
        validate_lane_executable_payload_body(
            self.version,
            self.chain_id_hash,
            self.epoch,
            &self.origin_proposal,
            &self.entrypoint_hashes,
            &self.entrypoints,
            &self.reservation_keys,
            &self.routing_plans,
            &self.native_amx_receipts,
            self.payload_hash,
            expected_chain_id_hash,
            expected_epoch,
        )?;
        if !self
            .origin_proposal
            .descriptor
            .validator_set
            .contains(&self.producer)
        {
            return Err(LaneAutonomousArtifactError::ProducerNotInCommittee);
        }
        if deterministic_lane_author(
            &self.origin_proposal.descriptor.validator_set,
            self.origin_proposal.descriptor.lane_block_height,
        ) != Some(&self.producer)
        {
            return Err(LaneAutonomousArtifactError::ProducerNotDeterministicAuthor);
        }
        if !peer_uses_bls_normal(&self.producer) {
            return Err(LaneAutonomousArtifactError::ProducerNotBlsNormal);
        }
        Signature::try_from_bytes(&self.producer_signature)
            .map_err(|_| LaneAutonomousArtifactError::InvalidProducerSignature)?
            .verify(
                self.producer.public_key(),
                &self.producer_signature_preimage(),
            )
            .map_err(|_| LaneAutonomousArtifactError::InvalidProducerSignature)
    }

    /// Attach the finalized global carrier hint without changing any
    /// producer-authenticated payload identity.
    ///
    /// The helper validates both forms and proves that replacing the advisory
    /// hint leaves the payload hash, producer signature, exact reservations,
    /// and every consensus field unchanged.
    pub(crate) fn attach_global_hint_exact(
        &self,
        hint: LaneBlockProposalPayloadHintV1,
        expected_chain_id_hash: Hash,
        expected_epoch: u64,
    ) -> Result<Self, LaneAutonomousArtifactError> {
        self.validate(expected_chain_id_hash, expected_epoch)?;
        if self.origin_proposal.payload_block_hint.is_some()
            || hint.proposal_height == 0
            || hint.proposal_height != self.origin_proposal.descriptor.proposal_height
            || protocol_hash_bytes_are_zero(hint.proposal_block_hash.as_ref())
        {
            return Err(LaneAutonomousArtifactError::InvalidGlobalAnchorHint);
        }

        let mut attached = self.clone();
        attached.origin_proposal.payload_block_hint = Some(hint);
        attached.validate(expected_chain_id_hash, expected_epoch)?;

        let mut normalized = attached.clone();
        normalized.origin_proposal.payload_block_hint = self.origin_proposal.payload_block_hint;
        if normalized != *self
            || attached.payload_hash != self.payload_hash
            || attached.producer_signature != self.producer_signature
            || !attached
                .origin_proposal
                .same_consensus_identity(&self.origin_proposal)
            || attached.reservation_keys != self.reservation_keys
        {
            return Err(LaneAutonomousArtifactError::PayloadEnvelopeMismatch);
        }
        Ok(attached)
    }

    /// Return whether a proposal is the same view-neutral lane payload domain.
    pub(crate) fn matches_proposal_static(&self, proposal: &LaneBlockProposalV1) -> bool {
        if validate_lane_block_proposal(proposal).is_err() {
            return false;
        }
        let origin = &self.origin_proposal.descriptor;
        let candidate = &proposal.descriptor;
        origin.lane_id == candidate.lane_id
            && origin.dataspace_id == candidate.dataspace_id
            && origin.lane_incarnation == candidate.lane_incarnation
            && origin.proposal_height == candidate.proposal_height
            && origin.previous_lane_block_height == candidate.previous_lane_block_height
            && origin.previous_lane_block_descriptor_hash
                == candidate.previous_lane_block_descriptor_hash
            && origin.lane_block_height == candidate.lane_block_height
            && origin.accepted_candidate_indices == candidate.accepted_candidate_indices
            && origin.accepted_transaction_hashes == candidate.accepted_transaction_hashes
            && origin.validator_set_hash_version == candidate.validator_set_hash_version
            && origin.validator_set_hash == candidate.validator_set_hash
            && origin.validator_set == candidate.validator_set
            && origin.validator_count == candidate.validator_count
            && origin.min_quorum == candidate.min_quorum
            && origin.qc_mode_tag == candidate.qc_mode_tag
    }
}

/// Encode a validated hint-free payload into its exact global anchor envelope.
///
/// Callers must construct and sign the payload before the carrier block exists.
/// The finalized carrier hint can be attached with
/// [`LaneExecutablePayloadV1::attach_global_hint_exact`] after the block hash is
/// known.
pub(crate) fn autonomous_lane_payload_envelope(
    payload: &LaneExecutablePayloadV1,
    expected_chain_id_hash: Hash,
    expected_epoch: u64,
) -> Result<AutonomousLanePayloadEnvelopeV1, LaneAutonomousArtifactError> {
    payload.validate(expected_chain_id_hash, expected_epoch)?;
    if payload.origin_proposal.payload_block_hint.is_some()
        || payload.origin_proposal.descriptor.lane_block_view != 0
    {
        return Err(LaneAutonomousArtifactError::InvalidGlobalAnchorHint);
    }
    let canonical_payload = norito::encode_canonical(payload)
        .map_err(|_| LaneAutonomousArtifactError::InvalidCanonicalPayloadEncoding)?;
    if canonical_payload.is_empty()
        || canonical_payload.len() > MAX_MERGE_EXECUTION_AUTONOMOUS_SOURCE_BYTES
    {
        return Err(LaneAutonomousArtifactError::PayloadEnvelopeByteLimitExceeded);
    }
    let descriptor = &payload.origin_proposal.descriptor;
    let envelope = AutonomousLanePayloadEnvelopeV1 {
        version: AUTONOMOUS_LANE_PAYLOAD_ENVELOPE_VERSION_V1,
        chain_id_hash: payload.chain_id_hash,
        epoch: payload.epoch,
        lane_id: descriptor.lane_id,
        dataspace_id: descriptor.dataspace_id,
        lane_incarnation: descriptor.lane_incarnation,
        proposal_height: descriptor.proposal_height,
        lane_block_height: descriptor.lane_block_height,
        lane_block_view: descriptor.lane_block_view,
        proposal_hash: payload.origin_proposal.proposal_hash,
        descriptor_hash: descriptor.descriptor_hash,
        payload_hash: payload.payload_hash,
        producer: payload.producer.clone(),
        canonical_payload,
    };
    let envelope_bytes = norito::encode_canonical(&envelope)
        .map_err(|_| LaneAutonomousArtifactError::InvalidCanonicalPayloadEncoding)?;
    if envelope_bytes.len() > MAX_MERGE_EXECUTION_SOURCE_BUNDLE_BYTES {
        return Err(LaneAutonomousArtifactError::PayloadEnvelopeByteLimitExceeded);
    }
    Ok(envelope)
}

/// Canonically decode and validate one globally anchored autonomous payload.
///
/// Both the opaque payload frame and the complete envelope are checked against
/// their actual encoded byte budgets. Canonical decoding rejects alternate
/// layouts and trailing data before any identity is trusted.
pub(crate) fn decode_autonomous_lane_payload_envelope(
    envelope: &AutonomousLanePayloadEnvelopeV1,
    expected_chain_id_hash: Hash,
    expected_epoch: u64,
) -> Result<LaneExecutablePayloadV1, LaneAutonomousArtifactError> {
    if envelope.version != AUTONOMOUS_LANE_PAYLOAD_ENVELOPE_VERSION_V1 {
        return Err(LaneAutonomousArtifactError::UnsupportedVersion);
    }
    if envelope.canonical_payload.is_empty()
        || envelope.canonical_payload.len() > MAX_MERGE_EXECUTION_AUTONOMOUS_SOURCE_BYTES
    {
        return Err(LaneAutonomousArtifactError::PayloadEnvelopeByteLimitExceeded);
    }
    let envelope_bytes = norito::encode_canonical(envelope)
        .map_err(|_| LaneAutonomousArtifactError::InvalidCanonicalPayloadEncoding)?;
    if envelope_bytes.len() > MAX_MERGE_EXECUTION_SOURCE_BUNDLE_BYTES {
        return Err(LaneAutonomousArtifactError::PayloadEnvelopeByteLimitExceeded);
    }

    let payload = norito::decode_canonical_with_limits::<LaneExecutablePayloadV1>(
        &envelope.canonical_payload,
        AUTONOMOUS_LANE_PAYLOAD_DECODE_LIMITS,
    )
    .map_err(|_| LaneAutonomousArtifactError::InvalidCanonicalPayloadEncoding)?;
    if payload.origin_proposal.payload_block_hint.is_some()
        || payload.origin_proposal.descriptor.lane_block_view != 0
    {
        return Err(LaneAutonomousArtifactError::InvalidGlobalAnchorHint);
    }
    payload.validate(expected_chain_id_hash, expected_epoch)?;

    let descriptor = &payload.origin_proposal.descriptor;
    if envelope.chain_id_hash != payload.chain_id_hash
        || envelope.epoch != payload.epoch
        || envelope.lane_id != descriptor.lane_id
        || envelope.dataspace_id != descriptor.dataspace_id
        || envelope.lane_incarnation != descriptor.lane_incarnation
        || envelope.proposal_height != descriptor.proposal_height
        || envelope.lane_block_height != descriptor.lane_block_height
        || envelope.lane_block_view != descriptor.lane_block_view
        || envelope.proposal_hash != payload.origin_proposal.proposal_hash
        || envelope.descriptor_hash != descriptor.descriptor_hash
        || envelope.payload_hash != payload.payload_hash
        || envelope.producer != payload.producer
    {
        return Err(LaneAutonomousArtifactError::PayloadEnvelopeMismatch);
    }
    Ok(payload)
}

/// Build the exact READY body for a producer-authenticated payload and the
/// view-specific proposal currently being prepared.
pub(crate) fn lane_payload_availability_body(
    executable_payload: &LaneExecutablePayloadV1,
    current_proposal: &LaneBlockProposalV1,
    expected_chain_id_hash: Hash,
    expected_epoch: u64,
) -> Result<LanePayloadAvailabilityBodyV1, LaneAutonomousArtifactError> {
    executable_payload.validate(expected_chain_id_hash, expected_epoch)?;
    validate_lane_block_proposal(current_proposal)
        .map_err(|_| LaneAutonomousArtifactError::InvalidProposal)?;
    if !executable_payload.matches_proposal_static(current_proposal) {
        return Err(LaneAutonomousArtifactError::AvailabilityMismatch);
    }
    let expected_current = if current_proposal.descriptor.lane_block_view
        == executable_payload
            .origin_proposal
            .descriptor
            .lane_block_view
    {
        executable_payload.origin_proposal.clone()
    } else {
        retarget_lane_block_proposal_exact_view(
            &executable_payload.origin_proposal,
            current_proposal.descriptor.lane_block_view,
        )?
    };
    if !expected_current.same_consensus_identity(current_proposal) {
        return Err(LaneAutonomousArtifactError::AvailabilityMismatch);
    }

    let origin = &executable_payload.origin_proposal.descriptor;
    let current = &current_proposal.descriptor;
    let body = LanePayloadAvailabilityBodyV1 {
        version: 1,
        chain_id_hash: expected_chain_id_hash,
        epoch: expected_epoch,
        lane_id: current.lane_id,
        dataspace_id: current.dataspace_id,
        lane_incarnation: current.lane_incarnation,
        proposal_height: current.proposal_height,
        lane_block_height: current.lane_block_height,
        origin_lane_block_view: origin.lane_block_view,
        origin_proposal_hash: executable_payload.origin_proposal.proposal_hash,
        origin_descriptor_hash: origin.descriptor_hash,
        current_lane_block_view: current.lane_block_view,
        current_proposal_hash: current_proposal.proposal_hash,
        current_descriptor_hash: current.descriptor_hash,
        current_subject_hash: current.subject_hash,
        current_payload_ownership_hash: current.payload_ownership_hash,
        current_rbc_instance_hash: current.rbc_instance_hash,
        executable_payload_hash: executable_payload.payload_hash,
        validator_set_hash_version: current.validator_set_hash_version,
        validator_set_hash: current.validator_set_hash,
        validator_count: current.validator_count,
        min_quorum: current.min_quorum,
        qc_mode_tag: current.qc_mode_tag.clone(),
    };
    validate_lane_payload_availability_body_shape(&body)?;
    Ok(body)
}

/// Verify that a READY body names the exact payload and current proposal.
pub(crate) fn validate_lane_payload_availability_body_against_payload(
    body: &LanePayloadAvailabilityBodyV1,
    executable_payload: &LaneExecutablePayloadV1,
    current_proposal: &LaneBlockProposalV1,
    expected_chain_id_hash: Hash,
    expected_epoch: u64,
) -> Result<(), LaneAutonomousArtifactError> {
    let expected = lane_payload_availability_body(
        executable_payload,
        current_proposal,
        expected_chain_id_hash,
        expected_epoch,
    )?;
    if body != &expected {
        return Err(LaneAutonomousArtifactError::AvailabilityMismatch);
    }
    Ok(())
}

fn validate_lane_payload_availability_body_shape(
    body: &LanePayloadAvailabilityBodyV1,
) -> Result<(), LaneAutonomousArtifactError> {
    let validator_count = usize::try_from(body.validator_count)
        .map_err(|_| LaneAutonomousArtifactError::InvalidAvailabilityBody)?;
    if body.version != 1
        || body.proposal_height == 0
        || body.lane_block_height == 0
        || protocol_hash_bytes_are_zero(body.lane_incarnation.as_ref())
        || body.origin_lane_block_view > body.current_lane_block_view
        || body.validator_set_hash_version != VALIDATOR_SET_HASH_VERSION_V1
        || validator_count == 0
        || validator_count > MAX_LANE_BLOCK_VALIDATORS
        || body.min_quorum == 0
        || body.min_quorum > body.validator_count
        || usize::try_from(body.min_quorum).ok()
            != Some(crate::sumeragi::network_topology::commit_quorum_from_len(
                validator_count,
            ))
        || body.qc_mode_tag.trim().is_empty()
        || body.qc_mode_tag.len() > MAX_LANE_AVAILABILITY_QC_MODE_TAG_BYTES
    {
        return Err(LaneAutonomousArtifactError::InvalidAvailabilityBody);
    }
    if norito::encode_canonical(body).map_or(true, |encoded| {
        encoded.len() > MAX_LANE_PAYLOAD_AVAILABILITY_BODY_BYTES
    }) {
        return Err(LaneAutonomousArtifactError::InvalidAvailabilityBody);
    }
    Ok(())
}

fn validate_availability_body_matches_proposal(
    body: &LanePayloadAvailabilityBodyV1,
    proposal: &LaneBlockProposalV1,
) -> Result<(), LaneAutonomousArtifactError> {
    validate_lane_payload_availability_body_shape(body)?;
    let descriptor = &proposal.descriptor;
    if body.lane_id != descriptor.lane_id
        || body.dataspace_id != descriptor.dataspace_id
        || body.lane_incarnation != descriptor.lane_incarnation
        || body.proposal_height != descriptor.proposal_height
        || body.lane_block_height != descriptor.lane_block_height
        || body.current_lane_block_view != descriptor.lane_block_view
        || body.current_proposal_hash != proposal.proposal_hash
        || body.current_descriptor_hash != descriptor.descriptor_hash
        || body.current_subject_hash != descriptor.subject_hash
        || body.current_payload_ownership_hash != descriptor.payload_ownership_hash
        || body.current_rbc_instance_hash != descriptor.rbc_instance_hash
        || body.validator_set_hash_version != descriptor.validator_set_hash_version
        || body.validator_set_hash != descriptor.validator_set_hash
        || body.validator_count != descriptor.validator_count
        || body.min_quorum != descriptor.min_quorum
        || body.qc_mode_tag != descriptor.qc_mode_tag
    {
        return Err(LaneAutonomousArtifactError::AvailabilityMismatch);
    }
    Ok(())
}

fn availability_body_matches_lane_vote_body(
    availability: &LanePayloadAvailabilityBodyV1,
    vote: &LaneBlockVoteBodyV1,
) -> bool {
    availability.lane_id == vote.lane_id
        && availability.dataspace_id == vote.dataspace_id
        && availability.lane_incarnation == vote.lane_incarnation
        && availability.proposal_height == vote.proposal_height
        && availability.lane_block_height == vote.lane_block_height
        && availability.current_lane_block_view == vote.lane_block_view
        && availability.current_proposal_hash == vote.proposal_hash
        && availability.current_descriptor_hash == vote.descriptor_hash
        && availability.current_subject_hash == vote.subject_hash
        && availability.current_payload_ownership_hash == vote.payload_ownership_hash
        && availability.current_rbc_instance_hash == vote.rbc_instance_hash
        && availability.validator_set_hash_version == vote.validator_set_hash_version
        && availability.validator_set_hash == vote.validator_set_hash
        && availability.validator_count == vote.validator_count
        && availability.min_quorum == vote.min_quorum
        && availability.qc_mode_tag == vote.qc_mode_tag
}

impl LanePayloadAvailabilityVoteV1 {
    /// Consume Kura's exact durable-input authority and construct one READY vote.
    pub(crate) fn new_signed_with_authorization(
        authorization: LaneReadyAuthorization,
        proposal: &LaneBlockProposalV1,
        body: LanePayloadAvailabilityBodyV1,
        signer: PeerId,
        validator_set_pops: Vec<Vec<u8>>,
        private_key: &PrivateKey,
        height_context_id: HeightContextId,
    ) -> Result<Self, LaneAutonomousArtifactError> {
        if !authorization.consume_signing_request(proposal, &body, &signer, height_context_id) {
            return Err(LaneAutonomousArtifactError::AvailabilityAuthorizationMismatch);
        }
        validate_lane_payload_availability_body_shape(&body)?;
        let signature = Signature::try_new(private_key, &body.signature_preimage())
            .map_err(|_| LaneAutonomousArtifactError::InvalidAvailabilitySignature)?;
        let vote = Self {
            body,
            signer,
            validator_set_pops,
            bls_signature: signature.payload().to_vec(),
        };
        vote.validate_against_validator_set(&proposal.descriptor.validator_set)?;
        Ok(vote)
    }

    /// Construct a READY vote for a test fixture without a physical Kura boundary.
    #[cfg(test)]
    pub(crate) fn new_signed(
        body: LanePayloadAvailabilityBodyV1,
        signer: PeerId,
        validator_set_pops: Vec<Vec<u8>>,
        private_key: &PrivateKey,
    ) -> Result<Self, LaneAutonomousArtifactError> {
        validate_lane_payload_availability_body_shape(&body)?;
        let signature = Signature::try_new(private_key, &body.signature_preimage())
            .map_err(|_| LaneAutonomousArtifactError::InvalidAvailabilitySignature)?;
        let vote = Self {
            body,
            signer,
            validator_set_pops,
            bls_signature: signature.payload().to_vec(),
        };
        vote.validate_shape_and_signature()?;
        Ok(vote)
    }

    fn validate_shape(&self) -> Result<(), LaneAutonomousArtifactError> {
        validate_lane_payload_availability_body_shape(&self.body)?;
        let validator_count = usize::try_from(self.body.validator_count)
            .map_err(|_| LaneAutonomousArtifactError::InvalidAvailabilityBody)?;
        if self.validator_set_pops.len() != validator_count
            || self
                .validator_set_pops
                .iter()
                .any(|pop| pop.len() != LANE_BLS_PROOF_BYTES)
        {
            return Err(LaneAutonomousArtifactError::InvalidAvailabilityPop);
        }
        if !peer_uses_bls_normal(&self.signer) || self.bls_signature.len() != LANE_BLS_PROOF_BYTES {
            return Err(LaneAutonomousArtifactError::InvalidAvailabilitySignature);
        }
        Ok(())
    }

    fn verify_signature(&self) -> Result<(), LaneAutonomousArtifactError> {
        Signature::try_from_bytes(&self.bls_signature)
            .map_err(|_| LaneAutonomousArtifactError::InvalidAvailabilitySignature)?
            .verify(self.signer.public_key(), &self.body.signature_preimage())
            .map_err(|_| LaneAutonomousArtifactError::InvalidAvailabilitySignature)
    }

    fn validate_shape_and_signature(&self) -> Result<(), LaneAutonomousArtifactError> {
        self.validate_shape()?;
        self.verify_signature()
    }

    fn validate_against_validator_set(
        &self,
        validator_set: &[PeerId],
    ) -> Result<(), LaneAutonomousArtifactError> {
        self.validate_shape_and_signature()?;
        validate_lane_block_validator_set_fields(
            self.body.validator_set_hash_version,
            self.body.validator_set_hash,
            self.body.validator_count,
            self.body.min_quorum,
            validator_set,
        )
        .map_err(|_| LaneAutonomousArtifactError::InvalidAvailabilityBody)?;
        if validator_set.len() > MAX_LANE_BLOCK_VALIDATORS || !validator_set.contains(&self.signer)
        {
            return Err(LaneAutonomousArtifactError::AvailabilitySignerNotInCommittee);
        }
        for (validator, pop) in validator_set.iter().zip(&self.validator_set_pops) {
            if !peer_uses_bls_normal(validator)
                || iroha_crypto::bls_normal_pop_verify(validator.public_key(), pop).is_err()
            {
                return Err(LaneAutonomousArtifactError::InvalidAvailabilityPop);
            }
        }
        Ok(())
    }
}

fn aggregate_lane_payload_availability_votes(
    body: LanePayloadAvailabilityBodyV1,
    validator_set: Vec<PeerId>,
    votes: &[LanePayloadAvailabilityVoteV1],
) -> Result<LanePayloadAvailabilityQcV1, LaneAutonomousArtifactError> {
    validate_lane_payload_availability_body_shape(&body)?;
    validate_lane_block_validator_set_fields(
        body.validator_set_hash_version,
        body.validator_set_hash,
        body.validator_count,
        body.min_quorum,
        &validator_set,
    )
    .map_err(|_| LaneAutonomousArtifactError::InvalidAvailabilityBody)?;
    if validator_set.len() > MAX_LANE_BLOCK_VALIDATORS {
        return Err(LaneAutonomousArtifactError::InvalidAvailabilityBody);
    }

    let mut indexed_signatures = BTreeMap::<usize, Vec<u8>>::new();
    let mut canonical_pops: Option<Vec<Vec<u8>>> = None;
    for vote in votes {
        if vote.body != body {
            return Err(LaneAutonomousArtifactError::AvailabilityBodyMismatch);
        }
        vote.validate_against_validator_set(&validator_set)?;
        let index = validator_set
            .iter()
            .position(|validator| validator == &vote.signer)
            .ok_or(LaneAutonomousArtifactError::AvailabilitySignerNotInCommittee)?;
        if indexed_signatures
            .insert(index, vote.bls_signature.clone())
            .is_some()
        {
            return Err(LaneAutonomousArtifactError::DuplicateAvailabilitySigner);
        }
        match &mut canonical_pops {
            Some(existing) if vote.validator_set_pops.as_slice() < existing.as_slice() => {
                *existing = vote.validator_set_pops.clone();
            }
            None => canonical_pops = Some(vote.validator_set_pops.clone()),
            Some(_) => {}
        }
    }
    if indexed_signatures.len()
        < usize::try_from(body.min_quorum)
            .map_err(|_| LaneAutonomousArtifactError::InvalidAvailabilityBody)?
    {
        return Err(LaneAutonomousArtifactError::AvailabilityQuorumNotMet);
    }

    let mut signers_bitmap = vec![0_u8; validator_set.len().div_ceil(8)];
    let ordered_signatures = indexed_signatures
        .into_iter()
        .map(|(index, signature)| {
            signers_bitmap[index / 8] |= 1_u8 << (index % 8);
            signature
        })
        .collect::<Vec<_>>();
    let signature_refs = ordered_signatures
        .iter()
        .map(Vec::as_slice)
        .collect::<Vec<_>>();
    let bls_aggregate_signature = iroha_crypto::bls_normal_aggregate_signatures(&signature_refs)
        .map_err(|_| LaneAutonomousArtifactError::InvalidAvailabilityAggregate)?;
    let qc = LanePayloadAvailabilityQcV1 {
        body,
        validator_set_hash_version: VALIDATOR_SET_HASH_VERSION_V1,
        validator_set_hash: HashOf::new(&validator_set),
        validator_set,
        validator_set_pops: canonical_pops
            .ok_or(LaneAutonomousArtifactError::AvailabilityQuorumNotMet)?,
        signers_bitmap,
        bls_aggregate_signature,
    };
    validate_lane_payload_availability_qc(&qc)?;
    Ok(qc)
}

/// Validate a self-contained exact-payload READY quorum certificate.
pub(crate) fn validate_lane_payload_availability_qc(
    qc: &LanePayloadAvailabilityQcV1,
) -> Result<(), LaneAutonomousArtifactError> {
    validate_lane_payload_availability_body_shape(&qc.body)?;
    if qc.validator_set.len() > MAX_LANE_BLOCK_VALIDATORS
        || qc.validator_set_hash_version != qc.body.validator_set_hash_version
        || qc.validator_set_hash != qc.body.validator_set_hash
    {
        return Err(LaneAutonomousArtifactError::InvalidAvailabilityBody);
    }
    validate_lane_block_validator_set_fields(
        qc.validator_set_hash_version,
        qc.validator_set_hash,
        qc.body.validator_count,
        qc.body.min_quorum,
        &qc.validator_set,
    )
    .map_err(|_| LaneAutonomousArtifactError::InvalidAvailabilityBody)?;
    if qc.validator_set_pops.len() != qc.validator_set.len()
        || qc
            .validator_set_pops
            .iter()
            .any(|pop| pop.len() != LANE_BLS_PROOF_BYTES)
    {
        return Err(LaneAutonomousArtifactError::InvalidAvailabilityPop);
    }
    let expected_bitmap_len = qc.validator_set.len().div_ceil(8);
    if qc.signers_bitmap.len() != expected_bitmap_len
        || qc.bls_aggregate_signature.len() != LANE_BLS_PROOF_BYTES
    {
        return Err(LaneAutonomousArtifactError::InvalidAvailabilityBitmap);
    }
    if norito::encode_canonical(qc).map_or(true, |encoded| {
        encoded.len() > MAX_LANE_PAYLOAD_AVAILABILITY_QC_BYTES
    }) {
        return Err(LaneAutonomousArtifactError::InvalidAvailabilityBody);
    }
    if let Some(last) = qc.signers_bitmap.last().copied() {
        let used_bits = qc.validator_set.len() % 8;
        if used_bits != 0 && last & !((1_u8 << used_bits) - 1) != 0 {
            return Err(LaneAutonomousArtifactError::InvalidAvailabilityBitmap);
        }
    }

    let mut signer_count = 0_usize;
    let mut public_keys = Vec::<&PublicKey>::new();
    let mut pop_refs = Vec::<&[u8]>::new();
    for (index, (validator, pop)) in qc
        .validator_set
        .iter()
        .zip(&qc.validator_set_pops)
        .enumerate()
    {
        if !peer_uses_bls_normal(validator)
            || iroha_crypto::bls_normal_pop_verify(validator.public_key(), pop).is_err()
        {
            return Err(LaneAutonomousArtifactError::InvalidAvailabilityPop);
        }
        if qc.signers_bitmap[index / 8] & (1_u8 << (index % 8)) != 0 {
            signer_count = signer_count.saturating_add(1);
            public_keys.push(validator.public_key());
            pop_refs.push(pop.as_slice());
        }
    }
    if signer_count
        < usize::try_from(qc.body.min_quorum)
            .map_err(|_| LaneAutonomousArtifactError::InvalidAvailabilityBody)?
    {
        return Err(LaneAutonomousArtifactError::AvailabilityQuorumNotMet);
    }
    iroha_crypto::bls_normal_verify_preaggregated_same_message(
        &qc.body.signature_preimage(),
        &qc.bls_aggregate_signature,
        &public_keys,
        &pop_refs,
    )
    .map_err(|_| LaneAutonomousArtifactError::InvalidAvailabilityAggregate)
}

pub(crate) fn compute_lane_executable_payload_hash(
    version: u8,
    chain_id_hash: Hash,
    epoch: u64,
    origin_proposal: &LaneBlockProposalV1,
    entrypoints: &[TransactionEntrypoint],
    reservation_keys: &[LaneQueueReservationKeyV2],
    routing_plans: &[RoutingPlan],
    native_amx_receipts: &[Option<NativeAmxReceipt>],
) -> Result<Hash, LaneAutonomousArtifactError> {
    if version != LANE_EXECUTABLE_PAYLOAD_VERSION_V2 {
        return Err(LaneAutonomousArtifactError::UnsupportedVersion);
    }
    let descriptor = &origin_proposal.descriptor;
    let preimage = LaneExecutablePayloadPreimage {
        purpose: "nexus:lane-executable-payload:v2".to_owned(),
        version,
        chain_id_hash,
        epoch,
        lane_id: descriptor.lane_id,
        dataspace_id: descriptor.dataspace_id,
        lane_incarnation: descriptor.lane_incarnation,
        proposal_height: descriptor.proposal_height,
        previous_lane_block_height: descriptor.previous_lane_block_height,
        previous_lane_block_descriptor_hash: descriptor.previous_lane_block_descriptor_hash,
        lane_block_height: descriptor.lane_block_height,
        accepted_candidate_indices: descriptor.accepted_candidate_indices.clone(),
        accepted_transaction_hashes: descriptor.accepted_transaction_hashes.clone(),
        validator_set_hash_version: descriptor.validator_set_hash_version,
        validator_set_hash: descriptor.validator_set_hash,
        validator_set: descriptor.validator_set.clone(),
        validator_count: descriptor.validator_count,
        min_quorum: descriptor.min_quorum,
        qc_mode_tag: descriptor.qc_mode_tag.clone(),
        entrypoints: entrypoints.to_vec(),
        reservation_keys: reservation_keys.to_vec(),
        routing_plans: routing_plans.to_vec(),
        native_amx_receipts: native_amx_receipts.to_vec(),
    };
    let bytes = norito::encode_canonical(&preimage)
        .map_err(|_| LaneAutonomousArtifactError::PayloadHashMismatch)?;
    Ok(Hash::new(bytes))
}

#[allow(clippy::too_many_arguments)]
fn validate_lane_executable_payload_body(
    version: u8,
    chain_id_hash: Hash,
    epoch: u64,
    origin_proposal: &LaneBlockProposalV1,
    entrypoint_hashes: &[Hash],
    entrypoints: &[TransactionEntrypoint],
    reservation_keys: &[LaneQueueReservationKeyV2],
    routing_plans: &[RoutingPlan],
    native_amx_receipts: &[Option<NativeAmxReceipt>],
    payload_hash: Hash,
    expected_chain_id_hash: Hash,
    expected_epoch: u64,
) -> Result<(), LaneAutonomousArtifactError> {
    if version != LANE_EXECUTABLE_PAYLOAD_VERSION_V2 {
        return Err(LaneAutonomousArtifactError::UnsupportedVersion);
    }
    if chain_id_hash != expected_chain_id_hash || epoch != expected_epoch {
        return Err(LaneAutonomousArtifactError::ChainOrEpochMismatch);
    }
    validate_lane_block_proposal(origin_proposal)
        .map_err(|_| LaneAutonomousArtifactError::InvalidProposal)?;
    if origin_proposal
        .payload_block_hint
        .is_some_and(|hint| hint.proposal_height != origin_proposal.descriptor.proposal_height)
    {
        return Err(LaneAutonomousArtifactError::InvalidProposal);
    }
    if entrypoints.is_empty()
        || entrypoints.len() > MAX_LANE_EXECUTABLE_ENTRYPOINTS
        || entrypoint_hashes.len() > MAX_LANE_EXECUTABLE_ENTRYPOINTS
    {
        return Err(LaneAutonomousArtifactError::EntrypointLimitExceeded);
    }
    let encoded_payload_body_len = Encode::encode(&(
        entrypoints.to_vec(),
        reservation_keys.to_vec(),
        routing_plans.to_vec(),
        native_amx_receipts.to_vec(),
    ))
    .len();
    if !lane_executable_payload_body_within_limit(encoded_payload_body_len) {
        return Err(LaneAutonomousArtifactError::PayloadByteLimitExceeded);
    }
    let actual_hashes = entrypoints
        .iter()
        .map(|entrypoint| Hash::from(entrypoint.hash()))
        .collect::<Vec<_>>();
    if actual_hashes.iter().copied().collect::<BTreeSet<_>>().len() != actual_hashes.len()
        || entrypoint_hashes
            .iter()
            .copied()
            .collect::<BTreeSet<_>>()
            .len()
            != entrypoint_hashes.len()
    {
        return Err(LaneAutonomousArtifactError::EntrypointMismatch);
    }
    if actual_hashes != entrypoint_hashes
        || entrypoint_hashes != origin_proposal.descriptor.accepted_transaction_hashes
    {
        return Err(LaneAutonomousArtifactError::EntrypointMismatch);
    }
    let descriptor = &origin_proposal.descriptor;
    if reservation_keys.len() != entrypoints.len() {
        return Err(LaneAutonomousArtifactError::ReservationMismatch);
    }
    if routing_plans.len() != entrypoints.len() {
        return Err(LaneAutonomousArtifactError::RoutingPlanMismatch);
    }
    if native_amx_receipts.len() != entrypoints.len() {
        return Err(LaneAutonomousArtifactError::NativeAmxReceiptMismatch);
    }
    let mut reservation_digests = BTreeSet::new();
    let mut signed_transaction_hashes = BTreeSet::new();
    for ((((entrypoint, entrypoint_hash), key), routing_plan), native_amx_receipt) in entrypoints
        .iter()
        .zip(entrypoint_hashes)
        .zip(reservation_keys)
        .zip(routing_plans)
        .zip(native_amx_receipts)
    {
        let accepted = AcceptedTransaction::new_unchecked_entrypoint(std::borrow::Cow::Owned(
            entrypoint.clone(),
        ));
        if key.validate().is_err()
            || key.signed_transaction_hash != accepted.hash()
            || Hash::from(key.entrypoint_hash) != *entrypoint_hash
            || key.lane_id != descriptor.lane_id
            || key.dataspace_id != descriptor.dataspace_id
            || key.lane_incarnation != descriptor.lane_incarnation
            || key.proposal_height != descriptor.proposal_height
            || key.lane_block_height != descriptor.lane_block_height
            || key.lane_block_view != descriptor.lane_block_view
            || protocol_hash_bytes_are_zero(key.reservation_owner_hash.as_ref())
            || protocol_hash_bytes_are_zero(key.proposal_identity_hash.as_ref())
            || key.coordinator_leg.role != RouteLegRole::Coordinator
            || key.coordinator_leg.route.lane_id != descriptor.lane_id
            || key.coordinator_leg.route.dataspace_id != descriptor.dataspace_id
            || !reservation_digests.insert(key.digest())
            || !signed_transaction_hashes.insert(key.signed_transaction_hash)
        {
            return Err(LaneAutonomousArtifactError::ReservationMismatch);
        }
        if routing_plan.digest() != key.routing_plan_digest
            || routing_plan.coordinator_leg() != key.coordinator_leg
        {
            return Err(LaneAutonomousArtifactError::RoutingPlanMismatch);
        }
        if !crate::native_amx::receipt_shape_matches_coordinator_payload(
            native_amx_receipt.as_ref(),
            routing_plan,
            accepted.hash().as_ref(),
            *entrypoint_hash,
            chain_id_hash,
            origin_proposal,
        ) {
            return Err(LaneAutonomousArtifactError::NativeAmxReceiptMismatch);
        }
    }
    if compute_lane_executable_payload_hash(
        version,
        chain_id_hash,
        epoch,
        origin_proposal,
        entrypoints,
        reservation_keys,
        routing_plans,
        native_amx_receipts,
    )? != payload_hash
    {
        return Err(LaneAutonomousArtifactError::PayloadHashMismatch);
    }
    Ok(())
}

const fn lane_executable_payload_body_within_limit(encoded_len: usize) -> bool {
    encoded_len <= MAX_LANE_EXECUTABLE_PAYLOAD_BYTES
}

/// Derive the only valid next-view cursor for the exact same lane payload.
pub(crate) fn retarget_lane_block_proposal_view(
    source: &LaneBlockProposalV1,
    target_view: u64,
) -> Result<LaneBlockProposalV1, LaneAutonomousArtifactError> {
    validate_lane_block_proposal(source)
        .map_err(|_| LaneAutonomousArtifactError::InvalidProposal)?;
    if source.descriptor.lane_block_view.checked_add(1) != Some(target_view) {
        return Err(if source.descriptor.lane_block_view == u64::MAX {
            LaneAutonomousArtifactError::NewViewOverflow
        } else {
            LaneAutonomousArtifactError::InvalidNewViewBody
        });
    }
    retarget_lane_block_proposal_exact_view(source, target_view)
}

/// Derive the canonical synthetic cursor representation for an exact autonomous view.
///
/// This helper intentionally does not authorize a view jump. It is used only
/// to revalidate a quorum-signed checkpoint after the earlier, already
/// validated certificate chain has been compacted. Live transitions must use
/// [`retarget_lane_block_proposal_view`], which enforces `source + 1`.
pub(crate) fn retarget_lane_block_proposal_exact_view(
    source: &LaneBlockProposalV1,
    target_view: u64,
) -> Result<LaneBlockProposalV1, LaneAutonomousArtifactError> {
    validate_lane_block_proposal(source)
        .map_err(|_| LaneAutonomousArtifactError::InvalidProposal)?;
    let source_descriptor = &source.descriptor;
    let subject_hash = SumeragiLanePayloadOwnership::compute_replay_subject_hash(
        source_descriptor.lane_id,
        source_descriptor.dataspace_id,
        source_descriptor.lane_incarnation,
        source_descriptor.lane_block_height,
        target_view,
        &source_descriptor.accepted_candidate_indices,
        &source_descriptor.accepted_transaction_hashes,
        &source_descriptor.qc_mode_tag,
    )
    .map_err(|_| LaneAutonomousArtifactError::NewViewTargetMismatch)?;
    let payload_ownership_hash =
        SumeragiLanePayloadOwnership::compute_replay_payload_ownership_hash(
            source_descriptor.lane_id,
            source_descriptor.dataspace_id,
            source_descriptor.lane_incarnation,
            source_descriptor.lane_block_height,
            target_view,
            subject_hash,
            &source_descriptor.accepted_candidate_indices,
            &source_descriptor.accepted_transaction_hashes,
            &source_descriptor.qc_mode_tag,
        )
        .map_err(|_| LaneAutonomousArtifactError::NewViewTargetMismatch)?;
    let rbc_instance_hash = SumeragiLanePayloadOwnership::compute_replay_rbc_instance_hash(
        source_descriptor.lane_id,
        source_descriptor.dataspace_id,
        source_descriptor.lane_incarnation,
        source_descriptor.lane_block_height,
        target_view,
        subject_hash,
        payload_ownership_hash,
    )
    .map_err(|_| LaneAutonomousArtifactError::NewViewTargetMismatch)?;

    let mut descriptor = source_descriptor.clone();
    descriptor.lane_block_view = target_view;
    descriptor.subject_hash = subject_hash;
    descriptor.payload_ownership_hash = payload_ownership_hash;
    descriptor.rbc_instance_hash = rbc_instance_hash;
    descriptor.descriptor_hash = descriptor.computed_descriptor_hash();
    let mut proposal = LaneBlockProposalV1 {
        descriptor,
        proposal_hash: Hash::prehashed([0; Hash::LENGTH]),
        // The original global-block hint belongs only to the immutable
        // certification proposal, not this synthetic transport cursor.
        payload_block_hint: None,
    };
    proposal.proposal_hash = proposal.computed_proposal_hash();
    Ok(proposal)
}

impl LaneBlockNewViewBodyV1 {
    /// Build the exact next-view body for a synthetic cursor and executable payload.
    pub(crate) fn for_transition(
        source: &LaneBlockProposalV1,
        executable_payload: &LaneExecutablePayloadV1,
        target_view: u64,
        expected_chain_id_hash: Hash,
        expected_epoch: u64,
    ) -> Result<Self, LaneAutonomousArtifactError> {
        executable_payload.validate(expected_chain_id_hash, expected_epoch)?;
        if !executable_payload.matches_proposal_static(source) {
            return Err(LaneAutonomousArtifactError::NewViewSourceMismatch);
        }
        retarget_lane_block_proposal_view(source, target_view)?;
        let descriptor = &source.descriptor;
        Ok(Self {
            version: 1,
            chain_id_hash: expected_chain_id_hash,
            epoch: expected_epoch,
            lane_id: descriptor.lane_id,
            dataspace_id: descriptor.dataspace_id,
            lane_incarnation: descriptor.lane_incarnation,
            proposal_height: descriptor.proposal_height,
            lane_block_height: descriptor.lane_block_height,
            from_view: descriptor.lane_block_view,
            target_view,
            locked_proposal_hash: source.proposal_hash,
            locked_descriptor_hash: descriptor.descriptor_hash,
            executable_payload_hash: executable_payload.payload_hash,
            validator_set_hash_version: descriptor.validator_set_hash_version,
            validator_set_hash: descriptor.validator_set_hash,
            validator_count: descriptor.validator_count,
            min_quorum: descriptor.min_quorum,
            qc_mode_tag: descriptor.qc_mode_tag.clone(),
        })
    }
}

fn validate_lane_block_new_view_body(
    body: &LaneBlockNewViewBodyV1,
) -> Result<(), LaneAutonomousArtifactError> {
    if body.version != 1 {
        return Err(LaneAutonomousArtifactError::UnsupportedVersion);
    }
    let validator_count = usize::try_from(body.validator_count)
        .map_err(|_| LaneAutonomousArtifactError::InvalidNewViewBody)?;
    if body.proposal_height == 0
        || body.lane_block_height == 0
        || protocol_hash_bytes_are_zero(body.lane_incarnation.as_ref())
        || body.qc_mode_tag.trim().is_empty()
        || body.qc_mode_tag.len() > MAX_LANE_NEW_VIEW_QC_MODE_TAG_BYTES
        || body.from_view.checked_add(1) != Some(body.target_view)
        || body.validator_set_hash_version != VALIDATOR_SET_HASH_VERSION_V1
        || body.validator_count == 0
        || validator_count > MAX_LANE_BLOCK_VALIDATORS
        || body.min_quorum == 0
        || body.min_quorum > body.validator_count
        || usize::try_from(body.min_quorum).ok()
            != Some(crate::sumeragi::network_topology::commit_quorum_from_len(
                validator_count,
            ))
    {
        return Err(LaneAutonomousArtifactError::InvalidNewViewBody);
    }
    Ok(())
}

impl LaneBlockNewViewVoteV1 {
    /// Sign a canonical NewView body with a lane committee key.
    pub(crate) fn new_signed(
        body: LaneBlockNewViewBodyV1,
        signer: PeerId,
        private_key: &PrivateKey,
    ) -> Result<Self, LaneAutonomousArtifactError> {
        validate_lane_block_new_view_body(&body)?;
        if !peer_uses_bls_normal(&signer) {
            return Err(LaneAutonomousArtifactError::ProducerNotBlsNormal);
        }
        let preimage = body.signature_preimage()?;
        let bls_signature = Signature::try_new(private_key, &preimage)
            .map_err(|_| LaneAutonomousArtifactError::InvalidNewViewSignature)?
            .payload()
            .to_vec();
        let vote = Self {
            body,
            signer,
            bls_signature,
        };
        vote.validate_ingress()?;
        Ok(vote)
    }

    /// Verify shape, signer algorithm, and individual BLS signature.
    pub(crate) fn validate_ingress(&self) -> Result<(), LaneAutonomousArtifactError> {
        validate_lane_block_new_view_body(&self.body)?;
        if !peer_uses_bls_normal(&self.signer) {
            return Err(LaneAutonomousArtifactError::ProducerNotBlsNormal);
        }
        let preimage = self.body.signature_preimage()?;
        Signature::try_from_bytes(&self.bls_signature)
            .map_err(|_| LaneAutonomousArtifactError::InvalidNewViewSignature)?
            .verify(self.signer.public_key(), &preimage)
            .map_err(|_| LaneAutonomousArtifactError::InvalidNewViewSignature)
    }
}

fn protocol_hash_bytes_are_zero(hash: &[u8]) -> bool {
    // These records reserve `Hash::prehashed([0; 32])` as a sentinel, but
    // `Hash` forces its marker bit on construction. A bytewise all-zero check
    // therefore can never recognize the sentinel.
    hash == Hash::prehashed([0; Hash::LENGTH]).as_ref()
}

fn hash_is_nonzero(hash: Hash) -> bool {
    !protocol_hash_bytes_are_zero(hash.as_ref())
}

fn lane_drain_frontier_shape_is_valid(
    frontier: &LaneDrainFrontierV1,
) -> Result<(), LaneDrainCertificateError> {
    if frontier.version != LaneDrainFrontierV1::VERSION {
        return Err(LaneDrainCertificateError::UnsupportedVersion);
    }
    if !hash_is_nonzero(frontier.lane_incarnation)
        || (frontier.lane_block_height == 0) != frontier.lane_block_descriptor_hash.is_none()
        || frontier
            .lane_block_descriptor_hash
            .is_some_and(|hash| !hash_is_nonzero(hash))
    {
        return Err(LaneDrainCertificateError::FrontierHashMismatch);
    }
    if frontier.unresolved_evidence_root != lane_drain_empty_unresolved_evidence_root() {
        return Err(LaneDrainCertificateError::UnresolvedEvidence);
    }
    let Some(native) = frontier.native_application else {
        return Ok(());
    };
    let typed_hash_is_nonzero = |hash: &[u8]| !protocol_hash_bytes_are_zero(hash);
    if native.version != 1
        || frontier.lane_block_height == 0
        || native.predecessor_height.checked_add(1) != Some(frontier.lane_block_height)
        || (native.predecessor_height == 0) != native.predecessor_descriptor_hash.is_none()
        || native
            .predecessor_descriptor_hash
            .is_some_and(|hash| !hash_is_nonzero(hash))
        || !hash_is_nonzero(native.participant_proposal_hash)
        || !typed_hash_is_nonzero(native.participant_settlement_hash.as_ref())
        || native.source_count == 0
        || usize::try_from(native.source_count)
            .map_or(true, |count| count > MAX_MERGE_EXECUTION_ENTRYPOINTS)
        || native.application_block_height == 0
        || !typed_hash_is_nonzero(native.application_block_hash.as_ref())
        || !hash_is_nonzero(native.executed_block_wire_hash)
        || !typed_hash_is_nonzero(native.finality_artifact_hash.as_ref())
        || !hash_is_nonzero(native.application_manifest_root)
        || native.application_manifest_leaf_count == 0
        || native.application_manifest_leaf_index >= native.application_manifest_leaf_count
        || !hash_is_nonzero(native.manifest_artifact_hash)
        || !hash_is_nonzero(native.receipt_artifact_hash)
        || !hash_is_nonzero(native.latest_index_artifact_hash)
    {
        return Err(LaneDrainCertificateError::InvalidFrontierEvidence);
    }
    Ok(())
}

/// Validate one evidence-aware drain frontier independently of mutable state.
pub(crate) fn validate_lane_drain_frontier(
    frontier: &LaneDrainFrontierV1,
) -> Result<(), LaneDrainCertificateError> {
    lane_drain_frontier_shape_is_valid(frontier)
}

/// Validate a canonical drain intent independently of mutable runtime state.
pub(crate) fn validate_lane_drain_intent(
    intent: &LaneDrainIntentV1,
) -> Result<(), LaneDrainCertificateError> {
    let validator_count = usize::try_from(intent.validator_count)
        .map_err(|_| LaneDrainCertificateError::InvalidIntent)?;
    if intent.version != 1 {
        return Err(LaneDrainCertificateError::UnsupportedVersion);
    }
    if intent.close_global_height == 0
        || protocol_hash_bytes_are_zero(intent.lane_incarnation.as_ref())
        || intent.validator_set_hash_version != VALIDATOR_SET_HASH_VERSION_V1
        || validator_count == 0
        || validator_count > MAX_LANE_BLOCK_VALIDATORS
        || intent.validator_set.len() != validator_count
        || intent.validator_set_hash != HashOf::new(&intent.validator_set)
        || intent
            .validator_set
            .iter()
            .any(|peer| !peer_uses_bls_normal(peer))
        || intent
            .validator_set
            .windows(2)
            .any(|pair| pair[0] >= pair[1])
        || intent.min_quorum == 0
        || intent.min_quorum > intent.validator_count
        || usize::try_from(intent.min_quorum).ok()
            != Some(crate::sumeragi::network_topology::commit_quorum_from_len(
                validator_count,
            ))
    {
        return Err(LaneDrainCertificateError::InvalidIntent);
    }
    lane_drain_frontier_shape_is_valid(&intent.initial_frontier)?;
    if !intent.initial_frontier.matches_route(
        intent.lane_id,
        intent.dataspace_id,
        intent.lane_incarnation,
    ) {
        return Err(LaneDrainCertificateError::FrontierRouteMismatch);
    }
    Ok(())
}

/// Validate a drain certificate body independently of signatures and mutable
/// lane lifecycle state.
pub(crate) fn validate_lane_drain_certificate_body(
    body: &LaneDrainCertificateBodyV1,
) -> Result<(), LaneDrainCertificateError> {
    if body.version != 1 {
        return Err(LaneDrainCertificateError::UnsupportedVersion);
    }
    validate_lane_drain_intent(&body.intent)?;
    if body.final_frontier.lane_block_height < body.intent.initial_frontier.lane_block_height {
        return Err(LaneDrainCertificateError::FrontierRegression);
    }
    lane_drain_frontier_shape_is_valid(&body.final_frontier)?;
    if !body.final_frontier.matches_route(
        body.intent.lane_id,
        body.intent.dataspace_id,
        body.intent.lane_incarnation,
    ) {
        return Err(LaneDrainCertificateError::FrontierRouteMismatch);
    }
    if body.final_frontier.lane_block_height == body.intent.initial_frontier.lane_block_height
        && body.final_frontier != body.intent.initial_frontier
    {
        return Err(LaneDrainCertificateError::InvalidFrontierEvidence);
    }
    Ok(())
}

impl LaneDrainVoteV1 {
    /// Sign one exact drain frontier with a lane committee key.
    pub(crate) fn new_signed(
        body: LaneDrainCertificateBodyV1,
        signer: PeerId,
        private_key: &PrivateKey,
    ) -> Result<Self, LaneDrainCertificateError> {
        validate_lane_drain_certificate_body(&body)?;
        if !peer_uses_bls_normal(&signer) {
            return Err(LaneDrainCertificateError::InvalidVoteSignature);
        }
        if !body.intent.validator_set.contains(&signer) {
            return Err(LaneDrainCertificateError::SignerNotInCommittee);
        }
        let bls_signature = Signature::try_new(private_key, &body.signature_preimage())
            .map_err(|_| LaneDrainCertificateError::InvalidVoteSignature)?
            .payload()
            .to_vec();
        let proof_of_possession = iroha_crypto::bls_normal_pop_prove(private_key)
            .map_err(|_| LaneDrainCertificateError::InvalidProofOfPossession)?;
        let vote = Self {
            body,
            signer,
            proof_of_possession,
            bls_signature,
        };
        vote.validate_ingress()?;
        Ok(vote)
    }

    /// Verify shape, signer algorithm, and the individual BLS signature.
    pub(crate) fn validate_ingress(&self) -> Result<(), LaneDrainCertificateError> {
        validate_lane_drain_certificate_body(&self.body)?;
        if !self.body.intent.validator_set.contains(&self.signer) {
            return Err(LaneDrainCertificateError::SignerNotInCommittee);
        }
        if norito::encode_canonical(self)
            .map_or(true, |encoded| encoded.len() > MAX_LANE_DRAIN_VOTE_BYTES)
        {
            return Err(LaneDrainCertificateError::VoteTooLarge);
        }
        if self.bls_signature.len() != LANE_BLS_PROOF_BYTES
            || self.proof_of_possession.len() != LANE_BLS_PROOF_BYTES
            || !peer_uses_bls_normal(&self.signer)
        {
            return Err(LaneDrainCertificateError::InvalidVoteSignature);
        }
        iroha_crypto::bls_normal_pop_verify(self.signer.public_key(), &self.proof_of_possession)
            .map_err(|_| LaneDrainCertificateError::InvalidProofOfPossession)?;
        Signature::try_from_bytes(&self.bls_signature)
            .map_err(|_| LaneDrainCertificateError::InvalidVoteSignature)?
            .verify(self.signer.public_key(), &self.body.signature_preimage())
            .map_err(|_| LaneDrainCertificateError::InvalidVoteSignature)
    }
}

/// Aggregate distinct valid drain votes into a restart-verifiable certificate.
pub(crate) fn aggregate_lane_drain_votes(
    body: LaneDrainCertificateBodyV1,
    validator_set: Vec<PeerId>,
    votes: &[LaneDrainVoteV1],
) -> Result<LaneDrainCertificateV1, LaneDrainCertificateError> {
    validate_lane_drain_certificate_body(&body)?;
    validate_lane_block_validator_set_fields(
        body.intent.validator_set_hash_version,
        body.intent.validator_set_hash,
        body.intent.validator_count,
        body.intent.min_quorum,
        &validator_set,
    )
    .map_err(|_| LaneDrainCertificateError::InvalidValidatorSet)?;
    if validator_set.as_slice() != body.intent.validator_set.as_slice() {
        return Err(LaneDrainCertificateError::InvalidValidatorSet);
    }

    let mut signatures = BTreeMap::<usize, (Vec<u8>, Vec<u8>)>::new();
    for vote in votes {
        if vote.body != body {
            return Err(LaneDrainCertificateError::BodyMismatch);
        }
        vote.validate_ingress()?;
        let index = validator_set
            .iter()
            .position(|validator| validator == &vote.signer)
            .ok_or(LaneDrainCertificateError::SignerNotInCommittee)?;
        if signatures
            .insert(
                index,
                (vote.bls_signature.clone(), vote.proof_of_possession.clone()),
            )
            .is_some()
        {
            return Err(LaneDrainCertificateError::DuplicateSigner);
        }
    }
    if signatures.len()
        < usize::try_from(body.intent.min_quorum)
            .map_err(|_| LaneDrainCertificateError::InvalidIntent)?
    {
        return Err(LaneDrainCertificateError::QuorumNotMet);
    }

    let mut signers_bitmap = vec![0_u8; validator_set.len().div_ceil(8)];
    let mut signer_proofs = Vec::with_capacity(signatures.len());
    let ordered_signatures = signatures
        .into_iter()
        .map(|(index, (signature, proof_of_possession))| {
            signers_bitmap[index / 8] |= 1_u8 << (index % 8);
            signer_proofs.push(MergeSignerProof {
                signer: u32::try_from(index)
                    .map_err(|_| LaneDrainCertificateError::InvalidBitmap)?,
                proof_of_possession,
            });
            Ok(signature)
        })
        .collect::<Result<Vec<_>, LaneDrainCertificateError>>()?;
    let signature_refs = ordered_signatures
        .iter()
        .map(Vec::as_slice)
        .collect::<Vec<_>>();
    let aggregate_signature = iroha_crypto::bls_normal_aggregate_signatures(&signature_refs)
        .map_err(|_| LaneDrainCertificateError::InvalidAggregateSignature)?;
    let certificate = LaneDrainCertificateV1 {
        body,
        validator_set,
        signers_bitmap,
        signer_proofs,
        aggregate_signature,
    };
    validate_lane_drain_certificate(&certificate)?;
    Ok(certificate)
}

/// Validate a self-contained drain certificate, including signer PoPs and the
/// aggregate BLS-normal signature.
pub(crate) fn validate_lane_drain_certificate(
    certificate: &LaneDrainCertificateV1,
) -> Result<(), LaneDrainCertificateError> {
    let body = &certificate.body;
    validate_lane_drain_certificate_body(body)?;
    validate_lane_block_validator_set_fields(
        body.intent.validator_set_hash_version,
        body.intent.validator_set_hash,
        body.intent.validator_count,
        body.intent.min_quorum,
        &certificate.validator_set,
    )
    .map_err(|_| LaneDrainCertificateError::InvalidValidatorSet)?;
    if certificate.validator_set.as_slice() != body.intent.validator_set.as_slice() {
        return Err(LaneDrainCertificateError::InvalidValidatorSet);
    }
    if norito::encode_canonical(certificate).map_or(true, |encoded| {
        encoded.len() > MAX_LANE_DRAIN_CERTIFICATE_BYTES
    }) {
        return Err(LaneDrainCertificateError::CertificateTooLarge);
    }
    let expected_bitmap_len = certificate.validator_set.len().div_ceil(8);
    if certificate.signers_bitmap.len() != expected_bitmap_len
        || certificate.aggregate_signature.len() != LANE_BLS_PROOF_BYTES
    {
        return Err(LaneDrainCertificateError::InvalidBitmap);
    }
    if let Some(last) = certificate.signers_bitmap.last().copied() {
        let used_bits = certificate.validator_set.len() % 8;
        if used_bits != 0 && last & !((1_u8 << used_bits) - 1) != 0 {
            return Err(LaneDrainCertificateError::InvalidBitmap);
        }
    }

    let mut selected_indices = Vec::new();
    for (byte_index, byte) in certificate.signers_bitmap.iter().copied().enumerate() {
        for bit in 0..8 {
            if byte & (1_u8 << bit) == 0 {
                continue;
            }
            let index = byte_index * 8 + bit;
            if index >= certificate.validator_set.len() {
                return Err(LaneDrainCertificateError::InvalidBitmap);
            }
            selected_indices.push(index);
        }
    }
    if selected_indices.len()
        < usize::try_from(body.intent.min_quorum)
            .map_err(|_| LaneDrainCertificateError::InvalidIntent)?
        || certificate.signer_proofs.len() != selected_indices.len()
    {
        return Err(LaneDrainCertificateError::QuorumNotMet);
    }

    let mut public_keys = Vec::with_capacity(selected_indices.len());
    let mut pop_refs = Vec::with_capacity(selected_indices.len());
    for (index, proof) in selected_indices.iter().zip(&certificate.signer_proofs) {
        let expected_index =
            u32::try_from(*index).map_err(|_| LaneDrainCertificateError::InvalidBitmap)?;
        if proof.signer != expected_index || proof.proof_of_possession.len() != LANE_BLS_PROOF_BYTES
        {
            return Err(LaneDrainCertificateError::InvalidProofOfPossession);
        }
        let validator = certificate
            .validator_set
            .get(*index)
            .ok_or(LaneDrainCertificateError::InvalidBitmap)?;
        if !peer_uses_bls_normal(validator)
            || iroha_crypto::bls_normal_pop_verify(
                validator.public_key(),
                &proof.proof_of_possession,
            )
            .is_err()
        {
            return Err(LaneDrainCertificateError::InvalidProofOfPossession);
        }
        public_keys.push(validator.public_key());
        pop_refs.push(proof.proof_of_possession.as_slice());
    }
    iroha_crypto::bls_normal_verify_preaggregated_same_message(
        &body.signature_preimage(),
        &certificate.aggregate_signature,
        &public_keys,
        &pop_refs,
    )
    .map_err(|_| LaneDrainCertificateError::InvalidAggregateSignature)
}

/// Aggregate distinct, individually valid NewView votes in canonical committee order.
pub(crate) fn aggregate_lane_block_new_view_votes(
    body: LaneBlockNewViewBodyV1,
    validator_set: Vec<PeerId>,
    votes: &[LaneBlockNewViewVoteV1],
) -> Result<LaneBlockNewViewCertificateV1, LaneAutonomousArtifactError> {
    validate_lane_block_new_view_body(&body)?;
    validate_lane_block_validator_set_fields(
        body.validator_set_hash_version,
        body.validator_set_hash,
        body.validator_count,
        body.min_quorum,
        &validator_set,
    )
    .map_err(|_| LaneAutonomousArtifactError::InvalidNewViewBody)?;
    let mut signatures = BTreeMap::<usize, Vec<u8>>::new();
    for vote in votes {
        if vote.body != body {
            return Err(LaneAutonomousArtifactError::NewViewBodyMismatch);
        }
        vote.validate_ingress()?;
        let index = validator_set
            .iter()
            .position(|validator| validator == &vote.signer)
            .ok_or(LaneAutonomousArtifactError::NewViewSignerNotInCommittee)?;
        if signatures
            .insert(index, vote.bls_signature.clone())
            .is_some()
        {
            return Err(LaneAutonomousArtifactError::DuplicateNewViewSigner);
        }
    }
    if signatures.len()
        < usize::try_from(body.min_quorum)
            .map_err(|_| LaneAutonomousArtifactError::InvalidNewViewBody)?
    {
        return Err(LaneAutonomousArtifactError::NewViewQuorumNotMet);
    }
    let mut signers_bitmap = vec![0_u8; validator_set.len().div_ceil(8)];
    let ordered = signatures
        .into_iter()
        .map(|(index, signature)| {
            signers_bitmap[index / 8] |= 1_u8 << (index % 8);
            signature
        })
        .collect::<Vec<_>>();
    let refs = ordered.iter().map(Vec::as_slice).collect::<Vec<_>>();
    let bls_aggregate_signature = iroha_crypto::bls_normal_aggregate_signatures(&refs)
        .map_err(|_| LaneAutonomousArtifactError::NewViewAggregation)?;
    Ok(LaneBlockNewViewCertificateV1 {
        body,
        validator_set,
        signers_bitmap,
        bls_aggregate_signature,
    })
}

/// Validate a NewView certificate, including exact signer PoPs and aggregate signature.
pub(crate) fn validate_lane_block_new_view_certificate(
    certificate: &LaneBlockNewViewCertificateV1,
    signer_pops: &BTreeMap<PublicKey, Vec<u8>>,
) -> Result<(), LaneAutonomousArtifactError> {
    let body = &certificate.body;
    validate_lane_block_new_view_body(body)?;
    validate_lane_block_validator_set_fields(
        body.validator_set_hash_version,
        body.validator_set_hash,
        body.validator_count,
        body.min_quorum,
        &certificate.validator_set,
    )
    .map_err(|_| LaneAutonomousArtifactError::InvalidNewViewBody)?;
    if certificate.signers_bitmap.len() != certificate.validator_set.len().div_ceil(8)
        || certificate.bls_aggregate_signature.is_empty()
    {
        return Err(LaneAutonomousArtifactError::InvalidNewViewBitmap);
    }
    let mut signer_count = 0_usize;
    let mut public_keys = Vec::<&PublicKey>::new();
    let mut pop_refs = Vec::<&[u8]>::new();
    let mut selected_keys = BTreeSet::new();
    for (byte_index, byte) in certificate.signers_bitmap.iter().copied().enumerate() {
        for bit in 0..8 {
            if byte & (1_u8 << bit) == 0 {
                continue;
            }
            let signer_index = byte_index * 8 + bit;
            let signer = certificate
                .validator_set
                .get(signer_index)
                .ok_or(LaneAutonomousArtifactError::InvalidNewViewBitmap)?;
            if !peer_uses_bls_normal(signer) {
                return Err(LaneAutonomousArtifactError::ProducerNotBlsNormal);
            }
            let public_key = signer.public_key();
            let pop = signer_pops
                .get(public_key)
                .ok_or(LaneAutonomousArtifactError::InvalidNewViewPop)?;
            iroha_crypto::bls_normal_pop_verify(public_key, pop)
                .map_err(|_| LaneAutonomousArtifactError::InvalidNewViewPop)?;
            selected_keys.insert(public_key.clone());
            public_keys.push(public_key);
            pop_refs.push(pop.as_slice());
            signer_count = signer_count.saturating_add(1);
        }
    }
    if signer_count
        < usize::try_from(body.min_quorum)
            .map_err(|_| LaneAutonomousArtifactError::InvalidNewViewBody)?
    {
        return Err(LaneAutonomousArtifactError::NewViewQuorumNotMet);
    }
    if selected_keys != signer_pops.keys().cloned().collect::<BTreeSet<_>>() {
        return Err(LaneAutonomousArtifactError::InvalidNewViewPop);
    }
    let preimage = body.signature_preimage()?;
    iroha_crypto::bls_normal_verify_preaggregated_same_message(
        &preimage,
        &certificate.bls_aggregate_signature,
        &public_keys,
        &pop_refs,
    )
    .map_err(|_| LaneAutonomousArtifactError::InvalidNewViewAggregate)
}

/// Validate an origin-view availability DELIVER certificate against the exact
/// producer-authenticated executable payload.
///
/// Availability is retained across authenticated NewView transitions, but its
/// durable proof is immutable: both the outer Prepare QC and embedded READY QC
/// must certify [`LaneExecutablePayloadV1::origin_proposal`]. A Prepare QC for a
/// retargeted NewView cursor is rejected even when its signatures are valid.
pub(crate) fn validate_lane_payload_availability_certificate(
    durable: &DurableLanePayloadAvailabilityCertificateV1,
    executable_payload: &LaneExecutablePayloadV1,
    expected_chain_id_hash: Hash,
    expected_epoch: u64,
) -> Result<(), LaneAutonomousArtifactError> {
    executable_payload.validate(expected_chain_id_hash, expected_epoch)?;
    if durable.certificate.body.phase != CertPhase::Prepare {
        return Err(LaneAutonomousArtifactError::InvalidAvailabilityCertificate);
    }
    let availability_qc = durable
        .certificate
        .payload_availability_qc
        .as_ref()
        .ok_or(LaneAutonomousArtifactError::InvalidAvailabilityCertificate)?;
    let certified_proposal = &executable_payload.origin_proposal;
    if durable.certificate.body != certified_proposal.vote_body(CertPhase::Prepare)
        || durable.certificate.validator_set != certified_proposal.descriptor.validator_set
        || durable.certificate.signers_bitmap != availability_qc.signers_bitmap
    {
        return Err(LaneAutonomousArtifactError::AvailabilityMismatch);
    }
    validate_lane_payload_availability_body_against_payload(
        &availability_qc.body,
        executable_payload,
        certified_proposal,
        expected_chain_id_hash,
        expected_epoch,
    )?;
    validate_lane_payload_availability_qc(availability_qc)
        .map_err(|_| LaneAutonomousArtifactError::InvalidAvailabilityCertificate)?;
    let historical_pops = availability_qc
        .validator_set
        .iter()
        .cloned()
        .zip(availability_qc.validator_set_pops.iter().cloned())
        .map(|(peer, pop)| (peer.public_key().clone(), pop))
        .collect::<BTreeMap<_, _>>();
    validate_lane_block_qc_aggregate(&durable.certificate, &historical_pops)
        .map_err(|_| LaneAutonomousArtifactError::InvalidAvailabilityCertificate)?;
    validate_qc_matches_proposal(&durable.certificate, certified_proposal)
        .map_err(|_| LaneAutonomousArtifactError::AvailabilityMismatch)
}

/// Validate a complete cursor-payload-certificate-cursor transition.
pub(crate) fn validate_lane_block_new_view_transition(
    source: &LaneBlockProposalV1,
    target: &LaneBlockProposalV1,
    executable_payload: &LaneExecutablePayloadV1,
    durable_certificate: &DurableLaneBlockNewViewCertificateV1,
    expected_chain_id_hash: Hash,
    expected_epoch: u64,
) -> Result<(), LaneAutonomousArtifactError> {
    executable_payload.validate(expected_chain_id_hash, expected_epoch)?;
    validate_lane_block_new_view_certificate(
        &durable_certificate.certificate,
        &durable_certificate.signer_pops,
    )?;
    let expected_body = LaneBlockNewViewBodyV1::for_transition(
        source,
        executable_payload,
        target.descriptor.lane_block_view,
        expected_chain_id_hash,
        expected_epoch,
    )?;
    if durable_certificate.certificate.body != expected_body {
        return Err(LaneAutonomousArtifactError::NewViewSourceMismatch);
    }
    if retarget_lane_block_proposal_view(source, expected_body.target_view)? != *target {
        return Err(LaneAutonomousArtifactError::NewViewTargetMismatch);
    }
    Ok(())
}

/// Validate a compacted lane view checkpoint without consulting discarded
/// certificates or mutable committee state.
pub(crate) fn validate_lane_block_view_checkpoint(
    checkpoint: &DurableLaneBlockViewCheckpointV1,
    executable_payload: &LaneExecutablePayloadV1,
    expected_chain_id_hash: Hash,
    expected_epoch: u64,
) -> Result<(), LaneAutonomousArtifactError> {
    executable_payload.validate(expected_chain_id_hash, expected_epoch)?;
    let source_view = checkpoint.source_proposal.descriptor.lane_block_view;
    if source_view == 0 {
        return Err(LaneAutonomousArtifactError::InvalidNewViewBody);
    }
    let expected_source =
        retarget_lane_block_proposal_exact_view(&executable_payload.origin_proposal, source_view)?;
    if expected_source != checkpoint.source_proposal {
        return Err(LaneAutonomousArtifactError::NewViewSourceMismatch);
    }
    let target_view = source_view
        .checked_add(1)
        .ok_or(LaneAutonomousArtifactError::NewViewOverflow)?;
    let expected_target =
        retarget_lane_block_proposal_view(&checkpoint.source_proposal, target_view)?;
    if expected_target != checkpoint.target_proposal {
        return Err(LaneAutonomousArtifactError::NewViewTargetMismatch);
    }
    validate_lane_block_new_view_transition(
        &checkpoint.source_proposal,
        &checkpoint.target_proposal,
        executable_payload,
        &checkpoint.certificate,
        expected_chain_id_hash,
        expected_epoch,
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct LaneBlockNewViewSlotKey {
    chain_id_hash: Hash,
    epoch: u64,
    lane_id: LaneId,
    dataspace_id: DataSpaceId,
    lane_incarnation: Hash,
    lane_block_height: u64,
    target_view: u64,
}

impl From<&LaneBlockNewViewBodyV1> for LaneBlockNewViewSlotKey {
    fn from(body: &LaneBlockNewViewBodyV1) -> Self {
        Self {
            chain_id_hash: body.chain_id_hash,
            epoch: body.epoch,
            lane_id: body.lane_id,
            dataspace_id: body.dataspace_id,
            lane_incarnation: body.lane_incarnation,
            lane_block_height: body.lane_block_height,
            target_view: body.target_view,
        }
    }
}

/// Result of inserting a pre-validated NewView certificate into the bounded cache.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LaneBlockNewViewCacheOutcome {
    /// Certificate body was newly retained.
    Inserted,
    /// The same certified body was already retained.
    Duplicate,
}

/// Bounded conflict detector for independently advancing lane views.
#[derive(Clone, Debug)]
pub(crate) struct LaneBlockNewViewCertificateCache {
    capacity: usize,
    certificates: BTreeMap<LaneBlockNewViewSlotKey, LaneBlockNewViewCertificateV1>,
    order: VecDeque<LaneBlockNewViewSlotKey>,
}

/// Bounded vote collector for lane-local NewView certificates.
#[derive(Clone, Debug)]
pub(crate) struct LaneBlockNewViewVoteCache {
    capacity: usize,
    votes: BTreeMap<
        LaneBlockNewViewSlotKey,
        (
            LaneBlockNewViewBodyV1,
            BTreeMap<PeerId, LaneBlockNewViewVoteV1>,
        ),
    >,
    order: VecDeque<LaneBlockNewViewSlotKey>,
}

impl LaneBlockNewViewVoteCache {
    /// Construct a bounded vote collector.
    #[must_use]
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            votes: BTreeMap::new(),
            order: VecDeque::new(),
        }
    }

    /// Insert a signed vote and return a certificate once quorum is reached.
    pub(crate) fn insert_and_maybe_seal(
        &mut self,
        vote: LaneBlockNewViewVoteV1,
        validator_set: &[PeerId],
    ) -> Result<
        (
            LaneBlockNewViewCacheOutcome,
            Option<LaneBlockNewViewCertificateV1>,
        ),
        LaneAutonomousArtifactError,
    > {
        vote.validate_ingress()?;
        validate_lane_block_validator_set_fields(
            vote.body.validator_set_hash_version,
            vote.body.validator_set_hash,
            vote.body.validator_count,
            vote.body.min_quorum,
            validator_set,
        )
        .map_err(|_| LaneAutonomousArtifactError::InvalidNewViewBody)?;
        if !validator_set.contains(&vote.signer) {
            return Err(LaneAutonomousArtifactError::NewViewSignerNotInCommittee);
        }
        let key = LaneBlockNewViewSlotKey::from(&vote.body);
        if let Some((existing_body, existing_votes)) = self.votes.get(&key) {
            if existing_body != &vote.body {
                if existing_votes.contains_key(&vote.signer) {
                    return Err(LaneAutonomousArtifactError::NewViewBodyMismatch);
                }
                // One target slot cannot collect competing bodies in the same
                // bounded cache: retain the first observed body fail-closed.
                return Err(LaneAutonomousArtifactError::NewViewBodyMismatch);
            }
            if let Some(existing) = existing_votes.get(&vote.signer) {
                if existing == &vote {
                    return Ok((LaneBlockNewViewCacheOutcome::Duplicate, None));
                }
                return Err(LaneAutonomousArtifactError::InvalidNewViewSignature);
            }
        }

        if !self.votes.contains_key(&key) {
            self.votes.insert(key, (vote.body.clone(), BTreeMap::new()));
            self.order.push_back(key);
        }
        while self.votes.len() > self.capacity {
            if let Some(oldest) = self.order.pop_front() {
                self.votes.remove(&oldest);
            }
        }
        let (body, votes) = self
            .votes
            .get_mut(&key)
            .expect("newest NewView vote slot survives bounded eviction");
        votes.insert(vote.signer.clone(), vote);
        let certificate = if votes.len()
            >= usize::try_from(body.min_quorum)
                .map_err(|_| LaneAutonomousArtifactError::InvalidNewViewBody)?
        {
            Some(aggregate_lane_block_new_view_votes(
                body.clone(),
                validator_set.to_vec(),
                &votes.values().cloned().collect::<Vec<_>>(),
            )?)
        } else {
            None
        };
        Ok((LaneBlockNewViewCacheOutcome::Inserted, certificate))
    }

    /// Return whether an identical vote is already retained.
    pub(crate) fn contains(&self, vote: &LaneBlockNewViewVoteV1) -> bool {
        self.votes
            .get(&LaneBlockNewViewSlotKey::from(&vote.body))
            .and_then(|(_, votes)| votes.get(&vote.signer))
            == Some(vote)
    }

    /// Snapshot retained votes produced by one local committee identity.
    pub(crate) fn votes_for_signer(&self, signer: &PeerId) -> Vec<LaneBlockNewViewVoteV1> {
        self.votes
            .values()
            .filter_map(|(_, votes)| votes.get(signer).cloned())
            .collect()
    }
}

impl LaneBlockNewViewCertificateCache {
    /// Construct a cache with a strict minimum capacity of one.
    #[must_use]
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            certificates: BTreeMap::new(),
            order: VecDeque::new(),
        }
    }

    /// Insert a certificate after full aggregate validation.
    pub(crate) fn insert(
        &mut self,
        certificate: LaneBlockNewViewCertificateV1,
        signer_pops: &BTreeMap<PublicKey, Vec<u8>>,
    ) -> Result<LaneBlockNewViewCacheOutcome, LaneAutonomousArtifactError> {
        validate_lane_block_new_view_certificate(&certificate, signer_pops)?;
        let key = LaneBlockNewViewSlotKey::from(&certificate.body);
        if let Some(existing) = self.certificates.get(&key) {
            if existing.body == certificate.body {
                return Ok(LaneBlockNewViewCacheOutcome::Duplicate);
            }
            return Err(LaneAutonomousArtifactError::NewViewBodyMismatch);
        }
        self.certificates.insert(key, certificate);
        self.order.push_back(key);
        while self.certificates.len() > self.capacity {
            if let Some(oldest) = self.order.pop_front() {
                self.certificates.remove(&oldest);
            }
        }
        Ok(LaneBlockNewViewCacheOutcome::Inserted)
    }

    /// Return whether the exact aggregate certificate is already retained.
    pub(crate) fn contains(&self, certificate: &LaneBlockNewViewCertificateV1) -> bool {
        self.certificates
            .get(&LaneBlockNewViewSlotKey::from(&certificate.body))
            == Some(certificate)
    }
}

/// Individual lane-local block vote before committee aggregation.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, JsonSerialize)]
pub struct LaneBlockVoteV1 {
    /// Body signed by the lane validator.
    pub body: LaneBlockVoteBodyV1,
    /// Separate exact-payload READY vote paired with autonomous prepares.
    pub payload_availability_vote: Option<LanePayloadAvailabilityVoteV1>,
    /// Validator that produced the vote.
    pub signer: PeerId,
    /// BLS signature over [`LaneBlockVoteBodyV1::signature_preimage`].
    pub bls_signature: Vec<u8>,
}

struct RequiredLanePayloadAvailabilityVote(Option<LanePayloadAvailabilityVoteV1>);

impl norito::json::JsonDeserialize for RequiredLanePayloadAvailabilityVote {
    fn json_deserialize(
        parser: &mut norito::json::Parser<'_>,
    ) -> Result<Self, norito::json::Error> {
        <Option<LanePayloadAvailabilityVoteV1> as norito::json::JsonDeserialize>::json_deserialize(
            parser,
        )
        .map(Self)
    }
}

#[derive(JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct LaneBlockVoteJson {
    body: LaneBlockVoteBodyV1,
    payload_availability_vote: RequiredLanePayloadAvailabilityVote,
    signer: PeerId,
    bls_signature: Vec<u8>,
}

impl norito::json::JsonDeserialize for LaneBlockVoteV1 {
    fn json_deserialize(
        parser: &mut norito::json::Parser<'_>,
    ) -> Result<Self, norito::json::Error> {
        let decoded =
            <LaneBlockVoteJson as norito::json::JsonDeserialize>::json_deserialize(parser)?;
        Ok(Self {
            body: decoded.body,
            payload_availability_vote: decoded.payload_availability_vote.0,
            signer: decoded.signer,
            bls_signature: decoded.bls_signature,
        })
    }
}

/// Stable key for one lane-local proposal session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct LaneBlockSessionKey {
    /// Lane whose local block is being certified.
    pub(crate) lane_id: LaneId,
    /// Dataspace bound to the lane-local block.
    pub(crate) dataspace_id: DataSpaceId,
    /// Exact lane lifecycle incarnation.
    pub(crate) lane_incarnation: Hash,
    /// Lane-local block height.
    pub(crate) lane_block_height: u64,
    /// Lane-local view.
    pub(crate) lane_block_view: u64,
    /// Proposal hash certified by votes and QCs in this session.
    pub(crate) proposal_hash: Hash,
}

/// Stable key for detecting conflicting proposals for the same lane slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct LaneBlockSlotKey {
    lane_id: LaneId,
    dataspace_id: DataSpaceId,
    lane_incarnation: Hash,
    lane_block_height: u64,
    lane_block_view: u64,
}

/// Stable key for signer commit-vote safety.
///
/// Lane views are intentionally excluded: a validator must not commit-vote two
/// different payloads for the same lane-local height, even if global proposal
/// retries move the lane block to a later view.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct LaneBlockCommitSlotKey {
    lane_id: LaneId,
    dataspace_id: DataSpaceId,
    lane_incarnation: Hash,
    lane_block_height: u64,
}

/// Cached lane-local proposal, votes, and QCs for one proposal hash.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct LaneBlockSession {
    /// Proposal artifact, when it has arrived.
    pub(crate) proposal: Option<LaneBlockProposalV1>,
    /// Exact autonomous payload/session body authorized from durable bytes.
    pub(crate) payload_availability_body: Option<LanePayloadAvailabilityBodyV1>,
    /// Prepare votes keyed by signer.
    pub(crate) prepare_votes: BTreeMap<PeerId, LaneBlockVoteV1>,
    /// Commit votes keyed by signer.
    pub(crate) commit_votes: BTreeMap<PeerId, LaneBlockVoteV1>,
    /// Prepare QC, when one has arrived.
    pub(crate) prepare_qc: Option<LaneBlockQcV1>,
    /// Commit QC, when one has arrived.
    pub(crate) commit_qc: Option<LaneBlockQcV1>,
    /// Prepare QC was sealed locally and has not yet been handed to transport.
    pending_prepare_qc_broadcast: bool,
    /// Commit QC was sealed locally and has not yet been handed to transport.
    pending_commit_qc_broadcast: bool,
    /// Proposal plus prepare QC are ready for a local commit vote handoff.
    pending_commit_vote_request: bool,
    /// Local commit vote handoff was already drained for this session.
    commit_vote_request_drained: bool,
    /// Proposal plus prepare/commit QCs are ready and have not yet been drained.
    pending_committed_session_drain: bool,
    /// Fully committed session was already handed to the lane executor boundary.
    committed_session_drained: bool,
}

/// Lane-local block session that has enough certificates to execute.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CommittedLaneBlockSession {
    /// Proposal artifact that defines the lane-local block subject and committee.
    pub(crate) proposal: LaneBlockProposalV1,
    /// Prepare certificate for the proposal.
    pub(crate) prepare_qc: LaneBlockQcV1,
    /// Commit certificate for the proposal.
    pub(crate) commit_qc: LaneBlockQcV1,
}

/// Cached lane-local block that is ready for a local commit vote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LaneBlockCommitVoteRequest {
    /// Proposal artifact that defines the lane-local block subject and committee.
    pub(crate) proposal: LaneBlockProposalV1,
    /// Prepare certificate that unlocks the commit vote phase.
    pub(crate) prepare_qc: LaneBlockQcV1,
}

/// Result of inserting a lane-block artifact into a session cache.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LaneBlockSessionInsertOutcome {
    /// The cache state changed.
    Inserted,
    /// The artifact was already present with identical contents.
    Duplicate,
}

/// Failure while inserting a lane-block artifact into a session cache.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub(crate) enum LaneBlockSessionError {
    /// proposal failed stateless ingress validation
    #[error("lane block proposal is invalid: {0}")]
    InvalidProposal(LaneBlockProposalIngressError),
    /// vote failed stateless ingress validation
    #[error("lane block vote is invalid: {0}")]
    InvalidVote(LaneBlockVoteIngressError),
    /// QC failed stateless ingress validation
    #[error("lane block QC is invalid: {0}")]
    InvalidQc(LaneBlockQcIngressError),
    /// another proposal already owns the same lane slot
    #[error("conflicting lane block proposal for lane slot")]
    ConflictingProposal,
    /// executable entrypoint is already owned by another live lane block
    #[error("lane block proposal reuses an entrypoint owned by another live lane block")]
    EntrypointAlreadyClaimed,
    /// vote body does not match the cached proposal artifact
    #[error("lane block vote body does not match proposal")]
    VoteProposalMismatch,
    /// vote signer is not in the cached proposal validator set
    #[error("lane block vote signer is not in validator set")]
    VoteSignerNotInValidatorSet,
    /// autonomous payload evidence arrived before exact durable authorization
    #[error("lane payload availability evidence is not authorized for this session")]
    AvailabilityNotAuthorized,
    /// autonomous payload evidence differs from the exact authorized body
    #[error("lane payload availability evidence does not match authorized payload")]
    AvailabilityMismatch,
    /// commit evidence arrived before a valid prepare certificate
    #[error("lane block commit evidence arrived before prepare certificate")]
    CommitBeforePrepareQc,
    /// signer already submitted different vote bytes for the same proposal phase
    #[error("conflicting lane block vote for signer")]
    ConflictingVote,
    /// QC body or validator set does not match the cached proposal artifact
    #[error("lane block QC does not match proposal")]
    QcProposalMismatch,
    /// a different QC already exists for the same proposal phase
    #[error("conflicting lane block QC")]
    ConflictingQc,
}

/// Bounded in-memory cache for standalone lane-block consensus sessions.
///
/// The capacity bounds ordinary uncommitted session state. Sessions that
/// carry commit votes or a commit QC are protected from eviction because they
/// encode signer locks and safety evidence. Fully certified sessions remain
/// protected until the durable consumer boundary drains them, because dropping
/// certified lane blocks under queue backpressure can strand lane-local
/// progress.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LaneBlockSessionCache {
    capacity: usize,
    sessions: BTreeMap<LaneBlockSessionKey, LaneBlockSession>,
    slot_proposals: BTreeMap<LaneBlockSlotKey, Hash>,
    commit_vote_locks: BTreeMap<(LaneBlockCommitSlotKey, PeerId), Hash>,
    entrypoint_claims: BTreeMap<Hash, LaneBlockSessionKey>,
    order: VecDeque<LaneBlockSessionKey>,
}

impl LaneBlockSessionCache {
    /// Build a cache that stores at most `capacity.max(1)` unprotected sessions.
    #[must_use]
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            sessions: BTreeMap::new(),
            slot_proposals: BTreeMap::new(),
            commit_vote_locks: BTreeMap::new(),
            entrypoint_claims: BTreeMap::new(),
            order: VecDeque::new(),
        }
    }

    /// Number of cached sessions.
    pub(crate) fn len(&self) -> usize {
        self.sessions.len()
    }

    /// Return true when no sessions are cached.
    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.sessions.is_empty()
    }

    /// Get a cached session by key.
    #[cfg(test)]
    pub(crate) fn get(&self, key: &LaneBlockSessionKey) -> Option<&LaneBlockSession> {
        self.sessions.get(key)
    }

    /// Check whether a standalone lane-block proposal can be accepted without mutating the cache.
    #[cfg(test)]
    pub(crate) fn can_accept_proposal(
        &self,
        proposal: &LaneBlockProposalV1,
    ) -> Result<(), LaneBlockSessionError> {
        validate_lane_block_proposal(proposal).map_err(LaneBlockSessionError::InvalidProposal)?;
        let key = LaneBlockSessionKey::from_proposal(proposal);
        let slot_key = LaneBlockSlotKey::from_session_key(key);
        if let Some(existing_hash) = self.slot_proposals.get(&slot_key).copied()
            && existing_hash != key.proposal_hash
        {
            return Err(LaneBlockSessionError::ConflictingProposal);
        }
        if let Some(session) = self.sessions.get(&key)
            && session
                .proposal
                .as_ref()
                .is_some_and(|existing| !existing.same_consensus_identity(proposal))
        {
            return Err(LaneBlockSessionError::ConflictingProposal);
        }
        self.ensure_entrypoints_available(proposal, key)?;
        Ok(())
    }

    /// Check whether a standalone lane-block vote can be accepted without mutating the cache.
    #[cfg(test)]
    pub(crate) fn can_accept_vote(
        &self,
        vote: &LaneBlockVoteV1,
        _sender: Option<&PeerId>,
    ) -> Result<(), LaneBlockSessionError> {
        vote.validate_ingress_shape(vote.body.phase)
            .map_err(LaneBlockSessionError::InvalidVote)?;
        let phase = vote.body.phase;
        let key = LaneBlockSessionKey::from_vote_body(&vote.body);
        let Some(session) = self.sessions.get(&key) else {
            if vote.payload_availability_vote.is_some() {
                return Err(LaneBlockSessionError::AvailabilityNotAuthorized);
            }
            if phase == CertPhase::Commit {
                return Err(LaneBlockSessionError::CommitBeforePrepareQc);
            }
            vote.verify_signatures()
                .map_err(LaneBlockSessionError::InvalidVote)?;
            return Ok(());
        };
        validate_vote_matches_session(vote, session)?;
        vote.verify_signatures()
            .map_err(LaneBlockSessionError::InvalidVote)?;
        let votes = votes_for_phase(session, phase).ok_or(LaneBlockSessionError::InvalidVote(
            LaneBlockVoteIngressError::InvalidBody,
        ))?;
        if let Some(existing) = votes.get(&vote.signer)
            && existing != vote
        {
            return Err(LaneBlockSessionError::ConflictingVote);
        }
        self.validate_commit_vote_lock(vote)?;
        Ok(())
    }

    /// Return whether the exact proposal artifact is already cached.
    pub(crate) fn contains_proposal(&self, proposal: &LaneBlockProposalV1) -> bool {
        let key = LaneBlockSessionKey::from_proposal(proposal);
        self.sessions
            .get(&key)
            .and_then(|session| session.proposal.as_ref())
            == Some(proposal)
    }

    /// Return whether the proposal's consensus identity is cached, ignoring its
    /// advisory global-block recovery hint.
    #[cfg(test)]
    pub(crate) fn contains_proposal_identity(&self, proposal: &LaneBlockProposalV1) -> bool {
        let key = LaneBlockSessionKey::from_proposal(proposal);
        self.sessions
            .get(&key)
            .and_then(|session| session.proposal.as_ref())
            .is_some_and(|cached| cached.same_consensus_identity(proposal))
    }

    /// Return whether the exact vote artifact is already cached.
    #[cfg(test)]
    pub(crate) fn contains_vote(&self, vote: &LaneBlockVoteV1) -> bool {
        let key = LaneBlockSessionKey::from_vote_body(&vote.body);
        self.sessions
            .get(&key)
            .and_then(|session| votes_for_phase(session, vote.body.phase))
            .and_then(|votes| votes.get(&vote.signer))
            == Some(vote)
    }

    /// Return the proposal bound to an exact session key.
    pub(crate) fn proposal_for_key(
        &self,
        key: &LaneBlockSessionKey,
    ) -> Option<LaneBlockProposalV1> {
        self.sessions
            .get(key)
            .and_then(|session| session.proposal.clone())
    }

    /// Return whether an exact lane incarnation retains work that has not yet
    /// crossed the committed-session handoff boundary.
    pub(crate) fn has_undrained_work_for_lane(
        &self,
        lane_id: LaneId,
        dataspace_id: DataSpaceId,
        lane_incarnation: Hash,
    ) -> bool {
        self.sessions.iter().any(|(key, session)| {
            key.lane_id == lane_id
                && key.dataspace_id == dataspace_id
                && key.lane_incarnation == lane_incarnation
                && !session.committed_session_drained
        })
    }

    /// Authorize the exact autonomous payload body derived from durable bytes.
    ///
    /// Existing compatibility prepare votes/QCs are purged before the body is
    /// installed, preventing reordered unsigned votes from being reused after
    /// an autonomous payload arrives.
    pub(crate) fn authorize_payload_availability(
        &mut self,
        proposal: &LaneBlockProposalV1,
        body: LanePayloadAvailabilityBodyV1,
    ) -> Result<(), LaneBlockSessionError> {
        validate_availability_body_matches_proposal(&body, proposal)
            .map_err(|_| LaneBlockSessionError::AvailabilityMismatch)?;
        let key = LaneBlockSessionKey::from_proposal(proposal);
        let session = self
            .sessions
            .get_mut(&key)
            .ok_or(LaneBlockSessionError::AvailabilityNotAuthorized)?;
        if !session
            .proposal
            .as_ref()
            .is_some_and(|cached| cached.same_consensus_identity(proposal))
        {
            return Err(LaneBlockSessionError::AvailabilityMismatch);
        }
        if let Some(existing) = &session.payload_availability_body {
            return if existing == &body {
                Ok(())
            } else {
                Err(LaneBlockSessionError::AvailabilityMismatch)
            };
        }

        session.payload_availability_body = Some(body.clone());
        session.prepare_votes.retain(|_, vote| {
            vote.payload_availability_vote
                .as_ref()
                .is_some_and(|availability| availability.body == body)
        });
        let prepare_qc_matches = session
            .prepare_qc
            .as_ref()
            .and_then(|qc| qc.payload_availability_qc.as_ref())
            .is_some_and(|availability| availability.body == body);
        if !prepare_qc_matches {
            session.prepare_qc = None;
            session.commit_votes.clear();
            session.commit_qc = None;
            session.pending_commit_vote_request = false;
            session.commit_vote_request_drained = false;
            session.pending_committed_session_drain = false;
            session.committed_session_drained = false;
        }
        try_seal_phase_qc(session, CertPhase::Prepare);
        refresh_commit_vote_request_ready(session);
        refresh_committed_session_ready(session);
        Ok(())
    }

    /// Return the exact READY body previously authorized from durable payload
    /// bytes for this proposal.
    pub(crate) fn authorized_payload_availability_body_for(
        &self,
        proposal: &LaneBlockProposalV1,
    ) -> Option<LanePayloadAvailabilityBodyV1> {
        let key = LaneBlockSessionKey::from_proposal(proposal);
        self.sessions.get(&key).and_then(|session| {
            session
                .proposal
                .as_ref()
                .is_some_and(|cached| cached.same_consensus_identity(proposal))
                .then(|| session.payload_availability_body.clone())
                .flatten()
        })
    }

    /// Return whether this validator still needs to synthesize a prepare vote for a proposal.
    pub(crate) fn local_prepare_vote_needed_for(
        &self,
        proposal: &LaneBlockProposalV1,
        signer: &PeerId,
    ) -> bool {
        let key = LaneBlockSessionKey::from_proposal(proposal);
        self.sessions.get(&key).is_some_and(|session| {
            session.proposal.as_ref() == Some(proposal)
                && session.prepare_qc.is_none()
                && !session.prepare_votes.contains_key(signer)
                && proposal.descriptor.validator_set.contains(signer)
        })
    }

    /// Return cached proposals that still need this validator's prepare vote.
    pub(crate) fn local_prepare_vote_proposals_for(
        &self,
        signer: &PeerId,
    ) -> Vec<LaneBlockProposalV1> {
        self.sessions
            .values()
            .filter_map(|session| {
                let proposal = session.proposal.as_ref()?;
                if session.prepare_qc.is_some()
                    || session.prepare_votes.contains_key(signer)
                    || !proposal.descriptor.validator_set.contains(signer)
                {
                    return None;
                }
                Some(proposal.clone())
            })
            .collect()
    }

    /// Return cached prepared sessions that still need this validator's commit vote.
    pub(crate) fn local_commit_vote_requests_for(
        &self,
        signer: &PeerId,
    ) -> Vec<LaneBlockCommitVoteRequest> {
        self.sessions
            .values()
            .filter_map(|session| {
                let proposal = session.proposal.as_ref()?;
                let prepare_qc = session.prepare_qc.as_ref()?;
                if session.commit_qc.is_some()
                    || session.commit_votes.contains_key(signer)
                    || !proposal.descriptor.validator_set.contains(signer)
                {
                    return None;
                }
                Some(LaneBlockCommitVoteRequest {
                    proposal: proposal.clone(),
                    prepare_qc: prepare_qc.clone(),
                })
            })
            .collect()
    }

    /// Return cached proposals that may still need committee fanout.
    pub(crate) fn proposals_without_commit_qc(&self) -> Vec<LaneBlockProposalV1> {
        self.sessions
            .values()
            .filter_map(|session| {
                if session.commit_qc.is_some() || session.committed_session_drained {
                    return None;
                }
                session.proposal.clone()
            })
            .collect()
    }

    /// Return this validator's cached votes and matching proposals that may still need fanout.
    pub(crate) fn local_vote_rebroadcast_artifacts_for(
        &self,
        signer: &PeerId,
    ) -> Vec<(LaneBlockProposalV1, LaneBlockVoteV1)> {
        self.sessions
            .values()
            .flat_map(|session| {
                let Some(proposal) = session.proposal.as_ref() else {
                    return Vec::new();
                };
                if !proposal.descriptor.validator_set.contains(signer) {
                    return Vec::new();
                }
                let mut votes = Vec::with_capacity(2);
                if session.prepare_qc.is_none()
                    && let Some(vote) = session.prepare_votes.get(signer)
                {
                    votes.push((proposal.clone(), vote.clone()));
                }
                if session.commit_qc.is_none()
                    && let Some(vote) = session.commit_votes.get(signer)
                {
                    votes.push((proposal.clone(), vote.clone()));
                }
                votes
            })
            .collect()
    }

    /// Return cached QCs that may still need committee fanout.
    pub(crate) fn qcs_for_incomplete_sessions(&self) -> Vec<LaneBlockQcV1> {
        self.sessions
            .values()
            .flat_map(|session| {
                if session.committed_session_drained {
                    return Vec::new();
                }
                let mut qcs = Vec::with_capacity(2);
                if let Some(qc) = session.prepare_qc.clone() {
                    qcs.push(qc);
                }
                if let Some(qc) = session.commit_qc.clone() {
                    qcs.push(qc);
                }
                qcs
            })
            .collect()
    }

    /// Drain QCs sealed locally from cached votes and mark them as handed to transport.
    pub(crate) fn drain_newly_sealed_qcs(&mut self) -> Vec<LaneBlockQcV1> {
        let mut sealed = Vec::new();
        for session in self.sessions.values_mut() {
            if session.pending_prepare_qc_broadcast {
                if let Some(qc) = session.prepare_qc.clone() {
                    sealed.push(qc);
                }
                session.pending_prepare_qc_broadcast = false;
            }
            if session.pending_commit_qc_broadcast {
                if let Some(qc) = session.commit_qc.clone() {
                    sealed.push(qc);
                }
                session.pending_commit_qc_broadcast = false;
            }
        }
        sealed
    }

    /// Drain sessions that have a proposal and prepare QC and still need the
    /// supplied validator's local commit vote.
    #[cfg(test)]
    pub(crate) fn drain_commit_vote_requests_for(
        &mut self,
        signer: &PeerId,
    ) -> Vec<LaneBlockCommitVoteRequest> {
        let mut requests = Vec::new();
        for session in self.sessions.values_mut() {
            if !session.pending_commit_vote_request {
                continue;
            }
            session.pending_commit_vote_request = false;
            session.commit_vote_request_drained = true;
            let (Some(proposal), Some(prepare_qc)) =
                (session.proposal.clone(), session.prepare_qc.clone())
            else {
                continue;
            };
            if session.commit_qc.is_some()
                || session.commit_votes.contains_key(signer)
                || !proposal.descriptor.validator_set.contains(signer)
            {
                continue;
            }
            requests.push(LaneBlockCommitVoteRequest {
                proposal,
                prepare_qc,
            });
        }
        requests
    }

    /// Drain up to `limit` sessions whose proposal, prepare QC, and commit QC are all cached.
    ///
    /// This is intentionally separate from [`Self::drain_newly_sealed_qcs`]:
    /// inbound QCs are not transport work, but they can still make a session
    /// executable once the matching proposal and opposite phase QC are present.
    pub(crate) fn drain_committed_sessions_up_to(
        &mut self,
        limit: usize,
    ) -> Vec<CommittedLaneBlockSession> {
        if limit == 0 {
            return Vec::new();
        }
        let mut committed = Vec::new();
        for session in self.sessions.values_mut() {
            if committed.len() >= limit {
                break;
            }
            if !session.pending_committed_session_drain {
                continue;
            }
            session.pending_committed_session_drain = false;
            let (Some(proposal), Some(prepare_qc), Some(commit_qc)) = (
                session.proposal.clone(),
                session.prepare_qc.clone(),
                session.commit_qc.clone(),
            ) else {
                continue;
            };
            session.committed_session_drained = true;
            committed.push(CommittedLaneBlockSession {
                proposal,
                prepare_qc,
                commit_qc,
            });
        }
        // The returned committed bundle now owns executor replay evidence. Retire
        // drained cache entries back under the ordinary capacity bound while the
        // independent signer commit locks continue to enforce equivocation safety.
        self.evict();
        committed
    }

    /// Drain all sessions whose proposal, prepare QC, and commit QC are all cached.
    #[cfg(test)]
    pub(crate) fn drain_committed_sessions(&mut self) -> Vec<CommittedLaneBlockSession> {
        self.drain_committed_sessions_up_to(usize::MAX)
    }

    /// Remove cached sessions whose lane/dataspace/height no longer belongs to the active topology.
    #[cfg(test)]
    pub(crate) fn retain_sessions_for_admissible_lanes(
        &mut self,
        admissible_lane: impl Fn(LaneId, DataSpaceId, Hash, u64, u64) -> bool,
    ) -> usize {
        let before = self.sessions.len();
        self.sessions.retain(|key, session| {
            let proposal_height = session_proposal_height(session).unwrap_or(key.lane_block_height);
            admissible_lane(
                key.lane_id,
                key.dataspace_id,
                key.lane_incarnation,
                key.lane_block_height,
                proposal_height,
            )
        });
        self.rebuild_indices_after_session_retain();
        before.saturating_sub(self.sessions.len())
    }

    /// Retire speculative sessions tied only to a superseded global carrier.
    ///
    /// PrepareQCs, Commit votes, and CommitQCs remain protected: a quorum-certified
    /// conflicting lane identity must still be presented to locked-body binding so
    /// it can fail closed. Uncertified proposal/Prepare state may be reconstructed
    /// from the exact replacement global body and must not occupy capacity or drive
    /// retransmission for the losing carrier.
    pub(crate) fn retire_uncommitted_global_anchor(
        &mut self,
        global_block_hash: HashOf<BlockHeader>,
    ) -> usize {
        let before = self.sessions.len();
        self.sessions.retain(|_, session| {
            let tied_to_anchor = session.proposal.as_ref().is_some_and(|proposal| {
                proposal
                    .payload_block_hint
                    .is_some_and(|hint| hint.proposal_block_hash == global_block_hash)
            });
            !tied_to_anchor
                || session_is_eviction_protected(session)
                || session_has_quorum_certificate(session)
        });
        self.rebuild_indices_after_session_retain();
        before.saturating_sub(self.sessions.len())
    }

    /// Retire every speculative session not tied to the installed global carrier.
    ///
    /// PrepareQCs, Commit votes, and CommitQCs remain protected. This first-lock
    /// sweep prevents uncertified carriers learned before any global lock from
    /// consuming bounded cache capacity forever without hiding a certified
    /// conflict from exact locked-body validation.
    pub(crate) fn retire_uncommitted_global_anchors_except(
        &mut self,
        retained_global_block_hash: HashOf<BlockHeader>,
    ) -> usize {
        let before = self.sessions.len();
        self.sessions.retain(|_, session| {
            let losing_anchor = session.proposal.as_ref().is_some_and(|proposal| {
                proposal
                    .payload_block_hint
                    .is_some_and(|hint| hint.proposal_block_hash != retained_global_block_hash)
            });
            !losing_anchor
                || session_is_eviction_protected(session)
                || session_has_quorum_certificate(session)
        });
        self.rebuild_indices_after_session_retain();
        before.saturating_sub(self.sessions.len())
    }

    /// Retain only exact, canonical, unfinalized evidence across a global-height rollover.
    ///
    /// `canonical_proposal` resolves the one Kura-anchored proposal for a lane-local
    /// slot. Advisory payload hints are normalized to that exact proposal while the
    /// consensus identity, votes, QCs, locally sealed broadcast state, and signer
    /// commit locks are preserved. Orphan or losing speculative evidence is pruned.
    /// A quorum-certified identity that conflicts with the canonical proposal fails
    /// before any cache mutation.
    ///
    /// # Errors
    ///
    /// Returns [`LaneBlockSessionError::ConflictingProposal`] if retained quorum
    /// evidence certifies a different identity for a canonical lane-local slot.
    #[cfg(test)]
    pub(crate) fn retain_canonical_rollover_evidence(
        &mut self,
        capacity: usize,
        canonical_proposal: impl Fn(LaneId, u64) -> Option<LaneBlockProposalV1>,
        active_slot: impl Fn(LaneId, DataSpaceId, Hash, u64) -> bool,
        unfinalized_slot: impl Fn(LaneId, DataSpaceId, Hash, u64) -> bool,
    ) -> Result<usize, LaneBlockSessionError> {
        let before = self
            .sessions
            .len()
            .saturating_add(self.commit_vote_locks.len());
        let mut next = self.clone();
        next.capacity = capacity.max(1);

        let canonical_slots = self
            .sessions
            .keys()
            .map(|key| (key.lane_id, key.lane_block_height))
            .chain(
                self.commit_vote_locks
                    .keys()
                    .map(|(slot, _)| (slot.lane_id, slot.lane_block_height)),
            )
            .collect::<BTreeSet<_>>();
        let canonical_proposals = canonical_slots
            .into_iter()
            .map(|(lane_id, lane_block_height)| {
                (
                    (lane_id, lane_block_height),
                    canonical_proposal(lane_id, lane_block_height),
                )
            })
            .collect::<BTreeMap<_, _>>();
        let evidence_slots = self
            .sessions
            .keys()
            .map(|key| {
                (
                    key.lane_id,
                    key.dataspace_id,
                    key.lane_incarnation,
                    key.lane_block_height,
                )
            })
            .chain(self.commit_vote_locks.keys().map(|(slot, _)| {
                (
                    slot.lane_id,
                    slot.dataspace_id,
                    slot.lane_incarnation,
                    slot.lane_block_height,
                )
            }))
            .collect::<BTreeSet<_>>();
        let active_slots = evidence_slots
            .iter()
            .copied()
            .map(
                |slot @ (lane_id, dataspace_id, lane_incarnation, lane_block_height)| {
                    (
                        slot,
                        active_slot(lane_id, dataspace_id, lane_incarnation, lane_block_height),
                    )
                },
            )
            .collect::<BTreeMap<_, _>>();
        let unfinalized_slots = evidence_slots
            .into_iter()
            .map(
                |slot @ (lane_id, dataspace_id, lane_incarnation, lane_block_height)| {
                    (
                        slot,
                        unfinalized_slot(
                            lane_id,
                            dataspace_id,
                            lane_incarnation,
                            lane_block_height,
                        ),
                    )
                },
            )
            .collect::<BTreeMap<_, _>>();

        // A committed session may already have left the replay map while its
        // independent signer locks remain. Reconstruct enough of that durable
        // safety evidence to reject a conflicting canonical identity before
        // pruning, normalizing, or publishing any cache state. Counting only
        // signers in the canonical committee prevents stale or foreign-route
        // locks from manufacturing a conflict for this slot.
        let mut conflicting_lock_quorums =
            BTreeMap::<(LaneBlockCommitSlotKey, Hash), BTreeSet<PeerId>>::new();
        for ((slot, signer), locked_proposal_hash) in &self.commit_vote_locks {
            let evidence_slot = (
                slot.lane_id,
                slot.dataspace_id,
                slot.lane_incarnation,
                slot.lane_block_height,
            );
            if active_slots.get(&evidence_slot) != Some(&true) {
                continue;
            }
            let Some(canonical) = canonical_proposals
                .get(&(slot.lane_id, slot.lane_block_height))
                .and_then(Option::as_ref)
            else {
                continue;
            };
            let descriptor = &canonical.descriptor;
            if descriptor.lane_id != slot.lane_id
                || descriptor.dataspace_id != slot.dataspace_id
                || descriptor.lane_incarnation != slot.lane_incarnation
                || descriptor.lane_block_height != slot.lane_block_height
                || canonical.proposal_hash == *locked_proposal_hash
                || descriptor.validator_set.binary_search(signer).is_err()
            {
                continue;
            }
            conflicting_lock_quorums
                .entry((*slot, *locked_proposal_hash))
                .or_default()
                .insert(signer.clone());
        }
        if conflicting_lock_quorums.iter().any(|((slot, _), signers)| {
            canonical_proposals
                .get(&(slot.lane_id, slot.lane_block_height))
                .and_then(Option::as_ref)
                .is_some_and(|canonical| {
                    usize::try_from(canonical.descriptor.min_quorum)
                        .is_ok_and(|quorum| signers.len() >= quorum)
                })
        }) {
            return Err(LaneBlockSessionError::ConflictingProposal);
        }

        let mut retained_sessions = BTreeMap::new();
        for (key, session) in &self.sessions {
            let evidence_slot = (
                key.lane_id,
                key.dataspace_id,
                key.lane_incarnation,
                key.lane_block_height,
            );
            if active_slots.get(&evidence_slot) != Some(&true) {
                continue;
            }
            let Some(canonical) = canonical_proposals
                .get(&(key.lane_id, key.lane_block_height))
                .and_then(Option::as_ref)
            else {
                continue;
            };

            let canonical_key = LaneBlockSessionKey::from_proposal(canonical);
            let proposal_conflicts = session
                .proposal
                .as_ref()
                .is_some_and(|proposal| !proposal.same_consensus_identity(canonical));
            let certified_body_conflicts = session
                .prepare_qc
                .as_ref()
                .is_some_and(|qc| validate_qc_matches_proposal(qc, canonical).is_err())
                || session
                    .commit_qc
                    .as_ref()
                    .is_some_and(|qc| validate_qc_matches_proposal(qc, canonical).is_err());
            if session_has_quorum_certificate(session)
                && (canonical_key != *key || proposal_conflicts || certified_body_conflicts)
            {
                return Err(LaneBlockSessionError::ConflictingProposal);
            }
            if unfinalized_slots.get(&evidence_slot) != Some(&true) {
                continue;
            }
            if canonical_key != *key || proposal_conflicts {
                continue;
            }

            let mut exact = session.clone();
            reconcile_session_with_proposal(&mut exact, canonical);
            exact.proposal = Some(canonical.clone());
            try_seal_session_qcs(&mut exact);
            refresh_commit_vote_request_ready(&mut exact);
            refresh_committed_session_ready(&mut exact);
            retained_sessions.insert(*key, exact);
        }
        next.sessions = retained_sessions;
        next.slot_proposals = next
            .sessions
            .iter()
            .filter_map(|(key, session)| {
                session
                    .proposal
                    .as_ref()
                    .map(|_| (LaneBlockSlotKey::from_session_key(*key), key.proposal_hash))
            })
            .collect();
        let retained_keys = next.sessions.keys().copied().collect::<BTreeSet<_>>();
        next.order.retain(|key| retained_keys.contains(key));
        next.rebuild_entrypoint_claims();

        next.commit_vote_locks.retain(|(slot, _), proposal_hash| {
            canonical_proposals
                .get(&(slot.lane_id, slot.lane_block_height))
                .and_then(Option::as_ref)
                .is_some_and(|canonical| {
                    let descriptor = &canonical.descriptor;
                    let evidence_slot = (
                        slot.lane_id,
                        slot.dataspace_id,
                        slot.lane_incarnation,
                        slot.lane_block_height,
                    );
                    descriptor.lane_id == slot.lane_id
                        && descriptor.dataspace_id == slot.dataspace_id
                        && descriptor.lane_incarnation == slot.lane_incarnation
                        && descriptor.lane_block_height == slot.lane_block_height
                        && canonical.proposal_hash == *proposal_hash
                        && active_slots.get(&evidence_slot) == Some(&true)
                        && unfinalized_slots.get(&evidence_slot) == Some(&true)
                })
        });
        next.evict();

        let after = next
            .sessions
            .len()
            .saturating_add(next.commit_vote_locks.len());
        *self = next;
        Ok(before.saturating_sub(after))
    }

    /// Retire signer commit locks only after an external durable-finality predicate.
    ///
    /// Session pruning and capacity eviction intentionally never call this method:
    /// locks must outlive transient replay state. The actor supplies an applied or
    /// snapshot-anchored Kura boundary (or an explicit lane reset watermark).
    #[cfg(test)]
    pub(crate) fn prune_commit_vote_locks_for_finalized_slots(
        &mut self,
        finalized: impl Fn(LaneId, DataSpaceId, Hash, u64) -> bool,
    ) -> usize {
        let before = self.commit_vote_locks.len();
        self.commit_vote_locks.retain(|(slot, _), _| {
            !finalized(
                slot.lane_id,
                slot.dataspace_id,
                slot.lane_incarnation,
                slot.lane_block_height,
            )
        });
        before.saturating_sub(self.commit_vote_locks.len())
    }

    /// Retire signer locks whose exact lane incarnation is no longer active.
    #[cfg(test)]
    pub(crate) fn prune_commit_vote_locks_for_inactive_incarnations(
        &mut self,
        active: impl Fn(LaneId, DataSpaceId, Hash) -> bool,
    ) -> usize {
        let before = self.commit_vote_locks.len();
        self.commit_vote_locks
            .retain(|(slot, _), _| active(slot.lane_id, slot.dataspace_id, slot.lane_incarnation));
        before.saturating_sub(self.commit_vote_locks.len())
    }

    /// Atomically retire replay sessions and signer locks at a durable slot boundary.
    #[cfg(test)]
    pub(crate) fn prune_sessions_and_commit_vote_locks_for_finalized_slots(
        &mut self,
        finalized: impl Fn(LaneId, DataSpaceId, Hash, u64) -> bool,
    ) -> usize {
        let sessions_before = self.sessions.len();
        self.sessions.retain(|key, _| {
            !finalized(
                key.lane_id,
                key.dataspace_id,
                key.lane_incarnation,
                key.lane_block_height,
            )
        });
        self.rebuild_indices_after_session_retain();
        let sessions_pruned = sessions_before.saturating_sub(self.sessions.len());
        sessions_pruned.saturating_add(self.prune_commit_vote_locks_for_finalized_slots(finalized))
    }

    /// Snapshot unique slots currently retaining signer commit locks.
    #[cfg(test)]
    pub(crate) fn commit_vote_lock_slots(&self) -> BTreeSet<(LaneId, DataSpaceId, Hash, u64)> {
        self.commit_vote_locks
            .keys()
            .map(|(slot, _)| {
                (
                    slot.lane_id,
                    slot.dataspace_id,
                    slot.lane_incarnation,
                    slot.lane_block_height,
                )
            })
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn commit_vote_lock_len(&self) -> usize {
        self.commit_vote_locks.len()
    }

    /// Remove prepared sibling sessions once the exact canonical lane proposal is known.
    ///
    /// Undrained sessions carrying commit votes or a commit QC are retained as safety evidence.
    /// Honest nodes do not create that evidence for noncanonical siblings, while retaining it
    /// prevents canonical discovery from concealing a conflicting commit lock or certificate.
    #[cfg(test)]
    pub(crate) fn prune_uncommitted_sessions_conflicting_with_canonical_proposal(
        &mut self,
        canonical: &LaneBlockProposalV1,
    ) -> usize {
        let canonical_key = LaneBlockSessionKey::from_proposal(canonical);
        let before = self.sessions.len();
        self.sessions.retain(|key, session| {
            let conflicts_with_canonical_height = key.lane_id == canonical_key.lane_id
                && key.dataspace_id == canonical_key.dataspace_id
                && key.lane_incarnation == canonical_key.lane_incarnation
                && key.lane_block_height == canonical_key.lane_block_height
                && key.proposal_hash != canonical_key.proposal_hash;
            !conflicts_with_canonical_height || session_has_live_commit_evidence(session)
        });
        self.rebuild_indices_after_session_retain();
        before.saturating_sub(self.sessions.len())
    }

    /// Remove prepare-only sessions from superseded global views.
    ///
    /// The compatibility lane scheduler currently binds `lane_block_view` to the
    /// global proposal view. If lane views become independently scheduled, this
    /// global-view pruning coupling must be removed. Exact canonical sessions and
    /// every undrained session carrying commit evidence are protected; signer
    /// commit locks deliberately outlive the removed replay state.
    #[cfg(test)]
    pub(crate) fn prune_uncommitted_sessions_below_proposal_view(
        &mut self,
        proposal_height: u64,
        min_view: u64,
        canonical_sessions: &BTreeSet<LaneBlockSessionKey>,
    ) -> usize {
        let before = self.sessions.len();
        self.sessions.retain(|key, session| {
            let stale = session_proposal_height(session) == Some(proposal_height)
                && key.lane_block_view < min_view;
            !stale || canonical_sessions.contains(key) || session_has_live_commit_evidence(session)
        });
        self.rebuild_indices_after_session_retain();
        before.saturating_sub(self.sessions.len())
    }

    /// Bound prepare-only sibling replay state within a historical route context.
    ///
    /// Grouping includes global proposal height because committee/route authority
    /// can differ between heights. Canonical sessions and undrained commit
    /// evidence are exempt from the bound; among the remaining siblings the
    /// newest views win, with proposal hash providing deterministic tie-breaking.
    #[cfg(test)]
    pub(crate) fn prune_excess_speculative_siblings(
        &mut self,
        retained_per_group: usize,
        canonical_sessions: &BTreeSet<LaneBlockSessionKey>,
    ) -> usize {
        let retained_per_group = retained_per_group.max(1);
        let mut groups: BTreeMap<(u64, LaneId, DataSpaceId, u64), Vec<LaneBlockSessionKey>> =
            BTreeMap::new();
        for (key, session) in &self.sessions {
            if canonical_sessions.contains(key) || session_has_live_commit_evidence(session) {
                continue;
            }
            let Some(proposal_height) = session_proposal_height(session) else {
                // Valid proposals/votes/QCs all carry proposal height. Preserve an
                // unclassifiable session rather than applying an unsafe bound.
                continue;
            };
            groups
                .entry((
                    proposal_height,
                    key.lane_id,
                    key.dataspace_id,
                    key.lane_block_height,
                ))
                .or_default()
                .push(*key);
        }

        let mut remove = BTreeSet::new();
        for siblings in groups.values_mut() {
            siblings.sort_by_key(|key| (key.lane_block_view, key.proposal_hash));
            let excess = siblings.len().saturating_sub(retained_per_group);
            remove.extend(siblings.iter().take(excess).copied());
        }
        if remove.is_empty() {
            return 0;
        }

        let before = self.sessions.len();
        self.sessions.retain(|key, _| !remove.contains(key));
        self.rebuild_indices_after_session_retain();
        before.saturating_sub(self.sessions.len())
    }

    fn rebuild_indices_after_session_retain(&mut self) {
        let retained_slot_proposals = self
            .sessions
            .keys()
            .map(|key| {
                (
                    LaneBlockSlotKey {
                        lane_id: key.lane_id,
                        dataspace_id: key.dataspace_id,
                        lane_incarnation: key.lane_incarnation,
                        lane_block_height: key.lane_block_height,
                        lane_block_view: key.lane_block_view,
                    },
                    key.proposal_hash,
                )
            })
            .collect::<BTreeSet<_>>();
        self.slot_proposals
            .retain(|key, proposal_hash| retained_slot_proposals.contains(&(*key, *proposal_hash)));
        let retained_keys = self.sessions.keys().copied().collect::<BTreeSet<_>>();
        self.order.retain(|key| retained_keys.contains(key));
        self.rebuild_entrypoint_claims();
    }

    /// Return lanes with committed lane-block sessions that have not yet drained to execution.
    #[cfg(test)]
    pub(crate) fn pending_lane_ids_for_admissible_lanes(
        &self,
        admissible_lane: impl Fn(LaneId, DataSpaceId, Hash, u64, u64) -> bool,
    ) -> BTreeSet<LaneId> {
        self.sessions
            .iter()
            .filter_map(|(key, session)| {
                session.proposal.as_ref()?;
                if session.commit_qc.is_none() || session.committed_session_drained {
                    return None;
                }
                let proposal_height =
                    session_proposal_height(session).unwrap_or(key.lane_block_height);
                admissible_lane(
                    key.lane_id,
                    key.dataspace_id,
                    key.lane_incarnation,
                    key.lane_block_height,
                    proposal_height,
                )
                .then_some(key.lane_id)
            })
            .collect()
    }

    /// Return lanes with non-drained lane-block consensus evidence.
    ///
    /// The predicate receives whether the matching session has any vote or QC
    /// evidence so proposal planning can distinguish proposal-only artifacts
    /// from committee-certified in-flight work. Drained committed sessions are
    /// excluded because the committed lane-block queue owns application
    /// ordering after that point.
    #[cfg(test)]
    pub(crate) fn inflight_lane_ids_for_admissible_lanes(
        &self,
        admissible_lane: impl Fn(LaneId, DataSpaceId, Hash, u64, u64, bool) -> bool,
    ) -> BTreeSet<LaneId> {
        self.sessions
            .iter()
            .filter_map(|(key, session)| {
                if session.committed_session_drained {
                    return None;
                }
                let has_consensus_evidence = session_has_consensus_evidence(session);
                if session.proposal.is_none() && !has_consensus_evidence {
                    return None;
                }
                let proposal_height =
                    session_proposal_height(session).unwrap_or(key.lane_block_height);
                admissible_lane(
                    key.lane_id,
                    key.dataspace_id,
                    key.lane_incarnation,
                    key.lane_block_height,
                    proposal_height,
                    has_consensus_evidence,
                )
                .then_some(key.lane_id)
            })
            .collect()
    }

    /// Insert a standalone lane-block proposal artifact.
    ///
    /// If votes or QCs for the same proposal hash arrived first, they are
    /// reconciled against the proposal. Orphan artifacts that do not match the
    /// now-known proposal are discarded instead of blocking the valid proposal.
    pub(crate) fn insert_proposal(
        &mut self,
        proposal: LaneBlockProposalV1,
    ) -> Result<LaneBlockSessionInsertOutcome, LaneBlockSessionError> {
        validate_lane_block_proposal(&proposal).map_err(LaneBlockSessionError::InvalidProposal)?;
        let key = LaneBlockSessionKey::from_proposal(&proposal);
        let slot_key = LaneBlockSlotKey::from_session_key(key);
        if let Some(existing_hash) = self.slot_proposals.get(&slot_key).copied()
            && existing_hash != key.proposal_hash
        {
            return Err(LaneBlockSessionError::ConflictingProposal);
        }
        self.ensure_entrypoints_available(&proposal, key)?;

        self.touch(key);
        let session = self.sessions.entry(key).or_default();
        if let Some(existing) = &mut session.proposal {
            if existing == &proposal {
                return Ok(LaneBlockSessionInsertOutcome::Duplicate);
            }
            if existing.same_consensus_identity(&proposal) {
                if existing.payload_block_hint.is_none() && proposal.payload_block_hint.is_some() {
                    existing.payload_block_hint = proposal.payload_block_hint;
                    try_seal_session_qcs(session);
                    refresh_commit_vote_request_ready(session);
                    refresh_committed_session_ready(session);
                    self.evict();
                    return Ok(LaneBlockSessionInsertOutcome::Inserted);
                }
                return Ok(LaneBlockSessionInsertOutcome::Duplicate);
            }
            return Err(LaneBlockSessionError::ConflictingProposal);
        }
        reconcile_session_with_proposal(session, &proposal);
        session.proposal = Some(proposal);
        try_seal_session_qcs(session);
        refresh_commit_vote_request_ready(session);
        refresh_committed_session_ready(session);
        self.slot_proposals.insert(slot_key, key.proposal_hash);
        for entrypoint_hash in &session
            .proposal
            .as_ref()
            .expect("proposal was installed before entrypoint claims")
            .descriptor
            .accepted_transaction_hashes
        {
            self.entrypoint_claims
                .entry(*entrypoint_hash)
                .or_insert(key);
        }
        self.evict();
        Ok(LaneBlockSessionInsertOutcome::Inserted)
    }

    /// Insert a proposal reconstructed from durable lane-block artifacts.
    ///
    /// Durable Kura artifacts prove the proposal payload already reached a
    /// canonical block. Recovery may therefore replace a conflicting in-memory
    /// proposal shell or individually voted proposal for the same lane slot.
    /// A verified quorum certificate remains protected because it proves the
    /// committee already certified that conflicting identity.
    pub(crate) fn insert_recovered_proposal_replacing_uncommitted_conflict(
        &mut self,
        proposal: LaneBlockProposalV1,
    ) -> Result<LaneBlockSessionInsertOutcome, LaneBlockSessionError> {
        self.insert_trusted_proposal_replacing_uncommitted_conflict(proposal)
    }

    /// Replace losing local proposal work before the global body is locked.
    ///
    /// This has the same quorum-preserving conflict rule as durable recovery,
    /// but is a separate call site so untrusted network ingress cannot invoke
    /// replacement semantics. A changed global-block hint is normalized even
    /// when the lane consensus identity is unchanged because hints are advisory
    /// and are not signed by lane Prepare/Commit votes.
    pub(crate) fn insert_replanned_proposal_replacing_uncommitted_conflict(
        &mut self,
        proposal: LaneBlockProposalV1,
    ) -> Result<LaneBlockSessionInsertOutcome, LaneBlockSessionError> {
        self.insert_trusted_proposal_replacing_uncommitted_conflict(proposal)
    }

    fn insert_trusted_proposal_replacing_uncommitted_conflict(
        &mut self,
        proposal: LaneBlockProposalV1,
    ) -> Result<LaneBlockSessionInsertOutcome, LaneBlockSessionError> {
        validate_lane_block_proposal(&proposal).map_err(LaneBlockSessionError::InvalidProposal)?;
        let key = LaneBlockSessionKey::from_proposal(&proposal);
        let slot_key = LaneBlockSlotKey::from_session_key(key);

        if let Some(existing) = self
            .sessions
            .get(&key)
            .and_then(|session| session.proposal.as_ref())
            .filter(|existing| existing.same_consensus_identity(&proposal))
        {
            if existing == &proposal {
                return Ok(LaneBlockSessionInsertOutcome::Duplicate);
            }
            self.sessions
                .get_mut(&key)
                .expect("trusted proposal session was just observed")
                .proposal = Some(proposal);
            self.touch(key);
            self.evict();
            return Ok(LaneBlockSessionInsertOutcome::Inserted);
        }

        if let Some(existing_hash) = self.slot_proposals.get(&slot_key).copied()
            && existing_hash != key.proposal_hash
        {
            let existing_key = LaneBlockSessionKey {
                lane_id: key.lane_id,
                dataspace_id: key.dataspace_id,
                lane_incarnation: key.lane_incarnation,
                lane_block_height: key.lane_block_height,
                lane_block_view: key.lane_block_view,
                proposal_hash: existing_hash,
            };
            if let Some(existing_session) = self.sessions.get(&existing_key)
                && session_has_quorum_certificate(existing_session)
            {
                return Err(LaneBlockSessionError::ConflictingProposal);
            }
            self.remove_slot_conflict(slot_key, existing_hash);
        }

        self.insert_proposal(proposal)
    }

    /// Insert a standalone lane-block vote.
    pub(crate) fn insert_vote(
        &mut self,
        vote: LaneBlockVoteV1,
        _sender: Option<&PeerId>,
    ) -> Result<LaneBlockSessionInsertOutcome, LaneBlockSessionError> {
        vote.validate_ingress_shape(vote.body.phase)
            .map_err(LaneBlockSessionError::InvalidVote)?;
        let phase = vote.body.phase;
        let key = LaneBlockSessionKey::from_vote_body(&vote.body);

        if let Some(session) = self.sessions.get(&key) {
            validate_vote_matches_session(&vote, session)?;
        } else {
            if vote.payload_availability_vote.is_some() {
                return Err(LaneBlockSessionError::AvailabilityNotAuthorized);
            }
            if phase == CertPhase::Commit {
                return Err(LaneBlockSessionError::CommitBeforePrepareQc);
            }
        }
        vote.verify_signatures()
            .map_err(LaneBlockSessionError::InvalidVote)?;
        if let Some(session) = self.sessions.get(&key) {
            let votes = votes_for_phase(session, phase).ok_or(
                LaneBlockSessionError::InvalidVote(LaneBlockVoteIngressError::InvalidBody),
            )?;
            if let Some(existing) = votes.get(&vote.signer) {
                if existing == &vote {
                    return Ok(LaneBlockSessionInsertOutcome::Duplicate);
                }
                return Err(LaneBlockSessionError::ConflictingVote);
            }
        }
        self.validate_commit_vote_lock(&vote)?;

        self.touch(key);
        {
            let session = self.sessions.entry(key).or_default();
            let votes = votes_for_phase_mut(session, phase).ok_or(
                LaneBlockSessionError::InvalidVote(LaneBlockVoteIngressError::InvalidBody),
            )?;
            votes.insert(vote.signer.clone(), vote.clone());
            try_seal_phase_qc(session, phase);
            refresh_commit_vote_request_ready(session);
            refresh_committed_session_ready(session);
        }
        self.record_commit_vote_lock(&vote);
        self.evict();
        Ok(LaneBlockSessionInsertOutcome::Inserted)
    }

    /// Insert a standalone lane-block QC without aggregate verification.
    #[cfg(test)]
    pub(crate) fn insert_qc(
        &mut self,
        qc: LaneBlockQcV1,
    ) -> Result<LaneBlockSessionInsertOutcome, LaneBlockSessionError> {
        self.validate_qc_session_preconditions(&qc)?;
        validate_lane_block_qc(&qc).map_err(LaneBlockSessionError::InvalidQc)?;
        self.insert_validated_qc(qc)
    }

    /// Insert a standalone lane-block QC after verifying its aggregate
    /// signature against the provided proof-of-possession material.
    pub(crate) fn insert_qc_with_pops(
        &mut self,
        qc: LaneBlockQcV1,
        pops: &BTreeMap<PublicKey, Vec<u8>>,
    ) -> Result<LaneBlockSessionInsertOutcome, LaneBlockSessionError> {
        self.validate_qc_session_preconditions(&qc)?;
        validate_lane_block_qc_aggregate(&qc, pops).map_err(LaneBlockSessionError::InvalidQc)?;
        self.insert_validated_qc(qc)
    }

    fn validate_qc_session_preconditions(
        &self,
        qc: &LaneBlockQcV1,
    ) -> Result<(), LaneBlockSessionError> {
        let key = LaneBlockSessionKey::from_vote_body(&qc.body);
        if let Some(session) = self.sessions.get(&key) {
            validate_qc_matches_session(qc, session)
        } else if qc.payload_availability_qc.is_some() {
            Err(LaneBlockSessionError::AvailabilityNotAuthorized)
        } else if qc.body.phase == CertPhase::Commit {
            Err(LaneBlockSessionError::CommitBeforePrepareQc)
        } else {
            Ok(())
        }
    }

    fn insert_validated_qc(
        &mut self,
        qc: LaneBlockQcV1,
    ) -> Result<LaneBlockSessionInsertOutcome, LaneBlockSessionError> {
        let key = LaneBlockSessionKey::from_vote_body(&qc.body);

        if let Some(session) = self.sessions.get(&key) {
            validate_qc_matches_session(&qc, session)?;
            let slot = qc_for_phase(session, qc.body.phase).ok_or(
                LaneBlockSessionError::InvalidQc(LaneBlockQcIngressError::InvalidBody),
            )?;
            if let Some(existing) = slot.as_ref() {
                if existing == &qc {
                    return Ok(LaneBlockSessionInsertOutcome::Duplicate);
                }
                if lane_block_qc_certifies_same_body(existing, &qc) {
                    return Ok(LaneBlockSessionInsertOutcome::Duplicate);
                }
                return Err(LaneBlockSessionError::ConflictingQc);
            }
        } else {
            validate_qc_matches_session(&qc, &LaneBlockSession::default())?;
        }
        self.validate_commit_qc_locks(&qc)?;

        self.touch(key);
        {
            let session = self.sessions.entry(key).or_default();
            let slot = qc_for_phase_mut(session, qc.body.phase).ok_or(
                LaneBlockSessionError::InvalidQc(LaneBlockQcIngressError::InvalidBody),
            )?;
            *slot = Some(qc.clone());
            refresh_commit_vote_request_ready(session);
            refresh_committed_session_ready(session);
        }
        self.record_commit_qc_locks(&qc);
        self.evict();
        Ok(LaneBlockSessionInsertOutcome::Inserted)
    }

    fn validate_commit_vote_lock(
        &self,
        vote: &LaneBlockVoteV1,
    ) -> Result<(), LaneBlockSessionError> {
        if vote.body.phase != CertPhase::Commit {
            return Ok(());
        }
        let lock_key = (
            LaneBlockCommitSlotKey::from_vote_body(&vote.body),
            vote.signer.clone(),
        );
        if let Some(existing_hash) = self.commit_vote_locks.get(&lock_key)
            && *existing_hash != vote.body.proposal_hash
        {
            return Err(LaneBlockSessionError::ConflictingVote);
        }
        Ok(())
    }

    fn record_commit_vote_lock(&mut self, vote: &LaneBlockVoteV1) {
        if vote.body.phase != CertPhase::Commit {
            return;
        }
        self.commit_vote_locks.insert(
            (
                LaneBlockCommitSlotKey::from_vote_body(&vote.body),
                vote.signer.clone(),
            ),
            vote.body.proposal_hash,
        );
    }

    fn validate_commit_qc_locks(&self, qc: &LaneBlockQcV1) -> Result<(), LaneBlockSessionError> {
        if qc.body.phase != CertPhase::Commit {
            return Ok(());
        }
        for signer in qc_signers(qc) {
            let lock_key = (
                LaneBlockCommitSlotKey::from_vote_body(&qc.body),
                signer.clone(),
            );
            if let Some(existing_hash) = self.commit_vote_locks.get(&lock_key)
                && *existing_hash != qc.body.proposal_hash
            {
                return Err(LaneBlockSessionError::ConflictingVote);
            }
        }
        Ok(())
    }

    fn record_commit_qc_locks(&mut self, qc: &LaneBlockQcV1) {
        if qc.body.phase != CertPhase::Commit {
            return;
        }
        let slot = LaneBlockCommitSlotKey::from_vote_body(&qc.body);
        for signer in qc_signers(qc) {
            self.commit_vote_locks
                .insert((slot, signer), qc.body.proposal_hash);
        }
    }

    fn touch(&mut self, key: LaneBlockSessionKey) {
        self.order.retain(|existing| *existing != key);
        self.order.push_back(key);
    }

    fn evict(&mut self) {
        while self.unprotected_session_count() > self.capacity {
            if !self.evict_oldest_unprotected_session() {
                break;
            }
        }
    }

    fn remove_slot_conflict(&mut self, slot_key: LaneBlockSlotKey, existing_hash: Hash) {
        let existing_key = LaneBlockSessionKey {
            lane_id: slot_key.lane_id,
            dataspace_id: slot_key.dataspace_id,
            lane_incarnation: slot_key.lane_incarnation,
            lane_block_height: slot_key.lane_block_height,
            lane_block_view: slot_key.lane_block_view,
            proposal_hash: existing_hash,
        };
        self.sessions.remove(&existing_key);
        self.order.retain(|ordered| *ordered != existing_key);
        self.slot_proposals.remove(&slot_key);
        self.rebuild_entrypoint_claims();
    }

    fn unprotected_session_count(&self) -> usize {
        self.sessions
            .values()
            .filter(|session| !session_is_eviction_protected(session))
            .count()
    }

    fn evict_oldest_unprotected_session(&mut self) -> bool {
        let scan_limit = self.order.len();
        for _ in 0..scan_limit {
            let Some(oldest) = self.order.pop_front() else {
                return false;
            };
            let Some(session) = self.sessions.get(&oldest) else {
                continue;
            };
            if session_is_eviction_protected(session) {
                self.order.push_back(oldest);
                continue;
            }
            let removed = self
                .sessions
                .remove(&oldest)
                .expect("session existed before removal");
            if removed.proposal.is_some() {
                let slot = LaneBlockSlotKey::from_session_key(oldest);
                if self.slot_proposals.get(&slot) == Some(&oldest.proposal_hash) {
                    self.slot_proposals.remove(&slot);
                }
            }
            self.rebuild_entrypoint_claims();
            return true;
        }
        false
    }

    fn ensure_entrypoints_available(
        &self,
        proposal: &LaneBlockProposalV1,
        key: LaneBlockSessionKey,
    ) -> Result<(), LaneBlockSessionError> {
        for entrypoint_hash in &proposal.descriptor.accepted_transaction_hashes {
            let Some(owner) = self.entrypoint_claims.get(entrypoint_hash) else {
                continue;
            };
            // A NewView certificate moves one immutable executable payload to
            // another view. Those proposals intentionally share entrypoints;
            // only an exact view-neutral payload match may share the claim.
            let shares_exact_payload = self
                .sessions
                .get(owner)
                .and_then(|session| session.proposal.as_ref())
                .is_some_and(|owner_proposal| {
                    same_lane_block_executable_payload(owner_proposal, proposal)
                });
            if *owner != key && !shares_exact_payload {
                return Err(LaneBlockSessionError::EntrypointAlreadyClaimed);
            }
        }
        Ok(())
    }

    fn rebuild_entrypoint_claims(&mut self) {
        self.entrypoint_claims.clear();
        for (key, session) in &self.sessions {
            let Some(proposal) = &session.proposal else {
                continue;
            };
            for entrypoint_hash in &proposal.descriptor.accepted_transaction_hashes {
                self.entrypoint_claims
                    .entry(*entrypoint_hash)
                    .or_insert(*key);
            }
        }
    }
}

fn same_lane_block_executable_payload(
    left: &LaneBlockProposalV1,
    right: &LaneBlockProposalV1,
) -> bool {
    let left = &left.descriptor;
    let right = &right.descriptor;
    left.lane_id == right.lane_id
        && left.dataspace_id == right.dataspace_id
        && left.lane_incarnation == right.lane_incarnation
        && left.proposal_height == right.proposal_height
        && left.previous_lane_block_height == right.previous_lane_block_height
        && left.previous_lane_block_descriptor_hash == right.previous_lane_block_descriptor_hash
        && left.lane_block_height == right.lane_block_height
        && left.accepted_candidate_indices == right.accepted_candidate_indices
        && left.accepted_transaction_hashes == right.accepted_transaction_hashes
        && left.validator_set_hash_version == right.validator_set_hash_version
        && left.validator_set_hash == right.validator_set_hash
        && left.validator_set == right.validator_set
        && left.validator_count == right.validator_count
        && left.min_quorum == right.min_quorum
        && left.qc_mode_tag == right.qc_mode_tag
}

impl Default for LaneBlockSessionCache {
    fn default() -> Self {
        Self::new(128)
    }
}

/// Validate a committed lane-block session recovered from durable certified sidecars.
///
/// This is the stateless restart/recovery counterpart to cache insertion:
/// callers without live PoP material can still reject malformed proposals,
/// malformed certificate bodies, wrong phase slots, missing aggregate
/// signatures, and proposal/QC committee drift before queueing execution work.
pub(crate) fn validate_committed_lane_block_session(
    session: &CommittedLaneBlockSession,
) -> Result<(), LaneBlockSessionError> {
    validate_lane_block_proposal(&session.proposal)
        .map_err(LaneBlockSessionError::InvalidProposal)?;
    validate_lane_block_qc(&session.prepare_qc).map_err(LaneBlockSessionError::InvalidQc)?;
    validate_lane_block_qc(&session.commit_qc).map_err(LaneBlockSessionError::InvalidQc)?;
    if session.prepare_qc.body.phase != CertPhase::Prepare
        || session.commit_qc.body.phase != CertPhase::Commit
    {
        return Err(LaneBlockSessionError::QcProposalMismatch);
    }
    validate_qc_matches_proposal(&session.prepare_qc, &session.proposal)?;
    validate_qc_matches_proposal(&session.commit_qc, &session.proposal)?;
    Ok(())
}

impl LaneBlockSessionKey {
    fn from_proposal(proposal: &LaneBlockProposalV1) -> Self {
        let descriptor = &proposal.descriptor;
        Self {
            lane_id: descriptor.lane_id,
            dataspace_id: descriptor.dataspace_id,
            lane_incarnation: descriptor.lane_incarnation,
            lane_block_height: descriptor.lane_block_height,
            lane_block_view: descriptor.lane_block_view,
            proposal_hash: proposal.proposal_hash,
        }
    }

    fn from_vote_body(body: &LaneBlockVoteBodyV1) -> Self {
        Self {
            lane_id: body.lane_id,
            dataspace_id: body.dataspace_id,
            lane_incarnation: body.lane_incarnation,
            lane_block_height: body.lane_block_height,
            lane_block_view: body.lane_block_view,
            proposal_hash: body.proposal_hash,
        }
    }
}

impl LaneBlockSlotKey {
    fn from_session_key(key: LaneBlockSessionKey) -> Self {
        Self {
            lane_id: key.lane_id,
            dataspace_id: key.dataspace_id,
            lane_incarnation: key.lane_incarnation,
            lane_block_height: key.lane_block_height,
            lane_block_view: key.lane_block_view,
        }
    }
}

impl LaneBlockCommitSlotKey {
    fn from_vote_body(body: &LaneBlockVoteBodyV1) -> Self {
        Self {
            lane_id: body.lane_id,
            dataspace_id: body.dataspace_id,
            lane_incarnation: body.lane_incarnation,
            lane_block_height: body.lane_block_height,
        }
    }
}

fn votes_for_phase_mut(
    session: &mut LaneBlockSession,
    phase: CertPhase,
) -> Option<&mut BTreeMap<PeerId, LaneBlockVoteV1>> {
    match phase {
        CertPhase::Prepare => Some(&mut session.prepare_votes),
        CertPhase::Commit => Some(&mut session.commit_votes),
        CertPhase::NewView => None,
    }
}

fn votes_for_phase(
    session: &LaneBlockSession,
    phase: CertPhase,
) -> Option<&BTreeMap<PeerId, LaneBlockVoteV1>> {
    match phase {
        CertPhase::Prepare => Some(&session.prepare_votes),
        CertPhase::Commit => Some(&session.commit_votes),
        CertPhase::NewView => None,
    }
}

fn qc_for_phase_mut(
    session: &mut LaneBlockSession,
    phase: CertPhase,
) -> Option<&mut Option<LaneBlockQcV1>> {
    match phase {
        CertPhase::Prepare => Some(&mut session.prepare_qc),
        CertPhase::Commit => Some(&mut session.commit_qc),
        CertPhase::NewView => None,
    }
}

fn qc_for_phase(session: &LaneBlockSession, phase: CertPhase) -> Option<&Option<LaneBlockQcV1>> {
    match phase {
        CertPhase::Prepare => Some(&session.prepare_qc),
        CertPhase::Commit => Some(&session.commit_qc),
        CertPhase::NewView => None,
    }
}

fn proposal_vote_body(proposal: &LaneBlockProposalV1, phase: CertPhase) -> LaneBlockVoteBodyV1 {
    proposal.vote_body(phase)
}

fn qc_signers(qc: &LaneBlockQcV1) -> Vec<PeerId> {
    let mut signers = Vec::new();
    for (byte_index, byte) in qc.signers_bitmap.iter().copied().enumerate() {
        if byte == 0 {
            continue;
        }
        for bit in 0..8 {
            if byte & (1_u8 << bit) == 0 {
                continue;
            }
            let signer_index = byte_index * 8 + bit;
            if let Some(signer) = qc.validator_set.get(signer_index) {
                signers.push(signer.clone());
            }
        }
    }
    signers
}

#[cfg(test)]
fn session_proposal_height(session: &LaneBlockSession) -> Option<u64> {
    session
        .proposal
        .as_ref()
        .map(|proposal| proposal.descriptor.proposal_height)
        .or_else(|| {
            session
                .prepare_votes
                .values()
                .next()
                .map(|vote| vote.body.proposal_height)
        })
        .or_else(|| {
            session
                .commit_votes
                .values()
                .next()
                .map(|vote| vote.body.proposal_height)
        })
        .or_else(|| {
            session
                .prepare_qc
                .as_ref()
                .map(|qc| qc.body.proposal_height)
        })
        .or_else(|| session.commit_qc.as_ref().map(|qc| qc.body.proposal_height))
}

fn validate_vote_matches_proposal(
    vote: &LaneBlockVoteV1,
    proposal: &LaneBlockProposalV1,
) -> Result<(), LaneBlockSessionError> {
    if vote.body != proposal_vote_body(proposal, vote.body.phase) {
        return Err(LaneBlockSessionError::VoteProposalMismatch);
    }
    if !proposal.descriptor.validator_set.contains(&vote.signer) {
        return Err(LaneBlockSessionError::VoteSignerNotInValidatorSet);
    }
    match &vote.payload_availability_vote {
        Some(availability_vote) => {
            if vote.body.phase != CertPhase::Prepare
                || availability_vote.signer != vote.signer
                || validate_availability_body_matches_proposal(&availability_vote.body, proposal)
                    .is_err()
                || availability_vote
                    .validate_against_validator_set(&proposal.descriptor.validator_set)
                    .is_err()
            {
                return Err(LaneBlockSessionError::AvailabilityMismatch);
            }
        }
        None => {}
    }
    Ok(())
}

fn validate_qc_matches_proposal(
    qc: &LaneBlockQcV1,
    proposal: &LaneBlockProposalV1,
) -> Result<(), LaneBlockSessionError> {
    if qc.body != proposal_vote_body(proposal, qc.body.phase)
        || qc.validator_set != proposal.descriptor.validator_set
        || qc.validator_set_hash != proposal.descriptor.validator_set_hash
        || qc.validator_set_hash_version != proposal.descriptor.validator_set_hash_version
    {
        return Err(LaneBlockSessionError::QcProposalMismatch);
    }
    match &qc.payload_availability_qc {
        Some(availability_qc) => {
            if qc.body.phase != CertPhase::Prepare
                || validate_availability_body_matches_proposal(&availability_qc.body, proposal)
                    .is_err()
                || validate_lane_payload_availability_qc(availability_qc).is_err()
            {
                return Err(LaneBlockSessionError::AvailabilityMismatch);
            }
        }
        None => {}
    }
    Ok(())
}

fn validate_vote_matches_session(
    vote: &LaneBlockVoteV1,
    session: &LaneBlockSession,
) -> Result<(), LaneBlockSessionError> {
    match vote.body.phase {
        CertPhase::Prepare => match (
            session.payload_availability_body.as_ref(),
            vote.payload_availability_vote.as_ref(),
        ) {
            (Some(expected), Some(actual)) if &actual.body == expected => {}
            (None, None) => {}
            (None, Some(_)) => return Err(LaneBlockSessionError::AvailabilityNotAuthorized),
            _ => return Err(LaneBlockSessionError::AvailabilityMismatch),
        },
        CertPhase::Commit => {
            if vote.payload_availability_vote.is_some() {
                return Err(LaneBlockSessionError::AvailabilityMismatch);
            }
            if session.prepare_qc.is_none() {
                return Err(LaneBlockSessionError::CommitBeforePrepareQc);
            }
        }
        CertPhase::NewView => {
            return Err(LaneBlockSessionError::InvalidVote(
                LaneBlockVoteIngressError::InvalidBody,
            ));
        }
    }
    if let Some(proposal) = &session.proposal {
        validate_vote_matches_proposal(vote, proposal)?;
    }
    Ok(())
}

fn validate_qc_matches_session(
    qc: &LaneBlockQcV1,
    session: &LaneBlockSession,
) -> Result<(), LaneBlockSessionError> {
    match qc.body.phase {
        CertPhase::Prepare => match (
            session.payload_availability_body.as_ref(),
            qc.payload_availability_qc.as_ref(),
        ) {
            (Some(expected), Some(actual)) if &actual.body == expected => {}
            (None, None) => {}
            (None, Some(_)) => return Err(LaneBlockSessionError::AvailabilityNotAuthorized),
            _ => return Err(LaneBlockSessionError::AvailabilityMismatch),
        },
        CertPhase::Commit => {
            if qc.payload_availability_qc.is_some() {
                return Err(LaneBlockSessionError::AvailabilityMismatch);
            }
            if session.prepare_qc.is_none() {
                return Err(LaneBlockSessionError::CommitBeforePrepareQc);
            }
        }
        CertPhase::NewView => {
            return Err(LaneBlockSessionError::InvalidQc(
                LaneBlockQcIngressError::InvalidBody,
            ));
        }
    }
    if let Some(proposal) = &session.proposal {
        validate_qc_matches_proposal(qc, proposal)?;
    }
    Ok(())
}

fn lane_block_qc_certifies_same_body(left: &LaneBlockQcV1, right: &LaneBlockQcV1) -> bool {
    left.body == right.body
        && left.validator_set_hash_version == right.validator_set_hash_version
        && left.validator_set_hash == right.validator_set_hash
        && left.validator_set == right.validator_set
        && left.payload_availability_qc == right.payload_availability_qc
}

fn reconcile_session_with_proposal(session: &mut LaneBlockSession, proposal: &LaneBlockProposalV1) {
    let availability_body = session.payload_availability_body.clone();
    let has_prepare_qc = session.prepare_qc.is_some();
    for phase in [CertPhase::Prepare, CertPhase::Commit] {
        if let Some(votes) = votes_for_phase_mut(session, phase) {
            votes.retain(|_, vote| {
                if validate_vote_matches_proposal(vote, proposal).is_err() {
                    return false;
                }
                match phase {
                    CertPhase::Prepare => match (
                        availability_body.as_ref(),
                        vote.payload_availability_vote.as_ref(),
                    ) {
                        (Some(expected), Some(actual)) => &actual.body == expected,
                        (None, None) => true,
                        _ => false,
                    },
                    CertPhase::Commit => vote.payload_availability_vote.is_none() && has_prepare_qc,
                    CertPhase::NewView => false,
                }
            });
        }
        if let Some(slot) = qc_for_phase_mut(session, phase) {
            let keep_qc = slot.as_ref().is_none_or(|qc| {
                if validate_qc_matches_proposal(qc, proposal).is_err() {
                    return false;
                }
                match phase {
                    CertPhase::Prepare => match (
                        availability_body.as_ref(),
                        qc.payload_availability_qc.as_ref(),
                    ) {
                        (Some(expected), Some(actual)) => &actual.body == expected,
                        (None, None) => true,
                        _ => false,
                    },
                    CertPhase::Commit => qc.payload_availability_qc.is_none() && has_prepare_qc,
                    CertPhase::NewView => false,
                }
            });
            if !keep_qc {
                *slot = None;
            }
        }
    }
}

fn try_seal_session_qcs(session: &mut LaneBlockSession) {
    for phase in [CertPhase::Prepare, CertPhase::Commit] {
        try_seal_phase_qc(session, phase);
    }
}

fn refresh_committed_session_ready(session: &mut LaneBlockSession) {
    if session.committed_session_drained || session.pending_committed_session_drain {
        return;
    }
    if session.proposal.is_some() && session.prepare_qc.is_some() && session.commit_qc.is_some() {
        session.pending_committed_session_drain = true;
    }
}

fn session_has_commit_evidence(session: &LaneBlockSession) -> bool {
    !session.commit_votes.is_empty() || session.commit_qc.is_some()
}

fn session_has_live_commit_evidence(session: &LaneBlockSession) -> bool {
    session_has_commit_evidence(session) && !session.committed_session_drained
}

fn session_is_eviction_protected(session: &LaneBlockSession) -> bool {
    session_has_live_commit_evidence(session)
}

#[cfg(test)]
fn session_has_consensus_evidence(session: &LaneBlockSession) -> bool {
    !session.prepare_votes.is_empty()
        || !session.commit_votes.is_empty()
        || session.prepare_qc.is_some()
        || session.commit_qc.is_some()
}

fn session_has_quorum_certificate(session: &LaneBlockSession) -> bool {
    session.prepare_qc.is_some() || session.commit_qc.is_some()
}

fn refresh_commit_vote_request_ready(session: &mut LaneBlockSession) {
    if session.commit_qc.is_some() || session.proposal.is_none() || session.prepare_qc.is_none() {
        session.pending_commit_vote_request = false;
        return;
    }
    if session.commit_vote_request_drained || session.pending_commit_vote_request {
        return;
    }
    session.pending_commit_vote_request = true;
}

fn try_seal_phase_qc(session: &mut LaneBlockSession, phase: CertPhase) {
    let Some(proposal) = session.proposal.clone() else {
        return;
    };
    let qc_already_exists = match phase {
        CertPhase::Prepare => session.prepare_qc.is_some(),
        CertPhase::Commit => session.commit_qc.is_some(),
        CertPhase::NewView => return,
    };
    if qc_already_exists {
        return;
    }
    let min_quorum = usize::try_from(proposal.descriptor.min_quorum).unwrap_or(usize::MAX);
    let votes = match phase {
        CertPhase::Prepare => session.prepare_votes.values(),
        CertPhase::Commit => session.commit_votes.values(),
        CertPhase::NewView => return,
    }
    .cloned()
    .collect::<Vec<_>>();
    if votes.len() < min_quorum {
        debug!(
            lane_id = ?proposal.descriptor.lane_id,
            dataspace_id = ?proposal.descriptor.dataspace_id,
            lane_block_height = proposal.descriptor.lane_block_height,
            lane_block_view = proposal.descriptor.lane_block_view,
            phase = ?phase,
            proposal_hash = ?proposal.proposal_hash,
            vote_count = votes.len(),
            min_quorum,
            "lane-block QC not sealed yet; vote quorum incomplete"
        );
        return;
    }
    match aggregate_lane_block_votes_to_qc(
        proposal_vote_body(&proposal, phase),
        proposal.descriptor.validator_set,
        &votes,
    ) {
        Ok(qc) => {
            debug!(
                lane_id = ?proposal.descriptor.lane_id,
                dataspace_id = ?proposal.descriptor.dataspace_id,
                lane_block_height = proposal.descriptor.lane_block_height,
                lane_block_view = proposal.descriptor.lane_block_view,
                phase = ?phase,
                proposal_hash = ?proposal.proposal_hash,
                vote_count = votes.len(),
                min_quorum,
                "sealed lane-block QC from cached votes"
            );
            if let Some(slot) = qc_for_phase_mut(session, phase) {
                *slot = Some(qc);
            }
            match phase {
                CertPhase::Prepare => session.pending_prepare_qc_broadcast = true,
                CertPhase::Commit => session.pending_commit_qc_broadcast = true,
                CertPhase::NewView => {}
            }
        }
        Err(err) => {
            debug!(
                ?err,
                lane_id = ?proposal.descriptor.lane_id,
                dataspace_id = ?proposal.descriptor.dataspace_id,
                lane_block_height = proposal.descriptor.lane_block_height,
                lane_block_view = proposal.descriptor.lane_block_view,
                phase = ?phase,
                proposal_hash = ?proposal.proposal_hash,
                vote_count = votes.len(),
                min_quorum,
                "failed to seal lane-block QC from cached votes"
            );
        }
    }
}

fn peer_uses_bls_normal(peer: &PeerId) -> bool {
    peer.public_key()
        .try_algorithm()
        .is_ok_and(|algorithm| algorithm == Algorithm::BlsNormal)
}

impl LaneBlockVoteV1 {
    /// Validate bounded vote shape before any BLS operation.
    pub fn validate_ingress_shape(
        &self,
        expected_phase: CertPhase,
    ) -> Result<(), LaneBlockVoteIngressError> {
        validate_lane_block_vote_body_shape(&self.body)?;
        if self.body.phase != expected_phase {
            return Err(LaneBlockVoteIngressError::PhaseMismatch {
                expected: expected_phase,
                actual: self.body.phase,
            });
        }
        if !peer_uses_bls_normal(&self.signer) {
            return Err(LaneBlockVoteIngressError::SignerNotBlsNormal);
        }
        if self.bls_signature.len() != LANE_BLS_PROOF_BYTES {
            return Err(LaneBlockVoteIngressError::InvalidSignature);
        }
        if let Some(availability) = &self.payload_availability_vote {
            if self.body.phase != CertPhase::Prepare
                || availability.signer != self.signer
                || !availability_body_matches_lane_vote_body(&availability.body, &self.body)
            {
                return Err(LaneBlockVoteIngressError::InvalidAvailability);
            }
            availability
                .validate_shape()
                .map_err(|_| LaneBlockVoteIngressError::InvalidAvailability)?;
        }
        Ok(())
    }

    fn verify_signatures(&self) -> Result<(), LaneBlockVoteIngressError> {
        Signature::try_from_bytes(&self.bls_signature)
            .map_err(|_| LaneBlockVoteIngressError::InvalidSignature)?
            .verify(self.signer.public_key(), &self.body.signature_preimage())
            .map_err(|_| LaneBlockVoteIngressError::InvalidSignature)?;
        if let Some(availability) = &self.payload_availability_vote {
            availability
                .verify_signature()
                .map_err(|_| LaneBlockVoteIngressError::InvalidAvailability)?;
        }
        Ok(())
    }

    /// Validate phase, BLS-normal identity, and vote signature.
    ///
    /// This is the stateless ingress prefilter. Callers that know the current
    /// world state must still verify that the signer belongs to the live lane
    /// committee and has a live proof of possession at the lane block height.
    ///
    /// # Errors
    ///
    /// Returns an error when the vote is carried by the wrong phase message,
    /// the signer is not BLS-normal, or the BLS signature does not verify
    /// against the canonical lane-block vote preimage.
    pub fn validate_ingress(
        &self,
        expected_phase: CertPhase,
    ) -> Result<(), LaneBlockVoteIngressError> {
        self.validate_ingress_shape(expected_phase)?;
        self.verify_signatures()
    }
}

/// Failure while validating a lane-local block vote before session-cache insertion.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum LaneBlockVoteIngressError {
    /// lane block vote body is malformed
    #[error("lane block vote body is malformed")]
    InvalidBody,
    /// lane block vote message phase does not match the embedded body phase
    #[error("lane block vote phase mismatch: expected {expected:?}, got {actual:?}")]
    PhaseMismatch {
        /// Phase implied by the received message variant.
        expected: CertPhase,
        /// Phase embedded in the signed lane-block vote body.
        actual: CertPhase,
    },
    /// lane block vote signer is not a BLS-normal consensus identity
    #[error("lane block vote signer is not BLS-normal")]
    SignerNotBlsNormal,
    /// lane block vote signature is missing, malformed, or invalid
    #[error("lane block vote signature is invalid")]
    InvalidSignature,
    /// paired autonomous payload READY vote is malformed or invalid
    #[error("lane payload availability vote is invalid")]
    InvalidAvailability,
}

/// Failure while validating a standalone lane-local block proposal before session insertion.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum LaneBlockProposalIngressError {
    /// lane block proposal body is malformed
    #[error("lane block proposal body is malformed")]
    InvalidBody,
    /// descriptor validator set is empty
    #[error("lane block validator set is empty")]
    EmptyValidatorSet,
    /// descriptor validator set is not in canonical sorted order
    #[error("lane block validator set is not canonical")]
    ValidatorSetNotCanonical,
    /// descriptor validator set contains a duplicate peer
    #[error("lane block validator set contains a duplicate peer")]
    DuplicateValidator,
    /// descriptor validator set length does not match the descriptor quorum fields
    #[error("lane block validator count mismatch")]
    ValidatorCountMismatch,
    /// descriptor validator-set hash or hash version does not match the embedded validator set
    #[error("lane block validator-set hash mismatch")]
    ValidatorSetHashMismatch,
    /// descriptor hash does not match the canonical descriptor fields
    #[error("lane block descriptor hash mismatch")]
    DescriptorHashMismatch,
    /// proposal hash does not match the canonical proposal fields
    #[error("lane block proposal hash mismatch")]
    ProposalHashMismatch,
}

/// Failure while validating a standalone lane-local block QC before session insertion.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum LaneBlockQcIngressError {
    /// lane block QC body is malformed
    #[error("lane block QC body is malformed")]
    InvalidBody,
    /// descriptor validator set is empty
    #[error("lane block validator set is empty")]
    EmptyValidatorSet,
    /// descriptor validator set is not in canonical sorted order
    #[error("lane block validator set is not canonical")]
    ValidatorSetNotCanonical,
    /// descriptor validator set contains a duplicate peer
    #[error("lane block validator set contains a duplicate peer")]
    DuplicateValidator,
    /// descriptor validator set length does not match the QC body
    #[error("lane block validator count mismatch")]
    ValidatorCountMismatch,
    /// descriptor validator-set hash or hash version does not match the QC body
    #[error("lane block validator-set hash mismatch")]
    ValidatorSetHashMismatch,
    /// signer bitmap length does not match the validator set
    #[error("lane block QC signer bitmap length mismatch")]
    SignerBitmapLengthMismatch,
    /// signer bitmap contains bits beyond the validator set
    #[error("lane block QC signer bitmap contains out-of-range signers")]
    SignerBitmapOutOfRange,
    /// signer bitmap is below quorum
    #[error("lane block QC signer bitmap quorum is not met")]
    QuorumNotMet,
    /// signer bitmap selects a non-BLS-normal validator
    #[error("lane block QC signer is not BLS-normal")]
    SignerNotBlsNormal,
    /// aggregate signature bytes are missing
    #[error("lane block QC aggregate signature is missing")]
    AggregateSignatureMissing,
    /// signer bitmap selects a validator without proof-of-possession material
    #[error("lane block QC signer proof-of-possession is missing")]
    SignerPopMissing,
    /// signer bitmap selects a validator with invalid proof-of-possession material
    #[error("lane block QC signer proof-of-possession is invalid")]
    SignerPopInvalid,
    /// aggregate signature does not verify for the selected signers
    #[error("lane block QC aggregate signature is invalid")]
    AggregateSignatureInvalid,
    /// payload availability proof is present in a phase where it is forbidden
    #[error("lane block QC carries an unexpected payload availability proof")]
    UnexpectedAvailabilityQc,
    /// autonomous payload availability proof is malformed or invalid
    #[error("lane block QC payload availability proof is invalid")]
    InvalidAvailabilityQc,
}

/// Failure while building a lane-local block QC from validator votes.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum LaneBlockQcBuildError {
    /// lane block vote body is malformed
    #[error("lane block vote body is malformed")]
    InvalidBody,
    /// descriptor validator set is empty
    #[error("lane block validator set is empty")]
    EmptyValidatorSet,
    /// descriptor validator set is not in canonical sorted order
    #[error("lane block validator set is not canonical")]
    ValidatorSetNotCanonical,
    /// descriptor validator set contains a duplicate peer
    #[error("lane block validator set contains a duplicate peer")]
    DuplicateValidator,
    /// descriptor validator set length does not match the body
    #[error("lane block validator count mismatch")]
    ValidatorCountMismatch,
    /// descriptor validator-set hash or hash version does not match the body
    #[error("lane block validator-set hash mismatch")]
    ValidatorSetHashMismatch,
    /// no votes were supplied for the requested lane block
    #[error("no votes were supplied for the requested lane block")]
    EmptyVotes,
    /// a vote signed a different lane block body
    #[error("a vote signed a different lane block body")]
    BodyMismatch,
    /// a vote signer is not in the lane validator set
    #[error("a vote signer is not in the lane validator set")]
    SignerNotInValidatorSet,
    /// a vote signer appears more than once
    #[error("a vote signer appears more than once")]
    DuplicateSigner,
    /// a vote signer is not a BLS-normal consensus identity
    #[error("a lane block vote signer is not BLS-normal")]
    SignerNotBlsNormal,
    /// an individual vote signature is missing, malformed, or invalid
    #[error("an individual lane block vote signature is invalid")]
    InvalidSignature,
    /// the vote set does not satisfy the lane quorum
    #[error("lane block vote quorum is not met")]
    QuorumNotMet,
    /// BLS signature aggregation failed
    #[error("failed to aggregate lane block BLS signatures")]
    SignatureAggregate,
    /// autonomous prepare votes do not carry one exact READY body
    #[error("lane block prepare votes carry mismatched payload availability evidence")]
    AvailabilityMismatch,
    /// autonomous READY vote aggregation failed
    #[error("failed to aggregate lane payload availability votes")]
    AvailabilityAggregate,
}

/// Validate the signer-independent body of a standalone lane-local block proposal.
///
/// This check is intentionally stateless: it proves that the descriptor,
/// validator set, quorum fields, and proposal hash are internally coherent.
/// Callers must still check lane lifecycle state, live committee authority, and
/// replay/execution availability before accepting the proposal into a lane
/// session.
///
/// # Errors
///
/// Returns an error when the descriptor has malformed coordinates, accepted
/// work, validator set, quorum fields, validator-set hash, descriptor hash, or
/// proposal hash.
pub fn validate_lane_block_proposal(
    proposal: &LaneBlockProposalV1,
) -> Result<(), LaneBlockProposalIngressError> {
    let descriptor = &proposal.descriptor;
    if descriptor.proposal_height == 0
        || descriptor.lane_block_height == 0
        || protocol_hash_bytes_are_zero(descriptor.lane_incarnation.as_ref())
        || descriptor.qc_mode_tag.trim().is_empty()
        || descriptor.accepted_candidate_indices.is_empty()
        || descriptor.accepted_candidate_indices.len() > MAX_LANE_EXECUTABLE_ENTRYPOINTS
        || descriptor.accepted_candidate_indices.len()
            != descriptor.accepted_transaction_hashes.len()
        || descriptor.previous_lane_block_height == 0
            && descriptor.previous_lane_block_descriptor_hash.is_some()
        || descriptor.previous_lane_block_height > 0
            && descriptor.previous_lane_block_descriptor_hash.is_none()
        || descriptor.previous_lane_block_height.checked_add(1)
            != Some(descriptor.lane_block_height)
        || descriptor.min_quorum == 0
        || descriptor.validator_count == 0
        || descriptor.min_quorum > descriptor.validator_count
    {
        return Err(LaneBlockProposalIngressError::InvalidBody);
    }
    if descriptor
        .accepted_candidate_indices
        .iter()
        .copied()
        .collect::<BTreeSet<_>>()
        .len()
        != descriptor.accepted_candidate_indices.len()
        || descriptor
            .accepted_transaction_hashes
            .iter()
            .copied()
            .collect::<BTreeSet<_>>()
            .len()
            != descriptor.accepted_transaction_hashes.len()
    {
        return Err(LaneBlockProposalIngressError::InvalidBody);
    }
    validate_lane_block_validator_set_fields(
        descriptor.validator_set_hash_version,
        descriptor.validator_set_hash,
        descriptor.validator_count,
        descriptor.min_quorum,
        &descriptor.validator_set,
    )
    .map_err(|err| match err {
        LaneBlockQcBuildError::EmptyValidatorSet => {
            LaneBlockProposalIngressError::EmptyValidatorSet
        }
        LaneBlockQcBuildError::ValidatorSetNotCanonical => {
            LaneBlockProposalIngressError::ValidatorSetNotCanonical
        }
        LaneBlockQcBuildError::DuplicateValidator => {
            LaneBlockProposalIngressError::DuplicateValidator
        }
        LaneBlockQcBuildError::ValidatorCountMismatch => {
            LaneBlockProposalIngressError::ValidatorCountMismatch
        }
        LaneBlockQcBuildError::ValidatorSetHashMismatch => {
            LaneBlockProposalIngressError::ValidatorSetHashMismatch
        }
        _ => LaneBlockProposalIngressError::InvalidBody,
    })?;
    if descriptor.computed_descriptor_hash() != descriptor.descriptor_hash {
        return Err(LaneBlockProposalIngressError::DescriptorHashMismatch);
    }
    if proposal.computed_proposal_hash() != proposal.proposal_hash {
        return Err(LaneBlockProposalIngressError::ProposalHashMismatch);
    }
    Ok(())
}

/// Validate signer-independent lane QC structure before live session insertion.
///
/// This check intentionally does not verify the aggregate signature because
/// rogue-key-safe BLS aggregate verification needs the live proof-of-possession
/// material for the selected lane committee. It does verify the body, committee
/// shape, validator-set hash, signer bitmap, quorum, signer key algorithm, and
/// aggregate presence.
///
/// # Errors
///
/// Returns an error when the QC is malformed, below quorum, carries a bad
/// signer bitmap, or references non-BLS-normal validators.
pub fn validate_lane_block_qc(qc: &LaneBlockQcV1) -> Result<(), LaneBlockQcIngressError> {
    validate_lane_block_vote_body_shape(&qc.body)
        .map_err(|_| LaneBlockQcIngressError::InvalidBody)?;
    if qc.validator_set_hash_version != qc.body.validator_set_hash_version
        || qc.validator_set_hash != qc.body.validator_set_hash
    {
        return Err(LaneBlockQcIngressError::ValidatorSetHashMismatch);
    }
    validate_lane_block_validator_set(&qc.body, &qc.validator_set).map_err(|err| match err {
        LaneBlockQcBuildError::EmptyValidatorSet => LaneBlockQcIngressError::EmptyValidatorSet,
        LaneBlockQcBuildError::ValidatorSetNotCanonical => {
            LaneBlockQcIngressError::ValidatorSetNotCanonical
        }
        LaneBlockQcBuildError::DuplicateValidator => LaneBlockQcIngressError::DuplicateValidator,
        LaneBlockQcBuildError::ValidatorCountMismatch => {
            LaneBlockQcIngressError::ValidatorCountMismatch
        }
        LaneBlockQcBuildError::ValidatorSetHashMismatch => {
            LaneBlockQcIngressError::ValidatorSetHashMismatch
        }
        _ => LaneBlockQcIngressError::InvalidBody,
    })?;

    match &qc.payload_availability_qc {
        Some(availability_qc) => {
            if qc.body.phase != CertPhase::Prepare {
                return Err(LaneBlockQcIngressError::UnexpectedAvailabilityQc);
            }
            if !availability_body_matches_lane_vote_body(&availability_qc.body, &qc.body)
                || availability_qc.validator_set_hash_version != qc.validator_set_hash_version
                || availability_qc.validator_set_hash != qc.validator_set_hash
                || availability_qc.validator_set != qc.validator_set
            {
                return Err(LaneBlockQcIngressError::InvalidAvailabilityQc);
            }
            validate_lane_payload_availability_qc(availability_qc)
                .map_err(|_| LaneBlockQcIngressError::InvalidAvailabilityQc)?;
        }
        None => {}
    }

    let expected_bitmap_len = qc.validator_set.len().div_ceil(8);
    if qc.signers_bitmap.len() != expected_bitmap_len {
        return Err(LaneBlockQcIngressError::SignerBitmapLengthMismatch);
    }
    if qc.bls_aggregate_signature.len() != LANE_BLS_PROOF_BYTES {
        return Err(LaneBlockQcIngressError::AggregateSignatureMissing);
    }

    let mut signer_count = 0_u32;
    for (byte_index, byte) in qc.signers_bitmap.iter().copied().enumerate() {
        for bit in 0..8 {
            if byte & (1_u8 << bit) == 0 {
                continue;
            }
            let signer_index = byte_index * 8 + bit;
            let Some(signer) = qc.validator_set.get(signer_index) else {
                return Err(LaneBlockQcIngressError::SignerBitmapOutOfRange);
            };
            if !peer_uses_bls_normal(signer) {
                return Err(LaneBlockQcIngressError::SignerNotBlsNormal);
            }
            signer_count = signer_count.saturating_add(1);
        }
    }
    if signer_count < qc.body.min_quorum {
        return Err(LaneBlockQcIngressError::QuorumNotMet);
    }
    Ok(())
}

/// Validate a lane QC structure and its pre-aggregated BLS signature.
///
/// The `pops` map must contain a valid BLS-normal proof-of-possession for each
/// signer selected by the QC bitmap. This keeps same-message aggregate
/// verification rogue-key-safe without consulting global state inside this
/// deterministic helper.
///
/// # Errors
///
/// Returns an error when the QC shape is invalid, a selected signer has missing
/// or invalid proof-of-possession material, or the aggregate signature does not
/// verify for the selected signer keys and canonical vote preimage.
pub fn validate_lane_block_qc_aggregate(
    qc: &LaneBlockQcV1,
    pops: &BTreeMap<PublicKey, Vec<u8>>,
) -> Result<(), LaneBlockQcIngressError> {
    validate_lane_block_qc(qc)?;

    let mut public_keys: Vec<&PublicKey> = Vec::new();
    let mut pop_refs: Vec<&[u8]> = Vec::new();
    for (byte_index, byte) in qc.signers_bitmap.iter().copied().enumerate() {
        if byte == 0 {
            continue;
        }
        for bit in 0..8 {
            if byte & (1_u8 << bit) == 0 {
                continue;
            }
            let signer_index = byte_index * 8 + bit;
            let signer = qc
                .validator_set
                .get(signer_index)
                .ok_or(LaneBlockQcIngressError::SignerBitmapOutOfRange)?;
            let pk = signer.public_key();
            let pop = pops
                .get(pk)
                .ok_or(LaneBlockQcIngressError::SignerPopMissing)?;
            iroha_crypto::bls_normal_pop_verify(pk, pop)
                .map_err(|_| LaneBlockQcIngressError::SignerPopInvalid)?;
            public_keys.push(pk);
            pop_refs.push(pop.as_slice());
        }
    }

    iroha_crypto::bls_normal_verify_preaggregated_same_message(
        &qc.body.signature_preimage(),
        &qc.bls_aggregate_signature,
        &public_keys,
        &pop_refs,
    )
    .map_err(|_| LaneBlockQcIngressError::AggregateSignatureInvalid)
}

/// Build a lane-local block QC from sorted or unsorted validator votes.
///
/// The resulting bitmap and aggregate signature are deterministic because
/// votes are projected into the supplied validator-set order before
/// aggregation.
///
/// # Errors
///
/// Returns an error when the body, validator set, or canonical commit threshold
/// is malformed, votes do not match `body`, include duplicate or unknown
/// signers, fail to meet `body.min_quorum`, or cannot be aggregated as
/// BLS-normal signatures.
pub fn aggregate_lane_block_votes_to_qc(
    body: LaneBlockVoteBodyV1,
    validator_set: Vec<PeerId>,
    votes: &[LaneBlockVoteV1],
) -> Result<LaneBlockQcV1, LaneBlockQcBuildError> {
    validate_lane_block_vote_body_shape(&body).map_err(|_| LaneBlockQcBuildError::InvalidBody)?;
    validate_lane_block_validator_set(&body, &validator_set)?;
    if votes.is_empty() {
        return Err(LaneBlockQcBuildError::EmptyVotes);
    }

    let mut indexed_signatures: BTreeMap<usize, Vec<u8>> = BTreeMap::new();
    for vote in votes {
        if vote.body != body {
            return Err(LaneBlockQcBuildError::BodyMismatch);
        }
        let Some(index) = validator_set
            .iter()
            .position(|validator| validator == &vote.signer)
        else {
            return Err(LaneBlockQcBuildError::SignerNotInValidatorSet);
        };
        if indexed_signatures
            .insert(index, vote.bls_signature.clone())
            .is_some()
        {
            return Err(LaneBlockQcBuildError::DuplicateSigner);
        }
        if !peer_uses_bls_normal(&vote.signer) {
            return Err(LaneBlockQcBuildError::SignerNotBlsNormal);
        }
        let signature = Signature::try_from_bytes(&vote.bls_signature)
            .map_err(|_| LaneBlockQcBuildError::InvalidSignature)?;
        if signature
            .verify(vote.signer.public_key(), &body.signature_preimage())
            .is_err()
        {
            return Err(LaneBlockQcBuildError::InvalidSignature);
        }
    }

    if indexed_signatures.len()
        < usize::try_from(body.min_quorum).map_err(|_| LaneBlockQcBuildError::InvalidBody)?
    {
        return Err(LaneBlockQcBuildError::QuorumNotMet);
    }

    let mut signers_bitmap = vec![0_u8; validator_set.len().div_ceil(8)];
    let ordered_signatures = indexed_signatures
        .into_iter()
        .map(|(index, signature)| {
            signers_bitmap[index / 8] |= 1_u8 << (index % 8);
            signature
        })
        .collect::<Vec<_>>();
    let signature_refs = ordered_signatures
        .iter()
        .map(Vec::as_slice)
        .collect::<Vec<_>>();
    let bls_aggregate_signature = iroha_crypto::bls_normal_aggregate_signatures(&signature_refs)
        .map_err(|_| LaneBlockQcBuildError::SignatureAggregate)?;

    let payload_availability_qc = if votes
        .iter()
        .any(|vote| vote.payload_availability_vote.is_some())
    {
        if body.phase != CertPhase::Prepare
            || votes
                .iter()
                .any(|vote| vote.payload_availability_vote.is_none())
        {
            return Err(LaneBlockQcBuildError::AvailabilityMismatch);
        }
        let availability_votes = votes
            .iter()
            .filter_map(|vote| vote.payload_availability_vote.clone())
            .collect::<Vec<_>>();
        let availability_body = availability_votes
            .first()
            .map(|vote| vote.body.clone())
            .ok_or(LaneBlockQcBuildError::AvailabilityMismatch)?;
        if !availability_body_matches_lane_vote_body(&availability_body, &body)
            || availability_votes
                .iter()
                .any(|vote| vote.body != availability_body)
        {
            return Err(LaneBlockQcBuildError::AvailabilityMismatch);
        }
        Some(
            aggregate_lane_payload_availability_votes(
                availability_body,
                validator_set.clone(),
                &availability_votes,
            )
            .map_err(|_| LaneBlockQcBuildError::AvailabilityAggregate)?,
        )
    } else {
        None
    };

    Ok(LaneBlockQcV1 {
        body,
        validator_set_hash_version: VALIDATOR_SET_HASH_VERSION_V1,
        validator_set_hash: HashOf::new(&validator_set),
        validator_set,
        signers_bitmap,
        bls_aggregate_signature,
        payload_availability_qc,
    })
}

fn validate_lane_block_vote_body_shape(
    body: &LaneBlockVoteBodyV1,
) -> Result<(), LaneBlockVoteIngressError> {
    let validator_count = usize::try_from(body.validator_count)
        .map_err(|_| LaneBlockVoteIngressError::InvalidBody)?;
    if body.phase == CertPhase::NewView
        || body.proposal_height == 0
        || body.lane_block_height == 0
        || protocol_hash_bytes_are_zero(body.lane_incarnation.as_ref())
        || body.qc_mode_tag.trim().is_empty()
        || body.accepted_candidate_indices.is_empty()
        || body.accepted_candidate_indices.len() > MAX_LANE_EXECUTABLE_ENTRYPOINTS
        || body.accepted_candidate_indices.len() != body.accepted_transaction_hashes.len()
        || body.validator_set_hash_version != VALIDATOR_SET_HASH_VERSION_V1
        || validator_count == 0
        || validator_count > MAX_LANE_BLOCK_VALIDATORS
        || body.min_quorum == 0
        || body.min_quorum > body.validator_count
        || usize::try_from(body.min_quorum).ok()
            != Some(crate::sumeragi::network_topology::commit_quorum_from_len(
                validator_count,
            ))
    {
        return Err(LaneBlockVoteIngressError::InvalidBody);
    }
    Ok(())
}

fn validate_lane_block_validator_set(
    body: &LaneBlockVoteBodyV1,
    validator_set: &[PeerId],
) -> Result<(), LaneBlockQcBuildError> {
    validate_lane_block_validator_set_fields(
        body.validator_set_hash_version,
        body.validator_set_hash,
        body.validator_count,
        body.min_quorum,
        validator_set,
    )
}

fn validate_lane_block_validator_set_fields(
    validator_set_hash_version: u16,
    validator_set_hash: HashOf<Vec<PeerId>>,
    validator_count: u32,
    min_quorum: u32,
    validator_set: &[PeerId],
) -> Result<(), LaneBlockQcBuildError> {
    if validator_set.is_empty() {
        return Err(LaneBlockQcBuildError::EmptyValidatorSet);
    }
    if validator_set.len() > MAX_LANE_BLOCK_VALIDATORS {
        return Err(LaneBlockQcBuildError::ValidatorCountMismatch);
    }
    let actual_validator_count = u32::try_from(validator_set.len())
        .map_err(|_| LaneBlockQcBuildError::ValidatorCountMismatch)?;
    if actual_validator_count != validator_count {
        return Err(LaneBlockQcBuildError::ValidatorCountMismatch);
    }
    let expected_quorum = u32::try_from(crate::sumeragi::network_topology::commit_quorum_from_len(
        validator_set.len(),
    ))
    .map_err(|_| LaneBlockQcBuildError::InvalidBody)?;
    if min_quorum != expected_quorum {
        return Err(LaneBlockQcBuildError::InvalidBody);
    }
    let mut canonical = validator_set.to_vec();
    canonical.sort();
    if canonical != validator_set {
        return Err(LaneBlockQcBuildError::ValidatorSetNotCanonical);
    }
    for pair in canonical.windows(2) {
        if pair[0] == pair[1] {
            return Err(LaneBlockQcBuildError::DuplicateValidator);
        }
    }
    if validator_set_hash_version != VALIDATOR_SET_HASH_VERSION_V1
        || validator_set_hash != HashOf::new(&validator_set.to_vec())
    {
        return Err(LaneBlockQcBuildError::ValidatorSetHashMismatch);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
