//! Committee-side verification of one priced leg before its Prepare vote.
//!
//! A member of one leg's committee receives the shared evidence object, which
//! both committees receive alike (both leg statements, the ledger swap
//! statement and the APX1 proof wire), and the local object of its own leg
//! (its leg statement, its APZ1 proof and its delta). Against one committed
//! State view it then checks, cheapest first and proofs last
//! (`SWAP_LEDGER_DESIGN.md` section 4, "Before a Prepare vote"):
//!
//! 1. the manifest's own bindings, the network, sponsor, admission window,
//!    swap pool and configuration, the recomputed statement digest `S`, the
//!    pool head, both routes and committees, and the member's place in the
//!    committee of its leg;
//! 2. the address and bounds of the shared object, both shared statements'
//!    shapes and bindings to the bundle, their legs, fee and reimbursement
//!    terms, network, context and expiry, and their digests against the
//!    manifest; the local statement byte for byte against the shared one, the
//!    local delta against both and its proof digest against the local APZ1
//!    wire;
//! 3. each role's slot-zero pair against the swap statement, the shared swap
//!    statement against the manifest, and the proof digest `P`;
//! 4. the local leg's retained anchor, freshness, replay state, recipients
//!    and ability to append at the current note frontier;
//! 5. the APX1 wire against the resolved swap statement, then the APZ1 proof
//!    of the local leg. Only the native signer can reuse this store's
//!    successful check of the identical pair at this height. The public
//!    verifier always performs both cryptographic checks.
//!
//! Only a leg that passed every check yields a [`PricedVerifiedLegV1`]. The
//! phase signer stages it durably with the shared object and only then signs
//! the priced Prepare body
//! (`PrivateSettlementPhaseSignerV1::priced_prepare_vote`). A verifier that
//! stopped on a local resource limit or a local fault keeps that class, and
//! nothing is staged or signed; every other refusal is the uniform redacted
//! one.
//!
//! The linked [`Apz1PricedLegProofSystemV1`] verifies the local leg against
//! the full priced intent, including the pool head and the order commitment.
//! The trusted genesis hash comes from the node, outside the request.
//!
//! The signer checks the local audit capsule, approvals, composite availability
//! certificate and both durable objects through [`super::availability`].

use std::fmt;

use iroha_crypto::Hash;
use iroha_data_model::nexus::{
    LedgerSwapStatementV1, PRICED_PRIVATE_SETTLEMENT_LEGS_V1,
    PRIVATE_SETTLEMENT_MAX_PROOF_BYTES_V1, PRIVATE_SWAP_MAX_PROOF_BYTES_V1, PricedBundleIdV1,
    PricedPhaseBodyV1, PricedPrivateSettlementV1, PricedSettlementIntentV1,
    PrivateSettlementAuthorityCatalogV1, PrivateSettlementDeltaV1, PrivateSettlementPhaseV1,
    PrivateSettlementPoolStateV1, PrivateSettlementProofStatementV1, PrivateSettlementRouteV1,
    SwapSlotV1, priced_authority_for_leg_v1, priced_phase_body_v1,
    private_settlement_anchor_in_window_v1, private_settlement_proof_digest_v1,
    private_swap_proof_digest_v1, validate_priced_authority_catalog_v1,
};
use iroha_data_model::privacy::{
    PrivacyCommitmentV1, PrivacyNullifierV1, PrivacyPoolIdV1, PrivacyRootV1,
};
use iroha_model_base::peer::PeerId;
use norito::codec::{Decode, Encode};

use super::{
    planner::{
        PricedAdmissionV1, PricedExecutionContextV1, PricedLegKeysSeenV1, PrivateSwapLedgerErrorV1,
        PrivateSwapLedgerReadV1, check_priced_head_gates_v1, check_priced_manifest_gates_v1,
        plan_note_leg_v1,
    },
    protocol::{PrivateSwapProofErrorV1, PrivateSwapProofSystemV1, verify_private_swap_proof_v1},
};
use crate::{
    privacy_engines::atomic_private_settlement::{
        AtomicPrivateSettlementProofErrorV1, verify_priced_private_settlement_intent_v1,
    },
    private_settlement::{
        PrivateSettlementFileSidecarStoreV1, committee::PrivateSettlementCommitteeErrorV1,
    },
    state::private_swap_execution::PricedCommitteeViewV1,
};

