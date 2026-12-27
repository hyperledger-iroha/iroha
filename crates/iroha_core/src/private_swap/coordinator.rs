//! Assemble a priced settlement from public statements and signed availability.
//!
//! The price prover receives two slot-zero openings privately. Only their commitments and
//! audit memo digests enter APX1. Each committee verifies APX1 and its own APZ1 independently.
//! Assembly alone never authorizes a reservation, a vote, or an inventory update.

use iroha_data_model::nexus::{
    LedgerSwapStatementV1, PRIVATE_SWAP_PROFILE_APX1, PRIVATE_SWAP_PROTOCOL_V1,
    PricedPrivateSettlementV1, PricedSettlementIntentV1, PrivateSettlementAuthorityCatalogV1,
    PrivateSettlementLegCommitmentV1, PrivateSettlementProofStatementV1, SwapPoolConfigV1,
    SwapPoolHeadV1, priced_authority_for_leg_v1, private_swap_proof_digest_v1,
    validate_priced_authority_catalog_v1,
};

use super::{
    availability::PricedAvailabilityCertificateV1,
    committee::{PricedSharedEvidenceV1, check_shared_terms_v1, slot_zero_of_v1},
    protocol::{
        Apx1PrivateSwapProofSystemV1, PricedProtocolErrorV1 as Error, PrivateSwapProofSystemV1,
    },
};

/// Derive the complete APX1 statement in economic order from the two APZ1 public statements
/// in canonical route order. A quote-in order can reverse those two orders.
///
/// # Errors
/// Rejects a foreign leg, invalid successor epoch, or mismatch with the signed order terms.
pub fn priced_swap_statement_v1(
    intent: &PricedSettlementIntentV1,
    statements: &[PrivateSettlementProofStatementV1; 2],
    successor: SwapPoolHeadV1,
) -> Result<LedgerSwapStatementV1, Error> {
    intent.validate().map_err(|_| Error::Binding)?;
    let swap = &intent.swap;
    if swap.predecessor.epoch.checked_add(1) != Some(successor.epoch) {
        return Err(Error::Binding);
    }
    for (index, statement) in statements.iter().enumerate() {
        check_shared_terms_v1(intent, index, statement).map_err(|_| Error::Binding)?;
    }
    let slot = |ordinal: u8| {
        statements
            .get(usize::from(ordinal))
            .and_then(slot_zero_of_v1)
            .ok_or(Error::Binding)
    };
    let statement = LedgerSwapStatementV1 {
        protocol: PRIVATE_SWAP_PROTOCOL_V1,
        profile: PRIVATE_SWAP_PROFILE_APX1,
        network_id: intent.material.network_id,
        pool_id: swap.pool_id,
        config_digest: swap.config_digest,
        direction: swap.direction,
        old: swap.predecessor,
        new_active_rank: successor.active_rank,
        new_root: successor.root,
        paying: slot(swap.paying_ordinal)?,
        delivering: slot(swap.delivering_ordinal)?,
        order_cm: swap.order_cm,
        intent_digest: intent
            .proof_binding_digest()
            .map_err(|_| Error::CanonicalEncoding)?,
        expiry_height: intent.material.expiry_height,
    };
    statement
        .validate_against_intent(intent)
        .map_err(|_| Error::Binding)?;
    Ok(statement)
}

/// Construct the public manifest without disclosing either restricted proof to the other
/// committee. Callers supply the exact two intended delta digests, then each local auditor
/// validates its own delta and its complete sidecar before signing.
///
/// # Errors
/// Rejects swapped or inconsistent statements, a mismatched book, an invalid price proof,
/// and a certificate that does not cover this exact leg and shared evidence.
pub fn priced_manifest_v1(
    intent: &PricedSettlementIntentV1,
    config: &SwapPoolConfigV1,
    authorities: &PrivateSettlementAuthorityCatalogV1,
    shared: &PricedSharedEvidenceV1,
    deltas: [iroha_crypto::Hash; 2],
    availability: &[PricedAvailabilityCertificateV1; 2],
) -> Result<PricedPrivateSettlementV1, Error> {
    intent
        .validate_against_config(config)
        .map_err(|_| Error::Binding)?;
    validate_priced_authority_catalog_v1(authorities).map_err(|_| Error::Authority)?;
    let swap = &shared.swap_statement;
    let successor = SwapPoolHeadV1 {
        epoch: swap.old.epoch.checked_add(1).ok_or(Error::Binding)?,
        active_rank: swap.new_active_rank,
        root: swap.new_root,
    };
    if priced_swap_statement_v1(intent, &shared.leg_statements, successor)? != *swap {
        return Err(Error::Binding);
    }
    let system = Apx1PrivateSwapProofSystemV1;
    let resolved = system
        .resolve_statement(swap, config)
        .map_err(|_| Error::Binding)?;
    let routes = shared.leg_statements.each_ref().map(|s| s.route);
    let digest = shared.digest().map_err(|_| Error::CanonicalEncoding)?;
    let bytes = norito::canonical_frame_len(shared).map_err(|_| Error::CanonicalEncoding)?;
    let leg = |i: usize| -> Result<_, Error> {
        let statement = &shared.leg_statements[i];
        let authority =
            priced_authority_for_leg_v1(authorities, &routes, i).map_err(|_| Error::Authority)?;
        let cert = &availability[i];
        let local = &cert.body.local;
        if local.network_id != statement.network_id
            || local.bundle_id != intent.bundle_id.0
            || local.leg_ordinal != statement.leg_ordinal
            || local.route != statement.route
            || local.authority_context_height != statement.authority_context_height
            || local.retention_until_height <= statement.expiry_height
            || cert.body.shared_evidence_digest != digest
            || usize::try_from(cert.body.shared_bytes).ok() != Some(bytes)
        {
            return Err(Error::Binding);
        }
        cert.verify(&authority).map_err(|_| Error::Authority)?;
        Ok(PrivateSettlementLegCommitmentV1 {
            ordinal: statement.leg_ordinal,
            route: statement.route,
            pool_id: statement.pool_id,
            asset_binding_commitment: statement.asset_binding_commitment,
            audit_policy_digest: statement.audit_policy_digest,
            payload_digest: local.payload_digest,
            availability_certificate_digest: cert.digest().map_err(|_| Error::CanonicalEncoding)?,
            delta_digest: deltas[i],
        })
    };
    let statement_digest = |i: usize| {
        shared.leg_statements[i]
            .digest()
            .map_err(|_| Error::CanonicalEncoding)
    };
    let manifest = PricedPrivateSettlementV1 {
        intent: intent.clone(),
        legs: [leg(0)?, leg(1)?],
        leg_statement_digests: [statement_digest(0)?, statement_digest(1)?],
        swap_statement: swap.clone(),
        swap_statement_digest: system
            .statement_digest(&resolved)
            .map_err(|_| Error::Binding)?,
        swap_proof_digest: private_swap_proof_digest_v1(&shared.apx_proof),
        shared_evidence_digest: digest,
    };
    manifest.validate().map_err(|_| Error::Binding)?;
    system
        .verify(&resolved, &shared.apx_proof)
        .map_err(|_| Error::Binding)?;
    Ok(manifest)
}
