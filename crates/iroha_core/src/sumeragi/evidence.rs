//! Minimal evidence validation helpers plus WSV persistence wiring.
//! This module provides helpers to construct evidence for double-votes,
//! basic commit-certificate shape checks, an in-memory deduplication store for the Sumeragi
//! actor, exact Sumeragi v2 equivocation-pair verification, and routines that
//! persist new evidence records into the world state.

use std::{
    collections::{BTreeMap, BTreeSet},
    convert::TryFrom,
    time::{SystemTime, UNIX_EPOCH},
};

#[cfg(test)]
use iroha_crypto::HashOf;
use iroha_crypto::{Algorithm, Signature};
#[cfg(test)]
use iroha_data_model::block::BlockHeader;
use iroha_data_model::{
    block::{
        consensus::{EvidenceRecord, Height, SumeragiV2EquivocationEvidence, View},
        consensus_v2 as wire_v2,
    },
    consensus::NposPenaltyAction,
    peer::PeerId,
    prelude::ChainId,
};
use mv::storage::StorageReadOnly;

use super::consensus::{
    Evidence, EvidenceKind, EvidencePayload, NPOS_TAG, PERMISSIONED_TAG, Phase, Vote, vote_preimage,
};
use crate::state::{State, WorldReadOnly};

/// Minimum expected length for BLS signatures attached to consensus votes.
///
/// Consensus validators authenticate votes with BLS-normal signatures (96 bytes). Treating this
/// as a lower bound catches truncated payloads emitted by buggy or malicious peers.
const MIN_BLS_SIGNATURE_LEN: usize = 96;

/// Maximum exact Sumeragi v2 equivocation proofs admitted by one block.
///
/// The count bound makes proof verification work predictable even when a peer
/// has accumulated a large local evidence backlog.
pub(crate) const MAX_V2_EVIDENCE_ADMISSIONS_PER_BLOCK: usize = 8;

/// Maximum aggregate Norito size of exact Sumeragi v2 equivocation proofs in
/// one block.
pub(crate) const MAX_V2_EVIDENCE_ADMISSION_BYTES: usize = 4 * 1024 * 1024;

/// Context required to cryptographically validate consensus evidence.
#[derive(Debug, Clone, Copy)]
pub struct EvidenceValidationContext<'a> {
    /// Commit topology used to resolve validator indices for signature checks.
    pub topology: &'a super::network_topology::Topology,
    /// Chain identifier bound into consensus preimages.
    pub chain_id: &'a ChainId,
    /// Consensus mode tag (permissioned or `NPoS`) for preimage separation.
    pub mode_tag: &'a str,
    /// Optional PRF seed for `NPoS` topology rotation.
    pub prf_seed: Option<[u8; 32]>,
}

/// Reconstruct the legacy signature roster for archival evidence validation.
///
/// Live Sumeragi v2 never calls this path: v2 votes carry the frozen
/// [`iroha_data_model::block::consensus_v2::HeightContext`] identity and are
/// authenticated before entering the reducer. Keeping the rotation beside the
/// archival validator prevents the retired actor from remaining a compiled
/// dependency merely to inspect historical evidence.
fn archival_topology_for_view(
    topology: &super::network_topology::Topology,
    height: u64,
    view: u64,
    mode_tag: &str,
    prf_seed: Option<[u8; 32]>,
) -> super::network_topology::Topology {
    let mut rotated = topology.clone();
    rotated.canonicalize_order();
    match mode_tag {
        PERMISSIONED_TAG => {
            if let Some(seed) = prf_seed {
                rotated.shuffle_prf(seed, height);
            }
            rotated.nth_rotation(view);
        }
        NPOS_TAG => {
            if let Some(seed) = prf_seed {
                let leader = rotated.leader_index_prf(seed, height, view);
                rotated.rotate_preserve_view_to_front(leader);
            }
        }
        _ => {}
    }
    rotated
}

fn archival_vote_signature_check(
    vote: &Vote,
    topology: &super::network_topology::Topology,
    chain_id: &ChainId,
    mode_tag: &str,
) -> Result<(), EvidenceValidationError> {
    let index =
        usize::try_from(vote.signer).map_err(|_| EvidenceValidationError::SignatureInvalid)?;
    let peer = topology
        .as_ref()
        .get(index)
        .ok_or(EvidenceValidationError::SignatureInvalid)?;
    if vote.bls_sig.is_empty() {
        return Err(EvidenceValidationError::SignatureInvalid);
    }
    let signature = match peer.public_key().try_algorithm() {
        Ok(Algorithm::Ed25519) => iroha_crypto::ed25519_parse_signature(&vote.bls_sig),
        Ok(Algorithm::MlDsa) => iroha_crypto::mldsa65_parse_signature(&vote.bls_sig),
        Ok(_) => Signature::try_from_bytes(&vote.bls_sig).map_err(iroha_crypto::Error::from),
        Err(_) => return Err(EvidenceValidationError::SignatureInvalid),
    }
    .map_err(|_| EvidenceValidationError::SignatureInvalid)?;
    signature
        .verify(peer.public_key(), &vote_preimage(chain_id, mode_tag, vote))
        .map_err(|_| EvidenceValidationError::SignatureInvalid)
}

/// Derive a deterministic deduplication key for an evidence entry.
#[must_use]
pub fn evidence_key(ev: &Evidence) -> Vec<u8> {
    let canonical = canonicalize_evidence(ev);
    evidence_key_inner(&canonical)
}

fn evidence_key_inner(ev: &Evidence) -> Vec<u8> {
    use norito::codec::Encode as _;
    let mut key = Vec::new();
    key.push(ev.kind as u8);
    key.extend_from_slice(&ev.encode());
    key
}

fn canonicalize_evidence(ev: &Evidence) -> Evidence {
    match &ev.payload {
        EvidencePayload::DoubleVote { v1, v2 } => {
            let (first, second) = canonical_vote_pair(v1, v2);
            Evidence {
                kind: ev.kind,
                payload: EvidencePayload::DoubleVote {
                    v1: first,
                    v2: second,
                },
            }
        }
        EvidencePayload::Censorship { tx_hash, receipts } => Evidence {
            kind: ev.kind,
            payload: EvidencePayload::Censorship {
                tx_hash: *tx_hash,
                receipts: canonicalize_censorship_receipts(receipts),
            },
        },
        EvidencePayload::SumeragiV2Equivocation(evidence) => Evidence {
            kind: ev.kind,
            payload: EvidencePayload::SumeragiV2Equivocation(SumeragiV2EquivocationEvidence {
                context: evidence.context.clone(),
                proofs_of_possession: evidence.proofs_of_possession.clone(),
                conflict: canonicalize_v2_conflict(&evidence.conflict),
            }),
        },
        _ => ev.clone(),
    }
}

