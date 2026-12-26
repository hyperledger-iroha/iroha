//! Priced phase certificates and the swap-proof seam.
//!
//! A priced phase certificate is an exact three-of-four BLS-normal aggregate
//! over `PricedPhaseBodyV1::signature_preimage`. Its signing domain differs
//! from the ordinary private-settlement domain, so neither family's
//! certificate verifies as the other's.
//!
//! The ledger never verifies a swap proof: both committees do, and bind the
//! proof's public-input digest `S` into their certified bodies. The ledger
//! recomputes `S` from the resolved statement through
//! [`PrivateSwapProofSystemV1`], whose linked implementation is the APX1 STARK
//! of `iroha_core_privacy` ([`Apx1PrivateSwapProofSystemV1`]).

use iroha_crypto::KeyPair;
use iroha_data_model::nexus::{
    LedgerSwapStatementV1, PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1, PRIVATE_SWAP_MAX_PROOF_BYTES_V1,
    PricedPhaseBodyV1, PricedPhaseCertificateV1, PricedPhaseVoteV1, PricedPrepareBarrierV1,
    PrivateSettlementCommitteeAuthorityV1, PrivateSettlementMemberSignatureV1,
    PrivateSettlementPhaseV1, PrivateSettlementQuorumSignatureV1, SwapAssetBindingV1,
    SwapPoolConfigV1, SwapRuleV1, SwapSlotV1, SwapStatementDigestV1,
    validate_private_settlement_authority_cryptography_v1,
};
use iroha_model_base::peer::PeerId;
use thiserror::Error;

use crate::privacy_engines::private_swap::{
    PrivateSwapAssetBindingV1, PrivateSwapLedgerStatementInputV1, PrivateSwapPoolConfigInputV1,
    PrivateSwapPoolHeadInputV1, PrivateSwapRuleV1, PrivateSwapSlotV1, ProofManagedNoteStarkErrorV1,
    ResolvedPrivateSwapStatementV1, private_swap_proof_wire_bound_v1,
    private_swap_statement_digest_v1, resolve_private_swap_statement_v1,
    verify_private_swap_stark_v1,
};

/// Redacted failure of a priced certificate or vote.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum PricedProtocolErrorV1 {
    /// Canonical Norito encoding failed.
    #[error("priced-settlement protocol encoding failed")]
    CanonicalEncoding,
    /// Committee authority or proofs of possession are invalid.
    #[error("priced-settlement committee authority is invalid")]
    Authority,
    /// Route, authority digest, statement or phase binding differs.
    #[error("priced-settlement certificate binding is invalid")]
    Binding,
    /// An individual phase vote is malformed, duplicated or unauthenticated.
    #[error("priced-settlement phase vote is invalid")]
    Vote,
    /// The exact certificate quorum is not present.
    #[error("priced-settlement phase quorum is unavailable")]
    Quorum,
    /// Aggregate certificate shape or signature is invalid.
    #[error("priced-settlement phase certificate is invalid")]
    Certificate,
    /// The Prepare barrier is not well formed.
    #[error("priced-settlement Prepare barrier is invalid")]
    Barrier,
}

/// Failure of the swap-proof system seam.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum PrivateSwapProofErrorV1 {
    /// The ledger statement does not resolve under the authenticated configuration.
    #[error("the private-swap statement does not resolve")]
    Statement,
    /// The proof wire is over its bound or does not verify.
    #[error("the private-swap proof is invalid")]
    Proof,
    /// The verifier ran out of a bounded local resource before it judged the
    /// proof. Not a verdict on the proof.
    #[error("the private-swap proof verifier ran out of a local resource")]
    ResourceLimit,
    /// The verifier stopped on a local profile or internal invariant fault
    /// before it judged the proof. Not a verdict on the proof.
    #[error("the private-swap proof verifier stopped on a local fault")]
    Fault,
}

/// The four functions of the swap-proof system the ledger and committees use.
///
/// `resolve_statement` turns the ledger statement and the authenticated pool
/// configuration into the proof system's own public statement: it takes the
/// network bytes from the statement, recomputes the configuration digest,
/// checks direction and rank interval and derives the visit count.
/// `statement_digest` is the 48-byte public-input digest `S` both committees
/// certify. `proof_wire_bound` is the exact accepted proof length for that
/// statement. `verify` checks one proof wire.
pub trait PrivateSwapProofSystemV1 {
    /// The proof system's resolved public statement.
    type Resolved;

