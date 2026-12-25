//! One portable native lane/committee rule shared by execution and context authentication.
use crate::{
    nexus::{
        PRIVATE_SETTLEMENT_COMMITTEE_VALIDATORS_V1, PrivateSettlementCommitteeAuthorityV1,
        PrivateSettlementCommitteeSuiteV1, PrivateSettlementRouteV1,
        PrivateSettlementValidationError,
    },
    sumeragi_lanes::{SumeragiLaneMember, SumeragiLaneRecord, SumeragiLaneState},
};
use iroha_crypto::{Hash, HashOf};

/// Build the settlement authority that a native lane committee assigns to `route`.
///
/// The suite comes from the members' keys first. A BLS-normal authority carries the lane's
/// four proofs of possession in roster order; an ML-DSA-65 authority carries none, since its
/// certificates hold individual signatures and the lane record already admitted each
/// member's consensus proof of possession. Every authority a lane record yields goes through
/// this one rule.
///
/// This checks structure only. Callers verify BLS proofs of possession and the committed
/// assignment with [`validate_private_settlement_committee_assignment_v1`].
/// # Errors
/// A committee that is not four distinct members of one settlement suite, or whose
/// BLS proofs of possession have the wrong width.
pub fn private_settlement_authority_from_lane_committee_v1(
    route: PrivateSettlementRouteV1,
    committee: &[SumeragiLaneMember],
) -> Result<PrivateSettlementCommitteeAuthorityV1, PrivateSettlementValidationError> {
    let validators: Vec<_> = committee.iter().map(|member| member.peer.clone()).collect();
    let suite = PrivateSettlementCommitteeSuiteV1::of_validators(&validators)
        .map_err(|_| PrivateSettlementValidationError::InvalidCommitteeAuthority)?;
    let validator_pops = match suite {
        PrivateSettlementCommitteeSuiteV1::BlsNormal => {
            committee.iter().map(|member| member.pop.clone()).collect()
        }
        PrivateSettlementCommitteeSuiteV1::MlDsa65 => Vec::new(),
    };
    let authority = PrivateSettlementCommitteeAuthorityV1 {
        route,
        validator_set_hash: HashOf::new(&validators),
        validators,
        validator_pops,
    };
    authority.validate()?;
    Ok(authority)
}

/// Validate the exact fixed roster, its single suite and, for BLS, its proofs of possession.
///
/// A BLS-normal roster carries one verified proof of possession per member, which guards its
/// same-message aggregates against rogue keys. An ML-DSA-65 roster carries none: its
/// certificates hold individual signatures.
///
/// This checks cryptography only; it does not establish a committed assignment.
/// # Errors
/// Invalid geometry, ordering, validator hash, suite or proof of possession.
pub fn validate_private_settlement_authority_cryptography_v1(
    authority: &PrivateSettlementCommitteeAuthorityV1,
) -> Result<(), PrivateSettlementValidationError> {
    authority.validate()?;
    if authority.validators.len() != PRIVATE_SETTLEMENT_COMMITTEE_VALIDATORS_V1 {
        return Err(PrivateSettlementValidationError::InvalidCommitteeAuthority);
    }
    match authority.suite()? {
        PrivateSettlementCommitteeSuiteV1::BlsNormal => {
            if authority.validator_pops.len() != PRIVATE_SETTLEMENT_COMMITTEE_VALIDATORS_V1
                || authority
                    .validators
                    .iter()
                    .zip(&authority.validator_pops)
                    .any(|(validator, pop)| {
                        iroha_crypto::bls_normal_pop_verify(validator.public_key(), pop).is_err()
                    })
            {
                return Err(PrivateSettlementValidationError::InvalidCommitteeAuthority);
            }
        }
        PrivateSettlementCommitteeSuiteV1::MlDsa65 => {
            if !authority.validator_pops.is_empty() {
                return Err(PrivateSettlementValidationError::InvalidCommitteeAuthority);
            }
        }
    }
    Ok(())
}

/// Resolve one exact native incarnation at an authenticated Global anchor.
///
/// Callers establish the authenticity of `lanes`; deployment catalogs never grant authority.
/// # Errors
/// Missing, inactive, closed, universal, wrong-dataspace or substituted incarnation.
pub fn private_settlement_native_route_v1(
    lanes: &SumeragiLaneState,
    route: PrivateSettlementRouteV1,
    height: u64,
) -> Result<&SumeragiLaneRecord, PrivateSettlementValidationError> {
    lanes
        .lane(route.lane_id)
        .filter(|record| {
            height != 0
                && record.lane != iroha_model_base::topology::LaneId::SINGLE
                && record.dataspace == route.dataspace_id
                && record.admits_anchor(height)
                && Hash::from_marked_bytes(record.incarnation) == Some(route.lane_incarnation)
        })
        .ok_or(PrivateSettlementValidationError::InvalidCommitteeAuthority)
}

/// Compare the complete ordered roster against one committed lane record.
///
/// A BLS-normal roster must also carry the record's proofs of possession. An ML-DSA-65 roster
/// carries none; the lane record admitted its members' proofs when the committee was set.
/// Lifecycle of each Committee-role registry key must also be checked at the same height.
/// # Errors
/// Invalid roster cryptography, route or any ordered member/PoP substitution.
pub fn validate_private_settlement_committee_assignment_v1(
    lanes: &SumeragiLaneState,
    authority: &PrivateSettlementCommitteeAuthorityV1,
    height: u64,
) -> Result<(), PrivateSettlementValidationError> {
    validate_private_settlement_authority_cryptography_v1(authority)?;
    let record = private_settlement_native_route_v1(lanes, authority.route, height)?;
    let members_match = record.committee.len() == PRIVATE_SETTLEMENT_COMMITTEE_VALIDATORS_V1
        && record
            .committee
            .iter()
            .zip(&authority.validators)
            .all(|(member, validator)| member.peer == *validator);
    let pops_match = match authority.suite()? {
        PrivateSettlementCommitteeSuiteV1::BlsNormal => record
            .committee
            .iter()
            .zip(&authority.validator_pops)
            .all(|(member, pop)| member.pop == *pop),
        PrivateSettlementCommitteeSuiteV1::MlDsa65 => true,
    };
    if !members_match || !pops_match {
        return Err(PrivateSettlementValidationError::InvalidCommitteeAuthority);
    }
    Ok(())
}