fn canonicalize_v2_conflict(
    conflict: &wire_v2::SumeragiV2Equivocation,
) -> wire_v2::SumeragiV2Equivocation {
    use norito::codec::Encode;

    fn ordered<T: Clone + Encode>(first: &T, second: &T) -> (T, T) {
        if first.encode() <= second.encode() {
            (first.clone(), second.clone())
        } else {
            (second.clone(), first.clone())
        }
    }

    match conflict {
        wire_v2::SumeragiV2Equivocation::Proposal { first, second } => {
            let (first, second) = ordered(first, second);
            wire_v2::SumeragiV2Equivocation::Proposal { first, second }
        }
        wire_v2::SumeragiV2Equivocation::PhaseVote { first, second } => {
            let (first, second) = ordered(first, second);
            wire_v2::SumeragiV2Equivocation::PhaseVote { first, second }
        }
        wire_v2::SumeragiV2Equivocation::TimeoutVote { first, second } => {
            let (first, second) = ordered(first, second);
            wire_v2::SumeragiV2Equivocation::TimeoutVote { first, second }
        }
    }
}

/// Return an exact v2 proof with the conflicting pair in canonical order.
#[must_use]
pub(crate) fn canonicalize_v2_equivocation_evidence(
    evidence: &SumeragiV2EquivocationEvidence,
) -> SumeragiV2EquivocationEvidence {
    SumeragiV2EquivocationEvidence {
        context: evidence.context.clone(),
        proofs_of_possession: evidence.proofs_of_possession.clone(),
        conflict: canonicalize_v2_conflict(&evidence.conflict),
    }
}

/// Wrap an exact v2 proof in the durable evidence representation.
#[must_use]
pub(crate) fn canonical_v2_evidence(evidence: &SumeragiV2EquivocationEvidence) -> Evidence {
    Evidence {
        kind: EvidenceKind::SumeragiV2Equivocation,
        payload: EvidencePayload::SumeragiV2Equivocation(canonicalize_v2_equivocation_evidence(
            evidence,
        )),
    }
}

/// Return the canonical WSV key for an exact v2 equivocation proof.
#[must_use]
pub(crate) fn v2_evidence_admission_key(evidence: &SumeragiV2EquivocationEvidence) -> Vec<u8> {
    evidence_key_inner(&canonical_v2_evidence(evidence))
}

fn validate_v2_evidence_context_anchor(
    state: &State,
    evidence: &SumeragiV2EquivocationEvidence,
) -> Result<(), EvidenceValidationError> {
    let persisted = state
        .sumeragi_v2_height_context(evidence.context.height)
        .map_err(|_| EvidenceValidationError::V2AdmissionContextUnavailable)?
        .ok_or(EvidenceValidationError::V2AdmissionContextUnavailable)?;
    if persisted != evidence.context {
        return Err(EvidenceValidationError::V2AdmissionContextMismatch);
    }
    Ok(())
}

fn v2_evidence_matches_persisted_context(
    evidence: &SumeragiV2EquivocationEvidence,
    persisted: &wire_v2::HeightContext,
) -> bool {
    persisted == &evidence.context
}

/// Validate the exact v2 evidence admitted by a candidate block.
///
/// Validation is self-contained: a follower does not need to have observed or
/// persisted either conflicting artifact before receiving the candidate. The
/// embedded context is anchored to immutable committed context history.
///
/// # Errors
///
/// Returns an error for an oversized or non-canonical batch, unavailable or
/// mismatched context provenance, stale/future/replayed evidence, or any
/// structural or cryptographic proof failure.
pub(crate) fn validate_v2_evidence_admissions(
    state: &State,
    block_height: u64,
    admissions: &[SumeragiV2EquivocationEvidence],
) -> Result<Vec<Vec<u8>>, EvidenceValidationError> {
    use norito::codec::Encode as _;

    if admissions.len() > MAX_V2_EVIDENCE_ADMISSIONS_PER_BLOCK {
        return Err(EvidenceValidationError::V2AdmissionTooMany);
    }

    let total_bytes = admissions.iter().try_fold(0_usize, |total, evidence| {
        total.checked_add(evidence.encode().len())
    });
    if total_bytes.is_none_or(|size| size > MAX_V2_EVIDENCE_ADMISSION_BYTES) {
        return Err(EvidenceValidationError::V2AdmissionTooLarge);
    }

    let horizon = {
        let world = state.world_view();
        world
            .sumeragi_npos_parameters()
            .map(|params| params.evidence_horizon_blocks())
    };
    let records = state.world.consensus_evidence.view();
    let mut keys = Vec::with_capacity(admissions.len());
    let mut previous_key: Option<Vec<u8>> = None;
    for evidence in admissions {
        if &evidence.context.chain_id != state.chain_id_ref() {
            return Err(EvidenceValidationError::V2AdmissionWrongChain);
        }
        let round = v2_conflict_round(&evidence.conflict);
        if round.height >= block_height {
            return Err(EvidenceValidationError::V2AdmissionNotPrior);
        }
        if !evidence_within_configured_horizon(block_height, horizon, Some(round.height)) {
            return Err(EvidenceValidationError::V2AdmissionStale);
        }

        let canonical = canonicalize_v2_equivocation_evidence(evidence);
        if canonical != *evidence {
            return Err(EvidenceValidationError::V2AdmissionNonCanonical);
        }
        let key = v2_evidence_admission_key(evidence);
        if previous_key
            .as_ref()
            .is_some_and(|previous| previous >= &key)
        {
            return Err(EvidenceValidationError::V2AdmissionOrder);
        }
        if records
            .get(&key)
            .is_some_and(|record| record.consensus_admitted_at_height.is_some())
        {
            return Err(EvidenceValidationError::V2AdmissionAlreadyCommitted);
        }
        validate_v2_evidence_context_anchor(state, evidence)?;
        validate_v2_equivocation(evidence)?;
        previous_key = Some(key.clone());
        keys.push(key);
    }
    Ok(keys)
}