    /// Resolve a ledger statement under its authenticated configuration.
    ///
    /// # Errors
    ///
    /// Returns [`PrivateSwapProofErrorV1`] when the statement does not resolve.
    fn resolve_statement(
        &self,
        statement: &LedgerSwapStatementV1,
        config: &SwapPoolConfigV1,
    ) -> Result<Self::Resolved, PrivateSwapProofErrorV1>;

    /// The public-input digest `S` of a resolved statement.
    ///
    /// # Errors
    ///
    /// Returns [`PrivateSwapProofErrorV1`] when the digest cannot be derived.
    fn statement_digest(
        &self,
        resolved: &Self::Resolved,
    ) -> Result<SwapStatementDigestV1, PrivateSwapProofErrorV1>;

    /// The accepted proof wire length for a resolved statement.
    ///
    /// # Errors
    ///
    /// Returns [`PrivateSwapProofErrorV1`] when no bound exists.
    fn proof_wire_bound(&self, resolved: &Self::Resolved)
    -> Result<usize, PrivateSwapProofErrorV1>;

    /// Verify one proof wire against a resolved statement.
    ///
    /// # Errors
    ///
    /// Returns [`PrivateSwapProofErrorV1`] when the proof is refused.
    fn verify(
        &self,
        resolved: &Self::Resolved,
        proof: &[u8],
    ) -> Result<(), PrivateSwapProofErrorV1>;
}

/// The linked swap-proof system: the APX1 STARK of
/// `iroha_core_privacy::privacy_engines::private_swap`.
///
/// Resolution hands the ledger statement and the pool's authenticated
/// configuration to `resolve_private_swap_statement_v1` field for field
/// ([`apx1_statement_input_v1`], [`apx1_config_input_v1`]). The digest, the
/// wire bound and verification are that crate's own functions of the resolved
/// statement, so the `S` the ledger recomputes is the public-input digest the
/// prover and the verifier absorb. Every APX1 wire has the same length,
/// 2,529,520 bytes. The ledger's structural configuration checks (non-zero
/// identifiers, distinct data spaces) run before this seam and are not
/// repeated here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Apx1PrivateSwapProofSystemV1;

impl PrivateSwapProofSystemV1 for Apx1PrivateSwapProofSystemV1 {
    type Resolved = ResolvedPrivateSwapStatementV1;

    fn resolve_statement(
        &self,
        statement: &LedgerSwapStatementV1,
        config: &SwapPoolConfigV1,
    ) -> Result<Self::Resolved, PrivateSwapProofErrorV1> {
        resolve_private_swap_statement_v1(
            &apx1_statement_input_v1(statement),
            &apx1_config_input_v1(config),
        )
        .map_err(|_| PrivateSwapProofErrorV1::Statement)
    }

    fn statement_digest(
        &self,
        resolved: &Self::Resolved,
    ) -> Result<SwapStatementDigestV1, PrivateSwapProofErrorV1> {
        private_swap_statement_digest_v1(resolved)
            .map(SwapStatementDigestV1::new)
            .map_err(|_| PrivateSwapProofErrorV1::Statement)
    }

    fn proof_wire_bound(
        &self,
        resolved: &Self::Resolved,
    ) -> Result<usize, PrivateSwapProofErrorV1> {
        // A statement without a wire layout admits no wire at all.
        private_swap_proof_wire_bound_v1(resolved).map_err(|_| PrivateSwapProofErrorV1::Proof)
    }

    fn verify(
        &self,
        resolved: &Self::Resolved,
        proof: &[u8],
    ) -> Result<(), PrivateSwapProofErrorV1> {
        verify_private_swap_stark_v1(resolved, proof).map_err(apx1_verifier_error_v1)
    }
}