/// Domain of the shared evidence address (`SWAP_LEDGER_DESIGN.md` section 4).
const PRICED_SHARED_EVIDENCE_DOMAIN_V1: &[u8] =
    b"iroha:nexus:priced-private-settlement:shared-evidence:v1\0";
/// Domain of the store-local digest of one member's local leg object.
const PRICED_LOCAL_LEG_DOMAIN_V1: &[u8] =
    b"iroha:nexus:priced-private-settlement:committee-local-leg:v1\0";

/// `H(domain, value)`: `domain || u64_le(len) || canonical(value)` under
/// [`Hash::new_from_chunks`], the convention of the priced family.
pub(super) fn framed_hash_v1<T: norito::NoritoSerialize>(
    domain: &[u8],
    value: &T,
) -> Result<Hash, norito::Error> {
    let encoded = norito::encode_canonical(value)?;
    let encoded_len = u64::try_from(encoded.len())
        .map_err(|_| norito::Error::Io(std::io::Error::other("canonical value is too large")))?;
    Ok(Hash::new_from_chunks(&[
        domain,
        &encoded_len.to_le_bytes(),
        encoded.as_slice(),
    ]))
}

/// The evidence object both committees of one priced settlement receive.
///
/// Its address `H("iroha:nexus:priced-private-settlement:shared-evidence:v1\0",
/// object)` is the manifest's `shared_evidence_digest`.
#[derive(Clone, PartialEq, Eq, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::private_swap::committee::PricedSharedEvidenceV1")]
pub struct PricedSharedEvidenceV1 {
    /// Both leg proof statements, in canonical leg order.
    pub leg_statements: [PrivateSettlementProofStatementV1; 2],
    /// The resolved public statement of the swap proof.
    pub swap_statement: LedgerSwapStatementV1,
    /// The APX1 proof wire.
    pub apx_proof: Vec<u8>,
}

impl fmt::Debug for PricedSharedEvidenceV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PricedSharedEvidenceV1")
            .field("swap_statement", &self.swap_statement)
            .field("apx_proof_len", &self.apx_proof.len())
            .finish_non_exhaustive()
    }
}

impl PricedSharedEvidenceV1 {
    /// The shared evidence address.
    ///
    /// # Errors
    ///
    /// Returns a Norito error when the object cannot be encoded.
    pub fn digest(&self) -> Result<Hash, norito::Error> {
        framed_hash_v1(PRICED_SHARED_EVIDENCE_DOMAIN_V1, self)
    }
}

/// The restricted object of one member's own leg.
#[derive(Clone, PartialEq, Eq, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::private_swap::committee::PricedLocalLegV1")]
pub struct PricedLocalLegV1 {
    /// The leg's proof statement.
    pub statement: PrivateSettlementProofStatementV1,
    /// The leg's APZ1 proof wire.
    pub apz_proof: Vec<u8>,
    /// The leg's fixed-shape delta.
    pub delta: PrivateSettlementDeltaV1,
}

impl fmt::Debug for PricedLocalLegV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PricedLocalLegV1")
            .field("leg_ordinal", &self.statement.leg_ordinal)
            .field("apz_proof_len", &self.apz_proof.len())
            .finish_non_exhaustive()
    }
}

impl PricedLocalLegV1 {
    /// Store-local digest of the object, recorded with the staged result.
    ///
    /// # Errors
    ///
    /// Returns a Norito error when the object cannot be encoded.
    pub fn digest(&self) -> Result<Hash, norito::Error> {
        framed_hash_v1(PRICED_LOCAL_LEG_DOMAIN_V1, self)
    }
}