/// Reject penalty actions which consume evidence admitted by the same block.
///
/// Penalties must be derived exclusively from prior committed state so every
/// validator computes the same attachment despite asymmetric artifact gossip.
///
/// # Errors
///
/// Returns an error when a slash or evidence-applied marker references one of
/// the keys admitted by the same block.
pub(crate) fn validate_v2_admission_penalty_separation(
    admission_keys: &[Vec<u8>],
    actions: &[NposPenaltyAction],
) -> Result<(), EvidenceValidationError> {
    let conflicts = actions.iter().any(|action| {
        let evidence_key = match action {
            NposPenaltyAction::ConsensusSlash(action) => Some(&action.evidence_key),
            NposPenaltyAction::MarkConsensusEvidenceApplied(action) => Some(&action.evidence_key),
            NposPenaltyAction::VrfJail(_) | NposPenaltyAction::MarkVrfPenaltiesApplied(_) => None,
        };
        evidence_key.is_some_and(|key| admission_keys.binary_search(key).is_ok())
    });
    if conflicts {
        Err(EvidenceValidationError::V2AdmissionSameBlockPenalty)
    } else {
        Ok(())
    }
}

/// Select a canonical, bounded batch of locally pending exact v2 proofs for a
/// proposer to attach to its next candidate.
#[must_use]
pub(crate) fn pending_v2_evidence_admissions(
    state: &State,
    proposal_height: u64,
) -> Vec<SumeragiV2EquivocationEvidence> {
    use norito::codec::Encode as _;

    let horizon = {
        let world = state.world_view();
        world
            .sumeragi_npos_parameters()
            .map(|params| params.evidence_horizon_blocks())
    };
    let records = state.world.consensus_evidence.view();
    let mut persisted_contexts = BTreeMap::new();
    let mut selected = Vec::new();
    let mut selected_bytes = 0_usize;
    let mut previous_key: Option<Vec<u8>> = None;
    for (stored_key, record) in records.iter() {
        if selected.len() == MAX_V2_EVIDENCE_ADMISSIONS_PER_BLOCK {
            break;
        }
        if record.consensus_admitted_at_height.is_some()
            || record.penalty_applied
            || record.penalty_cancelled
        {
            continue;
        }
        let EvidencePayload::SumeragiV2Equivocation(evidence) = &record.evidence.payload else {
            continue;
        };
        let evidence = canonicalize_v2_equivocation_evidence(evidence);
        let round = v2_conflict_round(&evidence.conflict);
        if &evidence.context.chain_id != state.chain_id_ref()
            || round.height >= proposal_height
            || !evidence_within_configured_horizon(proposal_height, horizon, Some(round.height))
        {
            continue;
        }
        let context_anchored = persisted_contexts
            .entry(round.height)
            .or_insert_with(|| {
                state
                    .sumeragi_v2_height_context(round.height)
                    .ok()
                    .flatten()
            })
            .as_ref()
            .is_some_and(|persisted| v2_evidence_matches_persisted_context(&evidence, persisted));
        if !context_anchored || validate_v2_equivocation(&evidence).is_err() {
            continue;
        }
        let key = v2_evidence_admission_key(&evidence);
        if &key != stored_key
            || previous_key
                .as_ref()
                .is_some_and(|previous| previous >= &key)
        {
            continue;
        }
        let encoded_len = evidence.encode().len();
        let Some(next_bytes) = selected_bytes.checked_add(encoded_len) else {
            continue;
        };
        if next_bytes > MAX_V2_EVIDENCE_ADMISSION_BYTES {
            continue;
        }
        selected.push(evidence);
        selected_bytes = next_bytes;
        previous_key = Some(key);
    }
    drop(records);
    selected
}

fn canonicalize_censorship_receipts(
    receipts: &[iroha_data_model::transaction::TransactionSubmissionReceipt],
) -> Vec<iroha_data_model::transaction::TransactionSubmissionReceipt> {
    use norito::codec::Encode as _;
    let mut keyed: Vec<_> = receipts
        .iter()
        .cloned()
        .map(|receipt| (receipt.encode(), receipt))
        .collect();
    keyed.sort_by(|(left, _), (right, _)| left.cmp(right));
    keyed.into_iter().map(|(_, receipt)| receipt).collect()
}

fn double_vote_kind_for_phases(first: Phase, second: Phase) -> Option<EvidenceKind> {
    match (first, second) {
        (Phase::Prepare, Phase::Prepare) => Some(EvidenceKind::DoublePrepare),
        (Phase::Commit, Phase::Commit | Phase::Prepare) | (Phase::Prepare, Phase::Commit) => {
            // Cross-phase equivocation in the same round is treated as a commit double-vote since
            // the validator advanced while committing to conflicting blocks.
            Some(EvidenceKind::DoubleCommit)
        }
        _ => None,
    }
}

fn canonical_vote_pair(v1: &Vote, v2: &Vote) -> (Vote, Vote) {
    let left = (
        v1.phase as u8,
        v1.block_hash.as_ref(),
        v1.parent_state_root,
        v1.post_state_root,
    );
    let right = (
        v2.phase as u8,
        v2.block_hash.as_ref(),
        v2.parent_state_root,
        v2.post_state_root,
    );
    if left <= right {
        (v1.clone(), v2.clone())
    } else {
        (v2.clone(), v1.clone())
    }
}

/// Check for a double-vote: same validator at the same height/view/epoch on conflicting blocks.
pub fn check_double_vote(v1: &Vote, v2: &Vote) -> Option<Evidence> {
    if v1.height == v2.height
        && v1.view == v2.view
        && v1.epoch == v2.epoch
        && v1.signer == v2.signer
    {
        let conflicts = if v1.block_hash != v2.block_hash {
            true
        } else if v1.phase == Phase::Commit && v2.phase == Phase::Commit {
            v1.parent_state_root != v2.parent_state_root || v1.post_state_root != v2.post_state_root
        } else {
            false
        };
        if conflicts {
            let (first, second) = canonical_vote_pair(v1, v2);
            return double_vote_kind_for_phases(first.phase, second.phase).map(|kind| Evidence {
                kind,
                payload: EvidencePayload::DoubleVote {
                    v1: first,
                    v2: second,
                },
            });
        }
        None
    } else {
        None
    }
}

fn signer_peer_for_vote(
    vote: &Vote,
    context: &EvidenceValidationContext<'_>,
) -> Result<PeerId, EvidenceValidationError> {
    let signature_topology = archival_topology_for_view(
        context.topology,
        vote.height,
        vote.view,
        context.mode_tag,
        context.prf_seed,
    );
    usize::try_from(vote.signer)
        .ok()
        .and_then(|idx| signature_topology.as_ref().get(idx).cloned())
        .ok_or(EvidenceValidationError::SignerMismatch)
}