/// Class of an APX1 verifier failure, as the atomic-settlement facade
/// classifies its own verifier: a bounded-resource stop and a local profile or
/// invariant fault have not judged the proof; every other failure refuses it.
pub(crate) fn apx1_verifier_error_v1(
    error: ProofManagedNoteStarkErrorV1,
) -> PrivateSwapProofErrorV1 {
    match error {
        ProofManagedNoteStarkErrorV1::Resource => PrivateSwapProofErrorV1::ResourceLimit,
        ProofManagedNoteStarkErrorV1::InvalidProfile | ProofManagedNoteStarkErrorV1::Internal => {
            PrivateSwapProofErrorV1::Fault
        }
        ProofManagedNoteStarkErrorV1::InvalidTrace
        | ProofManagedNoteStarkErrorV1::Copy
        | ProofManagedNoteStarkErrorV1::Constraint
        | ProofManagedNoteStarkErrorV1::ProofWire
        | ProofManagedNoteStarkErrorV1::TraceOpening
        | ProofManagedNoteStarkErrorV1::Composition
        | ProofManagedNoteStarkErrorV1::Fri
        | ProofManagedNoteStarkErrorV1::Transcript
        | ProofManagedNoteStarkErrorV1::Randomness => PrivateSwapProofErrorV1::Proof,
    }
}

/// The APX1 input of a ledger swap statement, field for field.
///
/// Every byte newtype hands over its exact bytes: the network as its 32
/// genesis-hash bytes, the head root, new root, slot commitments, order
/// commitment and configuration digest as stored, and the intent digest as its
/// stored hash bytes verbatim. The direction becomes its APX1 tag (base input
/// 1, quote input 0); the protocol, profile, epoch, ranks, memos and expiry
/// height are copied.
#[must_use]
pub fn apx1_statement_input_v1(
    statement: &LedgerSwapStatementV1,
) -> PrivateSwapLedgerStatementInputV1 {
    let slot = |slot: &SwapSlotV1| PrivateSwapSlotV1 {
        commitment: slot.commitment.into_bytes(),
        memo: slot.memo,
    };
    PrivateSwapLedgerStatementInputV1 {
        protocol: statement.protocol,
        profile: statement.profile,
        network_id: *statement.network_id.as_bytes(),
        pool_id: statement.pool_id.into_bytes(),
        config_digest: statement.config_digest.into_bytes(),
        direction: statement.direction.apx_tag(),
        old: PrivateSwapPoolHeadInputV1 {
            epoch: statement.old.epoch,
            active_rank: statement.old.active_rank,
            root: statement.old.root.into_bytes(),
        },
        new_active_rank: statement.new_active_rank,
        new_root: statement.new_root.into_bytes(),
        paying: slot(&statement.paying),
        delivering: slot(&statement.delivering),
        order_cm: statement.order_cm.into_bytes(),
        intent_digest: *AsRef::<[u8; 32]>::as_ref(&statement.intent_digest),
        expiry_height: statement.expiry_height,
    }
}

/// The APX1 input of a pool's authenticated configuration, field for field.
///
/// Each side's binding hands over the route's data space and lane as
/// integers, the lane incarnation and asset-binding commitment as their
/// stored hash bytes, and the note-pool identifier as its bytes; the scales,
/// fee, step, first bin identifier, depth and visit bound are copied and the
/// rule maps to the same rule.
#[must_use]
pub fn apx1_config_input_v1(config: &SwapPoolConfigV1) -> PrivateSwapPoolConfigInputV1 {
    let binding = |binding: &SwapAssetBindingV1| PrivateSwapAssetBindingV1 {
        dataspace_id: binding.route.dataspace_id.as_u64(),
        lane_id: binding.route.lane_id.as_u32(),
        lane_incarnation: *AsRef::<[u8; 32]>::as_ref(&binding.route.lane_incarnation),
        note_pool_id: binding.note_pool_id.into_bytes(),
        asset_binding_commitment: *AsRef::<[u8; 32]>::as_ref(&binding.asset_binding_commitment),
    };
    PrivateSwapPoolConfigInputV1 {
        pool_id: config.pool_id.into_bytes(),
        base: binding(&config.base),
        quote: binding(&config.quote),
        base_scale: config.base_scale,
        quote_scale: config.quote_scale,
        fee_pips: config.fee_pips,
        bin_step: config.bin_step,
        first_bin_id: config.first_bin_id,
        depth: config.depth,
        max_visits: config.max_visits,
        rule: match config.rule {
            SwapRuleV1::LadderV1 => PrivateSwapRuleV1::LadderV1,
        },
    }
}