/// Verifier inputs assembled with the member's own material in custody.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PricedPrepareRequestV1 {
    /// The certified-to-be manifest.
    pub manifest: PricedPrivateSettlementV1,
    /// The compact authority catalog of both legs.
    pub authorities: PrivateSettlementAuthorityCatalogV1,
    /// The member's own leg.
    pub leg_ordinal: u8,
    /// The object both committees received.
    pub shared: PricedSharedEvidenceV1,
    /// The member's own leg object.
    pub local: PricedLocalLegV1,
}

/// The APZ1 verifier of one leg bound to a priced intent.
///
/// The error classes are the atomic-settlement facade's: a relation or proof
/// refusal judges the proof; a resource limit and a local invariant or
/// entropy fault do not.
pub trait PricedLegProofSystemV1 {
    /// Verify `proof` for `statement`, a leg of `manifest`, at `current_height`.
    ///
    /// # Errors
    ///
    /// Returns the facade's [`AtomicPrivateSettlementProofErrorV1`].
    fn verify_leg(
        &self,
        manifest: &PricedPrivateSettlementV1,
        statement: &PrivateSettlementProofStatementV1,
        proof: &[u8],
        current_height: u64,
    ) -> Result<(), AtomicPrivateSettlementProofErrorV1>;
}

/// Native APZ1 verification for a member of a priced settlement committee.
#[derive(Clone, Copy, Debug)]
pub struct Apz1PricedLegProofSystemV1 {
    /// Canonical genesis hash from the committed ledger.
    pub canonical_genesis_hash: [u8; 32],
}

impl PricedLegProofSystemV1 for Apz1PricedLegProofSystemV1 {
    fn verify_leg(
        &self,
        manifest: &PricedPrivateSettlementV1,
        statement: &PrivateSettlementProofStatementV1,
        proof: &[u8],
        current_height: u64,
    ) -> Result<(), AtomicPrivateSettlementProofErrorV1> {
        // The committee has already checked both shared statements. Keep this
        // adapter bound to the declared leg when used independently, too.
        let digest = manifest
            .leg_statement_digests
            .get(usize::from(statement.leg_ordinal))
            .ok_or(AtomicPrivateSettlementProofErrorV1::InvalidProof)?;
        if statement.digest().as_ref().ok() != Some(digest) {
            return Err(AtomicPrivateSettlementProofErrorV1::InvalidProof);
        }
        verify_priced_private_settlement_intent_v1(
            &manifest.intent,
            statement,
            self.canonical_genesis_hash,
            current_height,
            proof,
        )
    }
}

/// The anchor and replay keys of one verified leg.
#[derive(Clone, Debug, PartialEq, Eq, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::private_swap::committee::PricedVerifiedLegKeysV1")]
pub struct PricedVerifiedLegKeysV1 {
    /// The leg's route.
    pub route: PrivateSettlementRouteV1,
    /// The leg's note pool.
    pub pool_id: PrivacyPoolIdV1,
    /// Epoch of the retained root the leg proves membership under.
    pub anchor_epoch: u64,
    /// The retained root the leg proves membership under.
    pub anchor_root: PrivacyRootV1,
    /// The leg's two nullifiers.
    pub nullifiers: Vec<PrivacyNullifierV1>,
    /// The leg's three output commitments.
    pub output_commitments: Vec<PrivacyCommitmentV1>,
}

impl From<&PrivateSettlementDeltaV1> for PricedVerifiedLegKeysV1 {
    fn from(delta: &PrivateSettlementDeltaV1) -> Self {
        Self {
            route: delta.route,
            pool_id: delta.pool_id,
            anchor_epoch: delta.anchor_epoch,
            anchor_root: delta.anchor_root,
            nullifiers: delta.nullifiers.clone(),
            output_commitments: delta.output_commitments.clone(),
        }
    }
}

/// One priced leg that passed every committee check.
///
/// The public verifier and native signer share the same final constructor.
/// The store restores the result from its own staged record.
#[derive(Clone, Debug, PartialEq, Eq, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::private_swap::committee::PricedVerifiedLegV1")]
pub struct PricedVerifiedLegV1 {
    prepare_body: PricedPhaseBodyV1,
    shared_evidence_digest: Hash,
    local_leg_digest: Hash,
    keys: PricedVerifiedLegKeysV1,
    verified_at_height: u64,
}