#[cfg(test)]
fn check_double_vote_with_context(
    v1: &Vote,
    v2: &Vote,
    context: &EvidenceValidationContext<'_>,
) -> Option<Evidence> {
    if v1.height != v2.height || v1.view != v2.view || v1.epoch != v2.epoch {
        return None;
    }
    let peer_a = signer_peer_for_vote(v1, context).ok()?;
    let peer_b = signer_peer_for_vote(v2, context).ok()?;
    if peer_a != peer_b {
        return None;
    }
    let conflicts = if v1.block_hash != v2.block_hash {
        true
    } else if v1.phase == Phase::Commit && v2.phase == Phase::Commit {
        v1.parent_state_root != v2.parent_state_root || v1.post_state_root != v2.post_state_root
    } else {
        false
    };
    if !conflicts {
        return None;
    }
    let (first, second) = canonical_vote_pair(v1, v2);
    double_vote_kind_for_phases(first.phase, second.phase).map(|kind| Evidence {
        kind,
        payload: EvidencePayload::DoubleVote {
            v1: first,
            v2: second,
        },
    })
}

/// Simple in-memory evidence store to deduplicate by a deterministic key.
#[derive(Default)]
#[cfg(test)]
pub struct EvidenceStore {
    // Deterministic key set of evidence entries (for quick membership and count)
    seen: BTreeSet<Vec<u8>>, // keys are hashed payloads
    // Optional payload map for audit/listing
    entries: BTreeMap<Vec<u8>, Evidence>,
}

#[cfg(test)]
impl EvidenceStore {
    fn new() -> Self {
        Self {
            seen: BTreeSet::new(),
            entries: BTreeMap::new(),
        }
    }

    /// Insert evidence if unseen. Returns true if newly inserted.
    fn insert(&mut self, ev: &Evidence, context: &EvidenceValidationContext<'_>) -> bool {
        let canonical = canonicalize_evidence(ev);
        if validate_evidence(&canonical, context).is_err() {
            return false;
        }
        let key = evidence_key_inner(&canonical);
        if self.seen.insert(key.clone()) {
            self.entries.insert(key, canonical);
            true
        } else {
            false
        }
    }
}

/// Persist an [`EvidenceRecord`] into the world state if unseen.
///
/// Returns `true` when the supplied evidence was newly inserted, `false`
/// when an identical entry already exists in storage.
pub fn persist_record(
    state: &State,
    evidence: &Evidence,
    context: &EvidenceValidationContext<'_>,
) -> bool {
    let canonical = canonicalize_evidence(evidence);
    if validate_evidence(&canonical, context).is_err() {
        return false;
    }
    persist_validated_record(state, canonical)
}

/// Validate and durably persist exact Sumeragi v2 equivocation artifacts.
///
/// The caller supplies the immutable context and PoPs recovered from the
/// trusted context store. They are copied into the record only after the full
/// pair passes structural, roster, PoP, and individual-signature validation.
/// A canonical WSV key makes exact replay and swapped-pair replay idempotent.
#[cfg(test)]
pub(crate) fn persist_sumeragi_v2_equivocation(
    state: &State,
    context: &wire_v2::HeightContext,
    proofs_of_possession: &[Vec<u8>],
    conflict: wire_v2::SumeragiV2Equivocation,
) -> Result<bool, EvidenceValidationError> {
    let payload = SumeragiV2EquivocationEvidence {
        context: context.clone(),
        proofs_of_possession: proofs_of_possession.to_vec(),
        conflict,
    };
    validate_v2_equivocation(&payload)?;
    let canonical = canonicalize_evidence(&Evidence {
        kind: EvidenceKind::SumeragiV2Equivocation,
        payload: EvidencePayload::SumeragiV2Equivocation(payload),
    });
    Ok(persist_validated_record(state, canonical))
}

fn persist_validated_record(state: &State, canonical: Evidence) -> bool {
    let fallback_height = u64::try_from(state.committed_height()).unwrap_or(0);
    let horizon = {
        let world = state.world_view();
        world
            .sumeragi_npos_parameters()
            .map(|params| params.evidence_horizon_blocks())
    };
    let key = evidence_key_inner(&canonical);
    let view = state.world.consensus_evidence.view();
    if view.get(&key).is_some() {
        return false;
    }
    drop(view);

    let (subject_height, subject_view) = evidence_subject_height_view(&canonical);
    if !evidence_within_configured_horizon(fallback_height, horizon, subject_height) {
        return false;
    }
    let recorded_at_height = subject_height.unwrap_or(fallback_height);
    let recorded_at_view = subject_view.unwrap_or_default();
    let recorded_at_ms = current_unix_ms();

    let record = EvidenceRecord {
        evidence: canonical,
        recorded_at_height,
        recorded_at_view,
        recorded_at_ms,
        penalty_applied: false,
        penalty_cancelled: false,
        penalty_cancelled_at_height: None,
        penalty_applied_at_height: None,
        consensus_admitted_at_height: None,
    };

    let mut block = state.world.consensus_evidence.block();
    block.insert(key, record);
    block.commit();
    true
}

/// Detect and persist a double-vote in isolated archival-evidence tests.
///
/// Returns `true` when evidence was newly recorded (store + WSV), `false` otherwise.
#[cfg(test)]
pub fn record_double_vote(
    store: &mut EvidenceStore,
    state: &State,
    previous: &Vote,
    current: &Vote,
    context: &EvidenceValidationContext<'_>,
) -> bool {
    let Some(evidence) = check_double_vote_with_context(previous, current, context) else {
        return false;
    };
    if !store.insert(&evidence, context) {
        return false;
    }

    persist_record(state, &evidence, context)
}

/// Extract the height/view referenced by consensus evidence, when present.
pub fn evidence_subject_height_view(evidence: &Evidence) -> (Option<Height>, Option<View>) {
    match &evidence.payload {
        EvidencePayload::DoubleVote { v1, .. } => (Some(v1.height), Some(v1.view)),
        EvidencePayload::InvalidQc { certificate, .. } => {
            (Some(certificate.height), Some(certificate.view))
        }
        EvidencePayload::InvalidProposal { proposal, .. } => {
            (Some(proposal.header.height), Some(proposal.header.view))
        }
        EvidencePayload::Censorship { receipts, .. } => {
            let height = receipts
                .iter()
                .map(|receipt| receipt.payload.submitted_at_height)
                .max();
            (height, None)
        }
        EvidencePayload::SumeragiV2Equivocation(evidence) => {
            let round = v2_conflict_round(&evidence.conflict);
            (Some(round.height), Some(round.view))
        }
    }
}