/// Recompute the certified swap-statement digest `S` and compare it.
///
/// # Errors
///
/// Returns [`PrivateSwapProofErrorV1`] when the statement does not resolve
/// under `config` or its digest differs from `claimed`.
pub fn check_private_swap_statement_digest_v1<P: PrivateSwapProofSystemV1>(
    proof_system: &P,
    statement: &LedgerSwapStatementV1,
    config: &SwapPoolConfigV1,
    claimed: &SwapStatementDigestV1,
) -> Result<(), PrivateSwapProofErrorV1> {
    let resolved = proof_system.resolve_statement(statement, config)?;
    if proof_system.statement_digest(&resolved)? != *claimed {
        return Err(PrivateSwapProofErrorV1::Statement);
    }
    Ok(())
}

/// Check one swap proof wire the way a committee does before it signs Prepare.
///
/// The wire has exactly the bound length for its statement, never more than
/// the protocol ceiling, and verifies against the resolved statement.
///
/// # Errors
///
/// Returns [`PrivateSwapProofErrorV1`] for the first refusal.
pub fn verify_private_swap_proof_v1<P: PrivateSwapProofSystemV1>(
    proof_system: &P,
    statement: &LedgerSwapStatementV1,
    config: &SwapPoolConfigV1,
    proof: &[u8],
) -> Result<SwapStatementDigestV1, PrivateSwapProofErrorV1> {
    let resolved = proof_system.resolve_statement(statement, config)?;
    let bound = proof_system.proof_wire_bound(&resolved)?;
    if bound > PRIVATE_SWAP_MAX_PROOF_BYTES_V1 || proof.len() != bound {
        return Err(PrivateSwapProofErrorV1::Proof);
    }
    proof_system.verify(&resolved, proof)?;
    proof_system.statement_digest(&resolved)
}

/// Produce one purpose-separated vote over a priced phase body in the signer
/// key's committee suite.
///
/// The caller has already checked everything the body certifies.
///
/// # Errors
///
/// Returns [`PricedProtocolErrorV1::Vote`] when the key is neither BLS-normal
/// nor ML-DSA-65, or signing fails.
pub fn sign_priced_phase_vote_v1(
    body: PricedPhaseBodyV1,
    signer: &KeyPair,
) -> Result<PricedPhaseVoteV1, PricedProtocolErrorV1> {
    let preimage = body
        .signature_preimage()
        .map_err(|_| PricedProtocolErrorV1::CanonicalEncoding)?;
    let signature = PrivateSettlementMemberSignatureV1::sign(signer, &preimage)
        .map_err(|_| PricedProtocolErrorV1::Vote)?;
    Ok(PricedPhaseVoteV1 {
        body,
        signer: PeerId::from(signer.public_key().clone()),
        signature,
    })
}

fn check_authority_binding_v1(
    body: &PricedPhaseBodyV1,
    authority: &PrivateSettlementCommitteeAuthorityV1,
) -> Result<(), PricedProtocolErrorV1> {
    validate_private_settlement_authority_cryptography_v1(authority)
        .map_err(|_| PricedProtocolErrorV1::Authority)?;
    let authority_digest = authority
        .digest()
        .map_err(|_| PricedProtocolErrorV1::CanonicalEncoding)?;
    if body.route != authority.route || body.authority_digest != authority_digest {
        return Err(PricedProtocolErrorV1::Binding);
    }
    Ok(())
}