impl PricedVerifiedLegV1 {
    /// The only priced Prepare body the member may sign for this leg.
    #[must_use]
    pub fn prepare_body(&self) -> &PricedPhaseBodyV1 {
        &self.prepare_body
    }

    /// The bundle of the leg.
    #[must_use]
    pub fn bundle_id(&self) -> PricedBundleIdV1 {
        self.prepare_body.bundle_id
    }

    /// The leg's canonical ordinal.
    #[must_use]
    pub fn leg_ordinal(&self) -> u8 {
        self.prepare_body.leg_ordinal
    }

    /// Address of the shared evidence the leg was verified against.
    #[must_use]
    pub fn shared_evidence_digest(&self) -> Hash {
        self.shared_evidence_digest
    }

    /// Store-local digest of the member's local leg object.
    #[must_use]
    pub fn local_leg_digest(&self) -> Hash {
        self.local_leg_digest
    }

    /// The leg's membership anchor and its route-scoped nullifier and output reservations.
    #[must_use]
    pub fn keys(&self) -> &PricedVerifiedLegKeysV1 {
        &self.keys
    }

    /// Committed height of the view the leg was verified against.
    #[must_use]
    pub fn verified_at_height(&self) -> u64 {
        self.verified_at_height
    }

    /// Whether `other` is the same verified result, possibly verified again
    /// at another height: an exact retry.
    pub(crate) fn same_result_as(&self, other: &Self) -> bool {
        self.prepare_body == other.prepare_body
            && self.shared_evidence_digest == other.shared_evidence_digest
            && self.local_leg_digest == other.local_leg_digest
            && self.keys == other.keys
    }

    /// Whether the leg spends or creates anything `other` spends or creates:
    /// a nullifier or an output commitment of the same note pool. Legs
    /// anchored at the same root do not overlap: completion appends each.
    pub(crate) fn overlaps(&self, other: &PricedVerifiedLegKeysV1) -> bool {
        let keys = &self.keys;
        if (keys.route, keys.pool_id) != (other.route, other.pool_id) {
            return false;
        }
        keys.nullifiers
            .iter()
            .any(|nullifier| other.nullifiers.contains(nullifier))
            || keys
                .output_commitments
                .iter()
                .any(|commitment| other.output_commitments.contains(commitment))
    }

    /// Structural consistency of a staged record read back from disk.
    pub(crate) fn is_well_formed(&self) -> bool {
        let zero = Hash::prehashed([0; Hash::LENGTH]);
        self.prepare_body.phase == PrivateSettlementPhaseV1::Prepare
            && self.prepare_body.prepared_bundle_digest.is_none()
            && self.prepare_body.bundle_id.0 != zero
            && self.prepare_body.route == self.keys.route
            && usize::from(self.prepare_body.leg_ordinal) < PRICED_PRIVATE_SETTLEMENT_LEGS_V1
            && self.shared_evidence_digest != zero
            && self.local_leg_digest != zero
            && self.prepare_body.authority_context_height <= self.verified_at_height
            && self.verified_at_height <= self.prepare_body.expiry_height
            && self.keys.anchor_epoch != 0
    }
}

#[cfg(test)]
impl PricedVerifiedLegV1 {
    /// A verified leg from its parts, without a committee check, for store
    /// tests that need a priced leg over chosen keys and heights.
    pub(crate) fn from_parts_for_store_tests_v1(
        prepare_body: PricedPhaseBodyV1,
        shared_evidence_digest: Hash,
        local_leg_digest: Hash,
        keys: PricedVerifiedLegKeysV1,
        verified_at_height: u64,
    ) -> Self {
        Self {
            prepare_body,
            shared_evidence_digest,
            local_leg_digest,
            keys,
            verified_at_height,
        }
    }
}