#[cfg(test)]
fn evidence_block_refs(evidence: &Evidence) -> Vec<(u64, HashOf<BlockHeader>)> {
    let mut refs = Vec::new();
    match &evidence.payload {
        EvidencePayload::DoubleVote { v1, v2 } => {
            refs.push((v1.height, v1.block_hash));
            if v2.block_hash != v1.block_hash {
                refs.push((v2.height, v2.block_hash));
            }
        }
        EvidencePayload::InvalidQc { certificate, .. } => {
            refs.push((certificate.height, certificate.subject_block_hash));
        }
        EvidencePayload::SumeragiV2Equivocation(evidence) => match &evidence.conflict {
            wire_v2::SumeragiV2Equivocation::Proposal { first, second } => {
                refs.push((first.round.height, first.subject.block_hash));
                if first.subject.block_hash != second.subject.block_hash {
                    refs.push((second.round.height, second.subject.block_hash));
                }
            }
            wire_v2::SumeragiV2Equivocation::PhaseVote { first, second } => {
                refs.push((first.round.height, first.subject.block_hash));
                if first.subject.block_hash != second.subject.block_hash {
                    refs.push((second.round.height, second.subject.block_hash));
                }
            }
            wire_v2::SumeragiV2Equivocation::TimeoutVote { .. } => {}
        },
        EvidencePayload::InvalidProposal { .. } | EvidencePayload::Censorship { .. } => {}
    }
    refs
}

fn v2_conflict_round(conflict: &wire_v2::SumeragiV2Equivocation) -> wire_v2::ConsensusRound {
    match conflict {
        wire_v2::SumeragiV2Equivocation::Proposal { first, .. } => first.round,
        wire_v2::SumeragiV2Equivocation::PhaseVote { first, .. } => first.round,
        wire_v2::SumeragiV2Equivocation::TimeoutVote { first, .. } => first.round,
    }
}

fn current_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(0)
}

fn evidence_within_configured_horizon(
    current_height: u64,
    horizon: Option<u64>,
    subject_height: Option<u64>,
) -> bool {
    let Some(horizon) = horizon else { return true };
    if horizon == 0 {
        return true;
    }
    let reference = subject_height.unwrap_or(current_height);
    let lower_bound = current_height.saturating_sub(horizon);
    reference >= lower_bound
}

/// Errors returned by [`validate_evidence`] when the supplied [`Evidence`] fails basic
/// structural consistency checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvidenceValidationError {
    /// Evidence validation was requested under a retired or unknown signature domain.
    UnsupportedModeTag,
    /// Invalid-QC claims have no typed self-verifying proof in protocol v1.
    UnverifiableInvalidQc,
    /// Invalid-proposal claims have no typed self-verifying proof in protocol v1.
    UnverifiableInvalidProposal,
    /// [`EvidenceKind`] does not match the payload variant.
    KindPayloadMismatch,
    /// Double-vote evidence carries votes for mismatched phases.
    PhaseMismatch,
    /// Double-vote evidence carries votes for different block heights.
    HeightMismatch,
    /// Double-vote evidence carries votes from different consensus views.
    ViewMismatch,
    /// Double-vote evidence carries votes for different epochs.
    EpochMismatch,
    /// Double-vote evidence carries votes signed by different validators.
    SignerMismatch,
    /// Double-vote evidence references the same block hash for both votes.
    BlockHashMatch,
    /// Double-vote evidence phase disagrees with its [`EvidenceKind`].
    PhaseKindMismatch,
    /// Evidence references votes that lack the expected BLS signature payload.
    SignatureMissing,
    /// Evidence references votes whose signatures appear truncated or forged.
    SignatureTruncated,
    /// Evidence references votes whose signatures fail cryptographic verification.
    SignatureInvalid,
    /// Censorship evidence carries no receipts.
    ReceiptMissing,
    /// Censorship evidence receipts refer to different transaction hashes.
    ReceiptTxHashMismatch,
    /// Censorship evidence receipts are signed by non-validators.
    ReceiptSignerOutOfTopology,
    /// Censorship evidence receipt signature verification failed.
    ReceiptSignatureInvalid,
    /// Censorship evidence does not meet the f + 1 receipt threshold.
    ReceiptQuorumMissing,
    /// Embedded Sumeragi v2 height context is structurally invalid.
    V2ContextInvalid,
    /// Sumeragi v2 evidence PoPs are not aligned with the frozen roster.
    V2ProofCountMismatch,
    /// A Sumeragi v2 voting key is not BLS-normal.
    V2NonBlsValidator,
    /// A Sumeragi v2 roster proof of possession is invalid.
    V2ProofOfPossessionInvalid,
    /// One Sumeragi v2 artifact is invalid under the embedded context.
    V2ArtifactInvalid,
    /// Sumeragi v2 artifacts target different rounds or phases.
    V2RoundMismatch,
    /// Sumeragi v2 artifacts name different signers.
    V2SignerMismatch,
    /// The two Sumeragi v2 artifacts make the same signed statement.
    V2ArtifactsDoNotConflict,
    /// A Sumeragi v2 individual or aggregate signature is invalid.
    V2SignatureInvalid,
    /// This build cannot verify mandatory Sumeragi v2 BLS material.
    V2CryptographyUnavailable,
    /// A candidate carries more exact v2 proofs than one block may admit.
    V2AdmissionTooMany,
    /// A candidate's exact v2 proof batch exceeds the aggregate byte bound.
    V2AdmissionTooLarge,
    /// A candidate's exact v2 proof is bound to another chain.
    V2AdmissionWrongChain,
    /// The deterministic v2 context history needed to anchor a proof is absent.
    V2AdmissionContextUnavailable,
    /// A proof's embedded context differs from committed v2 context history.
    V2AdmissionContextMismatch,
    /// A candidate tries to admit evidence from its own or a future height.
    V2AdmissionNotPrior,
    /// A candidate tries to admit evidence outside the configured horizon.
    V2AdmissionStale,
    /// A candidate's exact v2 proof does not use canonical pair ordering.
    V2AdmissionNonCanonical,
    /// Exact v2 admissions are duplicated or not in increasing key order.
    V2AdmissionOrder,
    /// Exact v2 evidence was already admitted by a prior committed block.
    V2AdmissionAlreadyCommitted,
    /// A candidate tries to admit and penalize exact v2 evidence atomically.
    V2AdmissionSameBlockPenalty,
}