/// Verify one member's priced phase vote before a collector counts it.
///
/// `expected` is the one body the sponsor asked this committee to certify, derived from the
/// sponsor's own request: [`iroha_data_model::nexus::priced_phase_body_v1`] for Prepare and
/// [`PricedPrepareBarrierV1::expected_phase_body`] for Commit. The vote must carry exactly
/// that body. A member's genuine vote for another bundle, leg or phase on the same committee
/// is refused. `expected` must name `authority` (route and authority digest), and the vote
/// must carry the signature of the roster member at `index` over the body in the roster's
/// suite, BLS-normal or ML-DSA-65.
///
/// [`aggregate_priced_phase_votes_v1`] makes the same checks, so votes of three different
/// members that verify against one `expected` body form a certificate.
///
/// # Errors
///
/// [`PricedProtocolErrorV1::Authority`] or [`PricedProtocolErrorV1::Binding`] for the roster
/// or a different body, otherwise [`PricedProtocolErrorV1::Vote`].
pub fn verify_priced_phase_vote_v1(
    vote: &PricedPhaseVoteV1,
    authority: &PrivateSettlementCommitteeAuthorityV1,
    index: usize,
    expected: &PricedPhaseBodyV1,
) -> Result<(), PricedProtocolErrorV1> {
    if vote.body != *expected {
        return Err(PricedProtocolErrorV1::Binding);
    }
    check_authority_binding_v1(expected, authority)?;
    let preimage = expected
        .signature_preimage()
        .map_err(|_| PricedProtocolErrorV1::CanonicalEncoding)?;
    if verify_vote_signature_v1(vote, authority, &preimage)? != index {
        return Err(PricedProtocolErrorV1::Vote);
    }
    Ok(())
}

// Shape and member signature of one vote whose body the caller has bound; the signer's
// roster index.
fn verify_vote_signature_v1(
    vote: &PricedPhaseVoteV1,
    authority: &PrivateSettlementCommitteeAuthorityV1,
    preimage: &[u8],
) -> Result<usize, PricedProtocolErrorV1> {
    vote.validate_shape()
        .map_err(|_| PricedProtocolErrorV1::Vote)?;
    authority
        .verify_member_signature(&vote.signer, &vote.signature, preimage)
        .map_err(|_| PricedProtocolErrorV1::Vote)
}

/// Aggregate exactly three valid votes into a priced phase certificate.
///
/// # Errors
///
/// Returns [`PricedProtocolErrorV1`] when a vote is malformed, duplicated,
/// from outside the authority, or the quorum is not exact.
pub fn aggregate_priced_phase_votes_v1(
    body: PricedPhaseBodyV1,
    authority: &PrivateSettlementCommitteeAuthorityV1,
    votes: &[PricedPhaseVoteV1],
) -> Result<PricedPhaseCertificateV1, PricedProtocolErrorV1> {
    if votes.len() != usize::from(PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1) {
        return Err(PricedProtocolErrorV1::Quorum);
    }
    check_authority_binding_v1(&body, authority)?;
    let preimage = body
        .signature_preimage()
        .map_err(|_| PricedProtocolErrorV1::CanonicalEncoding)?;
    let mut indexed =
        std::collections::BTreeMap::<usize, PrivateSettlementMemberSignatureV1>::new();
    for vote in votes {
        if vote.body != body {
            return Err(PricedProtocolErrorV1::Vote);
        }
        let index = verify_vote_signature_v1(vote, authority, &preimage)?;
        if indexed.insert(index, vote.signature.clone()).is_some() {
            return Err(PricedProtocolErrorV1::Vote);
        }
    }
    let (signers_bitmap, quorum_signature) =
        PrivateSettlementQuorumSignatureV1::from_indexed_members(&indexed)
            .map_err(|_| PricedProtocolErrorV1::Vote)?;
    let certificate = PricedPhaseCertificateV1 {
        authority_catalog_index: body.leg_ordinal,
        body,
        signers_bitmap,
        quorum_signature,
    };
    verify_priced_phase_certificate_v1(&certificate, authority)?;
    Ok(certificate)
}