/// Why a committee refused a priced leg, before redaction.
///
/// Crate tests read the exact reason; a member answers only
/// [`PrivateSettlementCommitteeErrorV1`] ([`Self::redact`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PricedCommitteeRefusalV1 {
    /// The request's shape, ordinal or bounds.
    Request,
    /// A ledger gate the registration would also apply.
    Ledger(PrivateSwapLedgerErrorV1),
    /// The member is not in the committee of its leg.
    Membership,
    /// The shared object's address or encoding.
    SharedEvidence,
    /// A shared or local statement, or the local delta, is not bound to the manifest.
    Statement,
    /// A slot-zero pair differs from the swap statement.
    Slot,
    /// The shared swap statement or the proof digest `P` differs from the manifest.
    SwapBinding,
    /// The APX1 check of the swap proof.
    SwapProof(PrivateSwapProofErrorV1),
    /// The APZ1 check of the local leg proof.
    LegProof(AtomicPrivateSettlementProofErrorV1),
    /// The Prepare body could not be built.
    Body,
}

impl PricedCommitteeRefusalV1 {
    /// The member's public answer: the uniform refusal, or the class of a
    /// verifier that stopped before it judged a proof.
    #[must_use]
    pub fn redact(self) -> PrivateSettlementCommitteeErrorV1 {
        match self {
            Self::SwapProof(PrivateSwapProofErrorV1::ResourceLimit)
            | Self::LegProof(AtomicPrivateSettlementProofErrorV1::ResourceLimit) => {
                PrivateSettlementCommitteeErrorV1::VerifierResourceLimit
            }
            Self::SwapProof(PrivateSwapProofErrorV1::Fault)
            | Self::LegProof(
                AtomicPrivateSettlementProofErrorV1::ProverInvariant
                | AtomicPrivateSettlementProofErrorV1::SelfVerification
                | AtomicPrivateSettlementProofErrorV1::RandomnessUnavailable
                | AtomicPrivateSettlementProofErrorV1::UnhealthyRandomness,
            ) => PrivateSettlementCommitteeErrorV1::VerifierFault,
            Self::Request
            | Self::Ledger(_)
            | Self::Membership
            | Self::SharedEvidence
            | Self::Statement
            | Self::Slot
            | Self::SwapBinding
            | Self::SwapProof(
                PrivateSwapProofErrorV1::Statement | PrivateSwapProofErrorV1::Proof,
            )
            | Self::LegProof(
                AtomicPrivateSettlementProofErrorV1::Relation(_)
                | AtomicPrivateSettlementProofErrorV1::InvalidProof,
            )
            | Self::Body => PrivateSettlementCommitteeErrorV1::Rejected,
        }
    }
}

impl From<PrivateSwapLedgerErrorV1> for PricedCommitteeRefusalV1 {
    fn from(error: PrivateSwapLedgerErrorV1) -> Self {
        Self::Ledger(error)
    }
}

/// Check one shared leg statement against the manifest leg at `index`.
pub(super) fn check_shared_statement_v1(
    manifest: &PricedPrivateSettlementV1,
    index: usize,
    statement: &PrivateSettlementProofStatementV1,
) -> Result<(), PricedCommitteeRefusalV1> {
    let refused = PricedCommitteeRefusalV1::Statement;
    check_shared_terms_v1(&manifest.intent, index, statement)?;
    let claimed = manifest.leg_statement_digests.get(index).ok_or(refused)?;
    if statement.digest().map_err(|_| refused)? != *claimed {
        return Err(refused);
    }
    Ok(())
}