impl std::fmt::Display for EvidenceValidationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use EvidenceValidationError::*;
        let msg = match self {
            UnsupportedModeTag => "evidence uses an unsupported consensus mode tag",
            UnverifiableInvalidQc => "invalid-QC evidence lacks a typed self-verifying proof",
            UnverifiableInvalidProposal => {
                "invalid-proposal evidence lacks a typed self-verifying proof"
            }
            KindPayloadMismatch => "evidence kind does not match payload variant",
            PhaseMismatch => "double-vote evidence phases must match",
            HeightMismatch => "double-vote evidence heights must match",
            ViewMismatch => "double-vote evidence views must match",
            EpochMismatch => "double-vote evidence epochs must match",
            SignerMismatch => "double-vote evidence signers must match",
            BlockHashMatch => "double-vote evidence must reference distinct block hashes",
            PhaseKindMismatch => "double-vote evidence phase disagrees with its kind",
            SignatureMissing => "consensus vote BLS signature payload missing",
            SignatureTruncated => "consensus vote BLS signature payload truncated or forged",
            SignatureInvalid => "consensus vote BLS signature verification failed",
            ReceiptMissing => "censorship evidence must include receipts",
            ReceiptTxHashMismatch => "censorship evidence receipts must match the tx hash",
            ReceiptSignerOutOfTopology => "censorship evidence signer not in topology",
            ReceiptSignatureInvalid => "censorship evidence receipt signature invalid",
            ReceiptQuorumMissing => "censorship evidence below f + 1 receipt threshold",
            V2ContextInvalid => "Sumeragi v2 evidence height context is invalid",
            V2ProofCountMismatch => {
                "Sumeragi v2 evidence PoP count does not match the frozen roster"
            }
            V2NonBlsValidator => "Sumeragi v2 evidence roster contains a non-BLS validator",
            V2ProofOfPossessionInvalid => {
                "Sumeragi v2 evidence contains an invalid proof of possession"
            }
            V2ArtifactInvalid => "Sumeragi v2 evidence contains an invalid artifact",
            V2RoundMismatch => "Sumeragi v2 evidence artifacts target different slots",
            V2SignerMismatch => "Sumeragi v2 evidence artifacts have different signers",
            V2ArtifactsDoNotConflict => {
                "Sumeragi v2 evidence artifacts do not make conflicting statements"
            }
            V2SignatureInvalid => "Sumeragi v2 evidence signature verification failed",
            V2CryptographyUnavailable => {
                "Sumeragi v2 evidence requires unavailable BLS verification support"
            }
            V2AdmissionTooMany => "too many Sumeragi v2 evidence admissions in one block",
            V2AdmissionTooLarge => "Sumeragi v2 evidence admission batch exceeds byte limit",
            V2AdmissionWrongChain => "Sumeragi v2 evidence admission belongs to another chain",
            V2AdmissionContextUnavailable => {
                "committed Sumeragi v2 context history is unavailable for evidence admission"
            }
            V2AdmissionContextMismatch => {
                "Sumeragi v2 evidence context differs from committed context history"
            }
            V2AdmissionNotPrior => {
                "Sumeragi v2 evidence admission must precede the admitting block"
            }
            V2AdmissionStale => "Sumeragi v2 evidence admission is outside the evidence horizon",
            V2AdmissionNonCanonical => {
                "Sumeragi v2 evidence admission has non-canonical artifact order"
            }
            V2AdmissionOrder => {
                "Sumeragi v2 evidence admissions are duplicated or not canonically ordered"
            }
            V2AdmissionAlreadyCommitted => {
                "Sumeragi v2 evidence was already admitted by a committed block"
            }
            V2AdmissionSameBlockPenalty => {
                "Sumeragi v2 evidence cannot be admitted and penalized in the same block"
            }
        };
        write!(f, "{msg}")
    }
}

impl std::error::Error for EvidenceValidationError {}

/// Ensure that [`Evidence`] metadata and attached signatures remain consistent.
///
/// This routine enforces invariants that malicious peers could violate by crafting
/// forged payloads (e.g., mismatching the [`EvidenceKind`] with its payload variant,
/// mixing votes from different heights/views/epochs, or attaching invalid signatures).
/// Downstream consumers expect those invariants to hold when persisting slashing material.
/// Protocol v1 accepts only objectively self-verifying double-vote and censorship
/// claims. Free-form invalid-QC and invalid-proposal assertions fail closed until
/// their wire variants carry typed proofs that independently establish invalidity.
///
/// # Errors
///
/// Returns [`EvidenceValidationError`] when the provided evidence violates one of the
/// invariants (kind/payload mismatch, inconsistent heights/views, or invalid signatures).
pub fn validate_evidence(
    evidence: &Evidence,
    context: &EvidenceValidationContext<'_>,
) -> Result<(), EvidenceValidationError> {
    if !matches!(context.mode_tag, PERMISSIONED_TAG | NPOS_TAG) {
        return Err(EvidenceValidationError::UnsupportedModeTag);
    }
    match (&evidence.kind, &evidence.payload) {
        (
            EvidenceKind::DoublePrepare | EvidenceKind::DoubleCommit,
            EvidencePayload::DoubleVote { v1, v2 },
        ) => validate_double_vote(evidence.kind, v1, v2, context),
        (EvidenceKind::InvalidQc, EvidencePayload::InvalidQc { .. }) => {
            Err(EvidenceValidationError::UnverifiableInvalidQc)
        }
        (EvidenceKind::InvalidProposal, EvidencePayload::InvalidProposal { .. }) => {
            Err(EvidenceValidationError::UnverifiableInvalidProposal)
        }
        (EvidenceKind::Censorship, EvidencePayload::Censorship { tx_hash, receipts }) => {
            validate_censorship(tx_hash, receipts, context)
        }
        (
            EvidenceKind::SumeragiV2Equivocation,
            EvidencePayload::SumeragiV2Equivocation(evidence),
        ) => {
            if &evidence.context.chain_id != context.chain_id {
                return Err(EvidenceValidationError::V2ContextInvalid);
            }
            let trusted_roster = context.topology.as_ref();
            if trusted_roster.len() != evidence.context.roster.len()
                || trusted_roster
                    .iter()
                    .zip(&evidence.context.roster)
                    .any(|(trusted, embedded)| trusted != &embedded.validator)
            {
                return Err(EvidenceValidationError::V2ContextInvalid);
            }
            validate_v2_equivocation(evidence)
        }
        _ => Err(EvidenceValidationError::KindPayloadMismatch),
    }
}

fn validate_vote_signatures(
    v1: &Vote,
    v2: &Vote,
    context: &EvidenceValidationContext<'_>,
) -> Result<(), EvidenceValidationError> {
    let signature_topology_v1 = archival_topology_for_view(
        context.topology,
        v1.height,
        v1.view,
        context.mode_tag,
        context.prf_seed,
    );
    let signature_topology_v2 = archival_topology_for_view(
        context.topology,
        v2.height,
        v2.view,
        context.mode_tag,
        context.prf_seed,
    );
    archival_vote_signature_check(
        v1,
        &signature_topology_v1,
        context.chain_id,
        context.mode_tag,
    )
    .map_err(|_| EvidenceValidationError::SignatureInvalid)?;
    archival_vote_signature_check(
        v2,
        &signature_topology_v2,
        context.chain_id,
        context.mode_tag,
    )
    .map_err(|_| EvidenceValidationError::SignatureInvalid)?;
    Ok(())
}