/// Verify one exact-three-of-four priced phase certificate.
///
/// Checks the certificate shape, the authority's roster cryptography (one
/// suite; BLS proofs of possession), the body's route and authority digest,
/// and the quorum signature over the body's purpose-separated preimage in the
/// roster's suite. Whether the body is the expected one for a registration is
/// the caller's check.
///
/// # Errors
///
/// Returns [`PricedProtocolErrorV1`] for the first refusal.
pub fn verify_priced_phase_certificate_v1(
    certificate: &PricedPhaseCertificateV1,
    authority: &PrivateSettlementCommitteeAuthorityV1,
) -> Result<(), PricedProtocolErrorV1> {
    certificate
        .validate_shape()
        .map_err(|_| PricedProtocolErrorV1::Certificate)?;
    check_authority_binding_v1(&certificate.body, authority)?;
    if certificate.signers_bitmap.count_ones() != u32::from(PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1)
    {
        return Err(PricedProtocolErrorV1::Quorum);
    }
    let preimage = certificate
        .body
        .signature_preimage()
        .map_err(|_| PricedProtocolErrorV1::CanonicalEncoding)?;
    authority
        .verify_quorum_signature(
            &certificate.quorum_signature,
            certificate.signers_bitmap,
            &preimage,
        )
        .map_err(|_| PricedProtocolErrorV1::Certificate)
}

/// Verify a complete priced Prepare barrier: structure and both Prepare QCs.
///
/// Every presented signature is verified here, before any caller treats two
/// barriers with different signer subsets as equivalent.
///
/// # Errors
///
/// Returns [`PricedProtocolErrorV1`] for the first refusal.
pub fn verify_priced_prepare_barrier_v1(
    barrier: &PricedPrepareBarrierV1,
) -> Result<(), PricedProtocolErrorV1> {
    barrier
        .validate_shape()
        .map_err(|_| PricedProtocolErrorV1::Barrier)?;
    for (index, certificate) in barrier.prepares.iter().enumerate() {
        let authority = barrier
            .authority_for_leg(index)
            .map_err(|_| PricedProtocolErrorV1::Barrier)?;
        if certificate.body.phase != PrivateSettlementPhaseV1::Prepare {
            return Err(PricedProtocolErrorV1::Binding);
        }
        verify_priced_phase_certificate_v1(certificate, &authority)?;
    }
    Ok(())
}

/// Verify a Commit certificate against the registration it completes.
///
/// The body must be the one reconstructed from the registered barrier (same
/// network, bundle, manifest digest, swap-statement digest, route, delta,
/// pinned authority, heights and prepared-bundle digest), and the aggregate
/// must verify under the barrier's pinned authority for that leg. Returns the
/// leg ordinal.
///
/// # Errors
///
/// Returns [`PricedProtocolErrorV1`] for the first refusal.
pub fn verify_priced_commit_certificate_v1(
    barrier: &PricedPrepareBarrierV1,
    certificate: &PricedPhaseCertificateV1,
) -> Result<u8, PricedProtocolErrorV1> {
    let ordinal = barrier
        .validate_commit_certificate(certificate)
        .map_err(|_| PricedProtocolErrorV1::Binding)?;
    let authority = barrier
        .authority_for_leg(usize::from(ordinal))
        .map_err(|_| PricedProtocolErrorV1::Barrier)?;
    verify_priced_phase_certificate_v1(certificate, &authority)?;
    Ok(ordinal)
}

/// Test-only stand-in for the swap-proof system.
///
/// It is NOT the APX1 relation. Its statement digest is a deterministic
/// 48-byte hash of the ledger statement and the configuration digest, so
/// binding tests see `S` change with every statement field, and it counts
/// how often each seam function is reached. A test that uses this probe is
/// not a genuine-proof test.
#[cfg(test)]
pub mod probe {
    use std::cell::Cell;

    use sha2::{Digest as _, Sha256};

    use super::*;

    /// Proof wire the probe accepts for every statement.
    pub const PROBE_PROOF_V1: &[u8] = b"private-swap proof PROBE, not an APX1 proof\0";

    thread_local! {
        /// Number of live [`ExecutionProbeGuardV1`] values on this thread.
        static EXECUTION_PROBE_V1: Cell<usize> = const { Cell::new(0) };
    }

    /// Routes priced registration executed on this thread through the probe
    /// while it is alive.
    ///
    /// Production execution links [`Apx1PrivateSwapProofSystemV1`]. A test
    /// that installs this guard exercises the ledger with the PROBE statement
    /// digest, never with a genuine swap proof.
    #[derive(Debug)]
    pub struct ExecutionProbeGuardV1(());