/// Bind one payment statement before either availability certificate exists.
pub(super) fn check_shared_terms_v1(
    intent: &PricedSettlementIntentV1,
    index: usize,
    statement: &PrivateSettlementProofStatementV1,
) -> Result<(), PricedCommitteeRefusalV1> {
    let refused = PricedCommitteeRefusalV1::Statement;
    let material = &intent.material;
    let leg = material.legs.get(index).ok_or(refused)?;
    statement.validate().map_err(|_| refused)?;
    // Neither side of a priced trade may select the account bridge. Its
    // principal retires to a public payout, while a swap delivers a note.
    if statement.account_funding.is_some()
        || statement.network_id != material.network_id
        || statement.bundle_id != intent.bundle_id.0
        || usize::from(statement.leg_ordinal) != index
        || statement.leg_ordinal != leg.ordinal
        || statement.route != leg.route
        || statement.pool_id != leg.pool_id
        || statement.asset_binding_commitment != leg.asset_binding_commitment
        || statement.audit_policy_digest != leg.audit_policy_digest
        || statement.authority_context_height != material.authority_context_height
        || statement.expiry_height != material.expiry_height
        || statement.fee_intent_digest != material.fee_intent_digest
        || statement.reimbursement_terms_commitment != material.reimbursement_terms_commitment
        || statement.reimbursement_leg_ordinal != material.reimbursement_leg_ordinal
    {
        return Err(refused);
    }
    Ok(())
}

/// The slot-zero pair a leg statement gives its economic role: the first
/// output commitment and the bytes of the audit plaintext commitment.
pub(super) fn slot_zero_of_v1(statement: &PrivateSettlementProofStatementV1) -> Option<SwapSlotV1> {
    Some(SwapSlotV1 {
        commitment: *statement.output_commitments.first()?,
        memo: *AsRef::<[u8; 32]>::as_ref(&statement.audit_plaintext_commitment),
    })
}

/// Both availability and Prepare require a retained anchor inside the window.
/// The dry-run plan alone checks retention, as completion must still succeed
/// when the anchor of an already registered payment has aged out.
pub(super) fn check_priced_note_for_vote_v1(
    ledger: &impl PrivateSwapLedgerReadV1,
    intent: &PricedSettlementIntentV1,
    delta: &PrivateSettlementDeltaV1,
    height: u64,
) -> Result<(), PrivateSwapLedgerErrorV1> {
    let (plan, _) = plan_note_leg_v1(
        ledger,
        &intent.material,
        intent.bundle_id.0,
        delta.leg_ordinal,
        delta,
        height,
        Hash::prehashed([0; Hash::LENGTH]),
        &mut PricedLegKeysSeenV1::default(),
    )?;
    let head_epoch = ledger
        .note_pool(&plan.key)
        .map(PrivateSettlementPoolStateV1::epoch)
        .ok_or(PrivateSwapLedgerErrorV1::NotePool)?;
    if !private_settlement_anchor_in_window_v1(head_epoch, delta.anchor_epoch) {
        return Err(PrivateSwapLedgerErrorV1::Anchor);
    }
    Ok(())
}

/// Verify one priced leg the way a member of its committee must before its
/// Prepare vote, and derive the only Prepare body it may sign.
///
/// `ledger` reads one committed State view at `context.position.height`;
/// `member` is the member's own consensus identity. Nothing is written.
///
/// # Errors
///
/// Returns the first [`PricedCommitteeRefusalV1`]; the two proof checks run
/// after every other gate.
pub fn verify_priced_prepare_leg_v1<R, P, L>(
    ledger: &R,
    context: &PricedExecutionContextV1,
    admission: &PricedAdmissionV1<'_>,
    swap_proofs: &P,
    leg_proofs: &L,
    member: &PeerId,
    request: &PricedPrepareRequestV1,
) -> Result<PricedVerifiedLegV1, PricedCommitteeRefusalV1>
where
    R: PrivateSwapLedgerReadV1,
    P: PrivateSwapProofSystemV1,
    L: PricedLegProofSystemV1,
{
    verify_prepare_inner(
        ledger,
        context,
        admission,
        (swap_proofs, leg_proofs),
        member,
        request,
        None,
    )
}

/// Only the linked native verifiers may use this validator's verification memory.
pub(crate) fn verify_stored_priced_prepare_v1(
    view: &PricedCommitteeViewV1<'_, '_>,
    store: &PrivateSettlementFileSidecarStoreV1,
    member: &PeerId,
    request: &PricedPrepareRequestV1,
) -> Result<PricedVerifiedLegV1, PricedCommitteeRefusalV1> {
    let leg = Apz1PricedLegProofSystemV1 {
        canonical_genesis_hash: *view.context.network_id.as_bytes(),
    };
    verify_prepare_inner(
        &view.ledger,
        &view.context,
        &view.admission(),
        (&super::protocol::Apx1PrivateSwapProofSystemV1, &leg),
        member,
        request,
        Some(store),
    )
}