fn validate_double_vote(
    kind: EvidenceKind,
    v1: &Vote,
    v2: &Vote,
    context: &EvidenceValidationContext<'_>,
) -> Result<(), EvidenceValidationError> {
    if v1.bls_sig.is_empty() || v2.bls_sig.is_empty() {
        return Err(EvidenceValidationError::SignatureMissing);
    }
    if v1.bls_sig.len() < MIN_BLS_SIGNATURE_LEN || v2.bls_sig.len() < MIN_BLS_SIGNATURE_LEN {
        return Err(EvidenceValidationError::SignatureTruncated);
    }
    let Some(expected_kind) = double_vote_kind_for_phases(v1.phase, v2.phase) else {
        return Err(EvidenceValidationError::PhaseMismatch);
    };
    if v1.height != v2.height {
        return Err(EvidenceValidationError::HeightMismatch);
    }
    if v1.view != v2.view {
        return Err(EvidenceValidationError::ViewMismatch);
    }
    if v1.epoch != v2.epoch {
        return Err(EvidenceValidationError::EpochMismatch);
    }
    if signer_peer_for_vote(v1, context)? != signer_peer_for_vote(v2, context)? {
        return Err(EvidenceValidationError::SignerMismatch);
    }
    let block_hash_conflict = v1.block_hash != v2.block_hash;
    let root_conflict = v1.phase == Phase::Commit
        && v2.phase == Phase::Commit
        && (v1.parent_state_root != v2.parent_state_root
            || v1.post_state_root != v2.post_state_root);
    if !block_hash_conflict && !root_conflict {
        return Err(EvidenceValidationError::BlockHashMatch);
    }

    match (kind, expected_kind) {
        (EvidenceKind::DoublePrepare, EvidenceKind::DoublePrepare)
        | (EvidenceKind::DoubleCommit, EvidenceKind::DoubleCommit) => {
            validate_vote_signatures(v1, v2, context)?;
            Ok(())
        }
        (EvidenceKind::DoublePrepare, EvidenceKind::DoubleCommit)
        | (EvidenceKind::DoubleCommit, EvidenceKind::DoublePrepare) => {
            Err(EvidenceValidationError::PhaseKindMismatch)
        }
        _ => Err(EvidenceValidationError::KindPayloadMismatch),
    }
}

fn validate_censorship(
    tx_hash: &iroha_crypto::HashOf<iroha_data_model::transaction::SignedTransaction>,
    receipts: &[iroha_data_model::transaction::TransactionSubmissionReceipt],
    context: &EvidenceValidationContext<'_>,
) -> Result<(), EvidenceValidationError> {
    if receipts.is_empty() {
        return Err(EvidenceValidationError::ReceiptMissing);
    }
    let required = context.topology.min_votes_for_view_change();
    let mut unique = BTreeSet::new();
    for receipt in receipts {
        if &receipt.payload.tx_hash != tx_hash {
            return Err(EvidenceValidationError::ReceiptTxHashMismatch);
        }
        if context.topology.position(&receipt.payload.signer).is_none() {
            return Err(EvidenceValidationError::ReceiptSignerOutOfTopology);
        }
        receipt
            .verify()
            .map_err(|_| EvidenceValidationError::ReceiptSignatureInvalid)?;
        unique.insert(receipt.payload.signer.clone());
    }
    if unique.len() < required {
        return Err(EvidenceValidationError::ReceiptQuorumMissing);
    }
    Ok(())
}

pub(crate) fn validate_v2_equivocation(
    evidence: &SumeragiV2EquivocationEvidence,
) -> Result<(), EvidenceValidationError> {
    let context = &evidence.context;
    context
        .validate()
        .map_err(|_| EvidenceValidationError::V2ContextInvalid)?;
    validate_v2_roster_proofs(context, &evidence.proofs_of_possession)?;

    match &evidence.conflict {
        wire_v2::SumeragiV2Equivocation::Proposal { first, second } => {
            first
                .validate(context)
                .and_then(|()| second.validate(context))
                .map_err(|_| EvidenceValidationError::V2ArtifactInvalid)?;
            if first.round != second.round {
                return Err(EvidenceValidationError::V2RoundMismatch);
            }
            if first.proposer != second.proposer {
                return Err(EvidenceValidationError::V2SignerMismatch);
            }
            if first.subject == second.subject && first.manifest == second.manifest {
                return Err(EvidenceValidationError::V2ArtifactsDoNotConflict);
            }
            verify_v2_proposal_justification(
                context,
                &evidence.proofs_of_possession,
                &first.justification,
            )?;
            verify_v2_proposal_justification(
                context,
                &evidence.proofs_of_possession,
                &second.justification,
            )?;
            verify_v2_individual_signature(
                context,
                first.proposer,
                &first.signature,
                &first.signature_preimage(),
            )?;
            verify_v2_individual_signature(
                context,
                second.proposer,
                &second.signature,
                &second.signature_preimage(),
            )
        }
        wire_v2::SumeragiV2Equivocation::PhaseVote { first, second } => {
            first
                .validate(context)
                .and_then(|()| second.validate(context))
                .map_err(|_| EvidenceValidationError::V2ArtifactInvalid)?;
            if first.round != second.round || first.phase != second.phase {
                return Err(EvidenceValidationError::V2RoundMismatch);
            }
            if first.signer != second.signer {
                return Err(EvidenceValidationError::V2SignerMismatch);
            }
            if first.proposal_round == second.proposal_round
                && first.subject == second.subject
                && first.execution_commitment == second.execution_commitment
            {
                return Err(EvidenceValidationError::V2ArtifactsDoNotConflict);
            }
            verify_v2_individual_signature(
                context,
                first.signer,
                &first.signature,
                &first.signature_preimage(),
            )?;
            verify_v2_individual_signature(
                context,
                second.signer,
                &second.signature,
                &second.signature_preimage(),
            )
        }
        wire_v2::SumeragiV2Equivocation::TimeoutVote { first, second } => {
            first
                .validate(context)
                .and_then(|()| second.validate(context))
                .map_err(|_| EvidenceValidationError::V2ArtifactInvalid)?;
            if first.round != second.round {
                return Err(EvidenceValidationError::V2RoundMismatch);
            }
            if first.signer != second.signer {
                return Err(EvidenceValidationError::V2SignerMismatch);
            }
            if first
                .highest_prepare_qc
                .as_ref()
                .map(wire_v2::QuorumCertificate::as_ref)
                == second
                    .highest_prepare_qc
                    .as_ref()
                    .map(wire_v2::QuorumCertificate::as_ref)
            {
                return Err(EvidenceValidationError::V2ArtifactsDoNotConflict);
            }
            if let Some(certificate) = &first.highest_prepare_qc {
                verify_v2_quorum_certificate(context, &evidence.proofs_of_possession, certificate)?;
            }
            if let Some(certificate) = &second.highest_prepare_qc {
                verify_v2_quorum_certificate(context, &evidence.proofs_of_possession, certificate)?;
            }
            verify_v2_individual_signature(
                context,
                first.signer,
                &first.signature,
                &first.signature_preimage(),
            )?;
            verify_v2_individual_signature(
                context,
                second.signer,
                &second.signature,
                &second.signature_preimage(),
            )
        }
    }
}

