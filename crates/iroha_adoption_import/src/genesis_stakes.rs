//! One-time import of the unchanged, self-funded Taira genesis stakes.
//! The private predecessor reader checks the registrations against the
//! authenticated storage keys, principal, activation, escrow and no unbonds.
//! This module must never be applied to later deposits or nominations.
use crate::{
    rekey_controller_id, retired_controller,
    transition_consensus::{SeatObligations, TransitionError},
};
use iroha_crypto::PublicKey;
use iroha_data_model::{account::AccountId, nexus::PublicLaneStakeShare};
use iroha_primitives::numeric::Quantity;
use std::collections::{BTreeMap, BTreeSet};

/// Authenticated registration with unchanged principal at the selected cut.
#[derive(Debug, Clone, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaGenesisSelfStakeV1")]
pub struct GenesisSelfStakeV1 {
    /// Original public lane.
    pub lane: u32,
    /// Retired controller identity of both owner and self-staker.
    pub retired: Vec<u8>,
    /// Original validator identity.
    pub peer: PublicKey,
    /// Exact outstanding self-stake from both authenticated cuts.
    pub principal: Quantity,
}

/// Current-format shares by lane and registered controller, retaining voting identity.
#[derive(Debug, Clone, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaBondedPrincipalV1")]
pub struct BondedPrincipalV1 {
    /// Voter attached to this holding.
    pub peer: PublicKey,
    /// Complete current stake-share record.
    pub share: PublicLaneStakeShare,
}

/// Build the current lots for the eight proven original self-stakes. The first
/// liable height of these principal amounts is the original genesis. Neither
/// the adoption height nor a new epoch may replace that height.
///
/// # Errors
/// Refuses any missing, duplicate or invalid shareholder, new voter, missing
/// obligation, zero principal or amount outside the staking precision.
pub fn stage_genesis_stakes(
    source: &[GenesisSelfStakeV1],
    required: &SeatObligations,
) -> Result<Vec<BondedPrincipalV1>, TransitionError> {
    let reject = TransitionError::Election;
    if source.len() != 8 || required.live.len() != 4 || required.historical != required.live {
        return Err(reject);
    }
    let mut peers = BTreeSet::new();
    let mut owners = BTreeMap::new();
    for row in source {
        let owner =
            AccountId::from_id_bytes(rekey_controller_id(&row.retired).map_err(|_| reject)?);
        if !owner.is_bound_to(&retired_controller(&row.retired).map_err(|_| reject)?)
            || !peers.insert((row.lane, row.peer.clone()))
            || row.principal.is_zero()
        {
            return Err(reject);
        }
        let share = PublicLaneStakeShare {
            lane_id: row.lane.into(),
            validator: owner.clone(),
            staker: owner.clone(),
            bonded: row.principal.clone(),
            lots: BTreeMap::from([(1, row.principal.clone())]),
            pending_unbonds: BTreeMap::new(),
            metadata: Default::default(),
        };
        share.validate_lots().map_err(|_| reject)?;
        if owners
            .insert(
                (row.lane, owner),
                BondedPrincipalV1 {
                    peer: row.peer.clone(),
                    share,
                },
            )
            .is_some()
        {
            return Err(reject);
        }
    }
    if peers.iter().filter(|(lane, _)| *lane == 0).count() != 4
        || required
            .live
            .iter()
            .any(|(peer, until)| *until == 0 || !peers.contains(&(0, peer.clone())))
    {
        return Err(reject);
    }
    Ok(owners.into_values().collect())
}

/// Check the independently read current positions, including all original
/// liability start heights, exact owners and the absence of pending exits.
///
/// # Errors
/// Rejects missing, additional, reassigned, unordered or altered holdings.
pub fn reconcile_genesis_stakes(
    source: &[GenesisSelfStakeV1],
    required: &SeatObligations,
    target: &[BondedPrincipalV1],
) -> Result<(), TransitionError> {
    if stage_genesis_stakes(source, required)? != target {
        return Err(TransitionError::Election);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{bytes, list, vectors};
    use iroha_crypto::{Algorithm, KeyPair};

    #[test]
    fn original_principal_and_liability_must_both_survive() {
        let data = vectors();
        let rows = list(&data, "positive");
        let mut regs = Vec::new();
        let mut required = SeatObligations::default();
        for (i, r) in rows.iter().take(4).enumerate() {
            let peer = KeyPair::from_seed(vec![i as u8 + 1; 32], Algorithm::BlsNormal)
                .public_key()
                .clone();
            required.live.insert(peer.clone(), 100);
            for lane in [0, 2] {
                regs.push(GenesisSelfStakeV1 {
                    lane,
                    retired: bytes(r, "retired_id_hex"),
                    peer: peer.clone(),
                    principal: Quantity::one(),
                });
            }
        }
        required.historical = required.live.clone();
        let target = stage_genesis_stakes(&regs, &required).unwrap();
        // A fifth seat that actually served cannot disappear from the stake import.
        let mut served = required.clone();
        let fifth = KeyPair::from_seed(vec![5; 32], Algorithm::BlsNormal);
        served.historical.insert(fifth.public_key().clone(), 100);
        assert_eq!(
            stage_genesis_stakes(&regs, &served),
            Err(TransitionError::Election)
        );
        let mut changed = target.clone();
        changed[0].share.lots = BTreeMap::from([(2, Quantity::one())]);
        assert!(reconcile_genesis_stakes(&regs, &required, &changed).is_err());
        let mut changed = target.clone();
        changed[0].share.staker = changed[1].share.staker.clone();
        assert!(reconcile_genesis_stakes(&regs, &required, &changed).is_err());
        assert!(reconcile_genesis_stakes(&regs, &required, &target[..7]).is_err());
        regs.reverse();
        reconcile_genesis_stakes(&regs, &required, &target).unwrap();
        regs[0] = regs[1].clone();
        assert!(stage_genesis_stakes(&regs, &required).is_err());
    }
}