#[allow(clippy::too_many_lines)]
fn verify_prepare_inner(
    ledger: &impl PrivateSwapLedgerReadV1,
    context: &PricedExecutionContextV1,
    admission: &PricedAdmissionV1<'_>,
    (swap_proofs, leg_proofs): (&impl PrivateSwapProofSystemV1, &impl PricedLegProofSystemV1),
    member: &PeerId,
    request: &PricedPrepareRequestV1,
    custody: Option<&PrivateSettlementFileSidecarStoreV1>,
) -> Result<PricedVerifiedLegV1, PricedCommitteeRefusalV1> {
    let manifest = &request.manifest;
    let shared = &request.shared;
    let local = &request.local;
    let ordinal = usize::from(request.leg_ordinal);
    if ordinal >= PRICED_PRIVATE_SETTLEMENT_LEGS_V1
        || shared.apx_proof.len() > PRIVATE_SWAP_MAX_PROOF_BYTES_V1
        || local.apz_proof.is_empty()
        || local.apz_proof.len() > PRIVATE_SETTLEMENT_MAX_PROOF_BYTES_V1
    {
        return Err(PricedCommitteeRefusalV1::Request);
    }
    let intent = &manifest.intent;
    let material = &intent.material;
    let bundle_id = intent.bundle_id;
    let height = context.position.height;

    // 1. Ledger gates of the view: manifest, network, sponsor, window, pool,
    // configuration, `S`, head; then routes, committees and membership.
    manifest
        .validate()
        .map_err(|_| PricedCommitteeRefusalV1::Ledger(PrivateSwapLedgerErrorV1::Barrier))?;
    let pool = check_priced_manifest_gates_v1(
        ledger,
        context,
        admission,
        swap_proofs,
        material.sponsor(),
        manifest,
    )?;
    if ledger.priced_bundle(&bundle_id).is_some() {
        return Err(PrivateSwapLedgerErrorV1::Substitution.into());
    }
    check_priced_head_gates_v1(ledger, manifest, pool)?;
    validate_priced_authority_catalog_v1(&request.authorities)
        .map_err(|_| PricedCommitteeRefusalV1::Ledger(PrivateSwapLedgerErrorV1::Authority))?;
    // The route reader takes an execution height and checks its predecessor.
    // The earliest registration consumes this committed view as its anchor.
    let registration_height = height
        .checked_add(1)
        .ok_or(PrivateSwapLedgerErrorV1::Height)?;
    let routes = manifest.routes();
    for (index, leg) in manifest.legs.iter().enumerate() {
        let authority = priced_authority_for_leg_v1(&request.authorities, &routes, index)
            .map_err(|_| PricedCommitteeRefusalV1::Ledger(PrivateSwapLedgerErrorV1::Authority))?;
        if !ledger.route_is_native(leg.route, registration_height) {
            return Err(PrivateSwapLedgerErrorV1::NotePool.into());
        }
        if !ledger.committee_is_authoritative(&authority, material.authority_context_height) {
            return Err(PrivateSwapLedgerErrorV1::CommitteeAuthority.into());
        }
        if index == ordinal && !authority.validators.contains(member) {
            return Err(PricedCommitteeRefusalV1::Membership);
        }
    }

    // 2. The shared object's address, both shared statements, the local
    // statement and the local delta.
    let shared_digest = shared
        .digest()
        .map_err(|_| PricedCommitteeRefusalV1::SharedEvidence)?;
    if shared_digest != manifest.shared_evidence_digest {
        return Err(PricedCommitteeRefusalV1::SharedEvidence);
    }
    for (index, statement) in shared.leg_statements.iter().enumerate() {
        check_shared_statement_v1(manifest, index, statement)?;
    }
    let statement = &shared.leg_statements[ordinal];
    let delta = &local.delta;
    if local.statement != *statement
        || delta.validate_against(statement).is_err()
        || delta.proof_digest != private_settlement_proof_digest_v1(&local.apz_proof)
        || delta
            .digest()
            .map_err(|_| PricedCommitteeRefusalV1::Statement)?
            != manifest.legs[ordinal].delta_digest
    {
        return Err(PricedCommitteeRefusalV1::Statement);
    }

    // 3. Slot-zero pairs, the swap statement and `P`.
    let swap = &intent.swap;
    let role = |ordinal: u8| {
        shared
            .leg_statements
            .get(usize::from(ordinal))
            .and_then(slot_zero_of_v1)
    };
    if role(swap.paying_ordinal) != Some(manifest.swap_statement.paying)
        || role(swap.delivering_ordinal) != Some(manifest.swap_statement.delivering)
    {
        return Err(PricedCommitteeRefusalV1::Slot);
    }
    if shared.swap_statement != manifest.swap_statement
        || private_swap_proof_digest_v1(&shared.apx_proof) != manifest.swap_proof_digest
    {
        return Err(PricedCommitteeRefusalV1::SwapBinding);
    }

    // 4. The local leg as registration later plans it: a retained anchor
    // inside the window of the pool's head, replay keys and recipients.
    check_priced_note_for_vote_v1(ledger, intent, delta, height)?;

    // 5. The gates above recomputed the statement digest, bound each leg
    // digest and checked both statements. Reuse only an exact positive pair.
    // Disk custody, another member's share and an in-flight check never suffice.
    // The verdict carries no height: gate 1 has checked the live window
    // `context <= H <= expiry` on this view, the only use either verifier
    // makes of the committed height.
    let local_leg_digest = local.digest().map_err(|_| PricedCommitteeRefusalV1::Body)?;
    let verified_here = custody.is_some_and(|store| {
        super::availability::priced_proof_key_v1(
            member,
            &context.network_id,
            intent,
            &pool.config,
            shared_digest,
            local_leg_digest,
        )
        .is_some_and(|input| store.has_verified_priced_proofs_v1(input))
    });
    if verified_here {
        // Keep the resolved wire bound explicit on the reuse path as well.
        let resolved = swap_proofs
            .resolve_statement(&shared.swap_statement, &pool.config)
            .map_err(PricedCommitteeRefusalV1::SwapProof)?;
        let bound = swap_proofs
            .proof_wire_bound(&resolved)
            .map_err(PricedCommitteeRefusalV1::SwapProof)?;
        if shared.apx_proof.len() != bound {
            return Err(PricedCommitteeRefusalV1::SwapProof(
                PrivateSwapProofErrorV1::Proof,
            ));
        }
    } else {
        let digest = verify_private_swap_proof_v1(
            swap_proofs,
            &shared.swap_statement,
            &pool.config,
            &shared.apx_proof,
        )
        .map_err(PricedCommitteeRefusalV1::SwapProof)?;
        if digest != manifest.swap_statement_digest {
            return Err(PricedCommitteeRefusalV1::SwapProof(
                PrivateSwapProofErrorV1::Statement,
            ));
        }
        leg_proofs
            .verify_leg(manifest, statement, &local.apz_proof, height)
            .map_err(PricedCommitteeRefusalV1::LegProof)?;
    }

    let prepare_body = priced_phase_body_v1(
        manifest,
        &request.authorities,
        ordinal,
        PrivateSettlementPhaseV1::Prepare,
        None,
    )
    .map_err(|_| PricedCommitteeRefusalV1::Body)?;
    let verified = PricedVerifiedLegV1 {
        prepare_body,
        shared_evidence_digest: manifest.shared_evidence_digest,
        local_leg_digest,
        keys: PricedVerifiedLegKeysV1::from(delta),
        verified_at_height: height,
    };
    if !verified.is_well_formed() {
        return Err(PricedCommitteeRefusalV1::Body);
    }
    Ok(verified)
}