fn validate_v2_roster_proofs(
    context: &wire_v2::HeightContext,
    proofs_of_possession: &[Vec<u8>],
) -> Result<(), EvidenceValidationError> {
    if proofs_of_possession.len() != context.roster.len() {
        return Err(EvidenceValidationError::V2ProofCountMismatch);
    }
    #[cfg(not(feature = "bls"))]
    {
        let _ = (context, proofs_of_possession);
        Err(EvidenceValidationError::V2CryptographyUnavailable)
    }
    #[cfg(feature = "bls")]
    {
        for (entry, proof) in context.roster.iter().zip(proofs_of_possession) {
            if entry.validator.public_key().try_algorithm() != Ok(Algorithm::BlsNormal) {
                return Err(EvidenceValidationError::V2NonBlsValidator);
            }
            iroha_crypto::bls_normal_pop_verify(entry.validator.public_key(), proof)
                .map_err(|_| EvidenceValidationError::V2ProofOfPossessionInvalid)?;
        }
        Ok(())
    }
}

fn verify_v2_individual_signature(
    context: &wire_v2::HeightContext,
    signer: wire_v2::ValidatorIndex,
    signature: &[u8],
    preimage: &[u8],
) -> Result<(), EvidenceValidationError> {
    let index = usize::try_from(signer)
        .ok()
        .filter(|index| *index < context.roster.len())
        .ok_or(EvidenceValidationError::V2SignerMismatch)?;
    let signature = Signature::try_from_bytes(signature)
        .map_err(|_| EvidenceValidationError::V2SignatureInvalid)?;
    signature
        .verify(context.roster[index].validator.public_key(), preimage)
        .map_err(|_| EvidenceValidationError::V2SignatureInvalid)
}

fn verify_v2_proposal_justification(
    context: &wire_v2::HeightContext,
    proofs_of_possession: &[Vec<u8>],
    justification: &wire_v2::ProposalJustification,
) -> Result<(), EvidenceValidationError> {
    match justification {
        wire_v2::ProposalJustification::ParentCommit(_) => {
            // The current context already binds the semantic parent decision.
            // Its aggregate was verified against the parent context before
            // this immutable context record was persisted.
            Ok(())
        }
        wire_v2::ProposalJustification::Timeout(timeout) => {
            verify_v2_timeout_certificate(
                context,
                proofs_of_possession,
                &timeout.timeout_certificate,
            )?;
            if let Some(certificate) = &timeout.highest_prepare_qc {
                verify_v2_quorum_certificate(context, proofs_of_possession, certificate)?;
            }
            Ok(())
        }
    }
}

fn verify_v2_quorum_certificate(
    context: &wire_v2::HeightContext,
    proofs_of_possession: &[Vec<u8>],
    certificate: &wire_v2::QuorumCertificate,
) -> Result<(), EvidenceValidationError> {
    certificate
        .validate(context)
        .map_err(|_| EvidenceValidationError::V2ArtifactInvalid)?;
    let signer = certificate
        .signers
        .first()
        .copied()
        .ok_or(EvidenceValidationError::V2ArtifactInvalid)?;
    let preimage = certificate
        .signer_preimage(context, signer)
        .map_err(|_| EvidenceValidationError::V2ArtifactInvalid)?;
    verify_v2_aggregate_signature(
        context,
        proofs_of_possession,
        &certificate.signers,
        &certificate.aggregate_signature,
        &preimage,
    )
}

fn verify_v2_timeout_certificate(
    context: &wire_v2::HeightContext,
    proofs_of_possession: &[Vec<u8>],
    certificate: &wire_v2::TimeoutCertificate,
) -> Result<(), EvidenceValidationError> {
    certificate
        .validate(context)
        .map_err(|_| EvidenceValidationError::V2ArtifactInvalid)?;
    for group in &certificate.groups {
        if let Some(highest) = &group.highest_prepare_qc {
            verify_v2_quorum_certificate(context, proofs_of_possession, highest)?;
        }
        let signer = group
            .signers
            .first()
            .copied()
            .ok_or(EvidenceValidationError::V2ArtifactInvalid)?;
        let preimage = wire_v2::TimeoutVote {
            round: certificate.round,
            highest_prepare_qc: group.highest_prepare_qc.clone(),
            signer,
            signature: Vec::new(),
        }
        .signature_preimage();
        verify_v2_aggregate_signature(
            context,
            proofs_of_possession,
            &group.signers,
            &group.aggregate_signature,
            &preimage,
        )?;
    }
    Ok(())
}

fn verify_v2_aggregate_signature(
    context: &wire_v2::HeightContext,
    proofs_of_possession: &[Vec<u8>],
    signers: &[wire_v2::ValidatorIndex],
    aggregate_signature: &[u8],
    preimage: &[u8],
) -> Result<(), EvidenceValidationError> {
    let mut public_keys = Vec::with_capacity(signers.len());
    let mut proofs = Vec::with_capacity(signers.len());
    for signer in signers {
        let index = usize::try_from(*signer)
            .ok()
            .filter(|index| *index < context.roster.len())
            .ok_or(EvidenceValidationError::V2SignerMismatch)?;
        public_keys.push(context.roster[index].validator.public_key());
        proofs.push(proofs_of_possession[index].as_slice());
    }
    #[cfg(feature = "bls")]
    {
        iroha_crypto::bls_normal_verify_preaggregated_same_message(
            preimage,
            aggregate_signature,
            &public_keys,
            &proofs,
        )
        .map_err(|_| EvidenceValidationError::V2SignatureInvalid)
    }
    #[cfg(not(feature = "bls"))]
    {
        let _ = (public_keys, proofs, aggregate_signature, preimage);
        Err(EvidenceValidationError::V2CryptographyUnavailable)
    }
}

#[cfg(test)]
mod tests;