    impl ExecutionProbeGuardV1 {
        /// Install the probe for the current thread.
        #[must_use]
        pub fn install() -> Self {
            EXECUTION_PROBE_V1.with(|guards| guards.set(guards.get() + 1));
            Self(())
        }
    }

    impl Drop for ExecutionProbeGuardV1 {
        fn drop(&mut self) {
            EXECUTION_PROBE_V1.with(|guards| guards.set(guards.get().saturating_sub(1)));
        }
    }

    /// Whether a probe guard is alive on the current thread.
    #[must_use]
    pub fn execution_probe_installed_v1() -> bool {
        EXECUTION_PROBE_V1.with(Cell::get) > 0
    }

    /// Counting stand-in for the swap-proof system.
    #[derive(Debug, Default)]
    pub struct PrivateSwapProofProbeForTestV1 {
        /// Number of `resolve_statement` calls.
        pub resolved: Cell<usize>,
        /// Number of `statement_digest` calls.
        pub digests: Cell<usize>,
        /// Number of `verify` calls.
        pub verified: Cell<usize>,
        /// When set, `resolve_statement` refuses.
        pub refuse_resolution: Cell<bool>,
    }

    /// Resolved statement of the probe: the statement and its configuration.
    #[derive(Clone, Copy, Debug)]
    pub struct ProbeResolvedV1 {
        statement: LedgerSwapStatementV1,
        config: SwapPoolConfigV1,
    }

    impl PrivateSwapProofSystemV1 for PrivateSwapProofProbeForTestV1 {
        type Resolved = ProbeResolvedV1;

        fn resolve_statement(
            &self,
            statement: &LedgerSwapStatementV1,
            config: &SwapPoolConfigV1,
        ) -> Result<Self::Resolved, PrivateSwapProofErrorV1> {
            self.resolved.set(self.resolved.get() + 1);
            if self.refuse_resolution.get()
                || statement.config_digest != config.digest()
                || statement.pool_id != config.pool_id
                || statement.visit_count().is_none()
            {
                return Err(PrivateSwapProofErrorV1::Statement);
            }
            Ok(ProbeResolvedV1 {
                statement: *statement,
                config: *config,
            })
        }

        fn statement_digest(
            &self,
            resolved: &Self::Resolved,
        ) -> Result<SwapStatementDigestV1, PrivateSwapProofErrorV1> {
            self.digests.set(self.digests.get() + 1);
            let encoded = norito::encode_canonical(&resolved.statement)
                .map_err(|_| PrivateSwapProofErrorV1::Statement)?;
            // Two domain-separated SHA-256 blocks give the 48 bytes.
            let mut digest = [0_u8; 48];
            for (part, chunk) in digest.chunks_mut(32).enumerate() {
                let mut hash = Sha256::new();
                hash.update(b"private-swap statement digest PROBE v1\0");
                hash.update([u8::from(part != 0)]);
                hash.update(resolved.config.digest().as_bytes());
                hash.update(&encoded);
                let hashed = hash.finalize();
                chunk.copy_from_slice(&hashed[..chunk.len()]);
            }
            Ok(SwapStatementDigestV1::new(digest))
        }

        fn proof_wire_bound(
            &self,
            _resolved: &Self::Resolved,
        ) -> Result<usize, PrivateSwapProofErrorV1> {
            Ok(PROBE_PROOF_V1.len())
        }

        fn verify(
            &self,
            _resolved: &Self::Resolved,
            proof: &[u8],
        ) -> Result<(), PrivateSwapProofErrorV1> {
            self.verified.set(self.verified.get() + 1);
            if proof == PROBE_PROOF_V1 {
                Ok(())
            } else {
                Err(PrivateSwapProofErrorV1::Proof)
            }
        }
    }

    /// The probe's stand-in digest for a statement under `config`.
    pub fn probe_statement_digest_v1(
        statement: &LedgerSwapStatementV1,
        config: &SwapPoolConfigV1,
    ) -> SwapStatementDigestV1 {
        let probe = PrivateSwapProofProbeForTestV1::default();
        let resolved = probe
            .resolve_statement(statement, config)
            .expect("probe statement resolves");
        probe
            .statement_digest(&resolved)
            .expect("probe statement digest")
    }
}
