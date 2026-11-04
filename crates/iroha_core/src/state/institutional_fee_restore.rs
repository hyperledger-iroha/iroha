//! Exact current/undo joins for the separately installed institutional payment tables.
//!
//! A snapshot supplies retained bytes, never execution or finality authority. These checks
//! reject inconsistent originals without consulting today's mutable multisig specification.

use std::collections::{BTreeMap, BTreeSet};

use crate::institutional_fee::{InstitutionalProposalKeyV1, InstitutionalReceiptKeyV1};
use iroha_crypto::Hash;
use iroha_data_model::{
    account::AccountId,
    institutional_fee::{
        InstitutionalFeeHeadV1, InstitutionalFeeProposalStatusV1, InstitutionalFeeProposalV1,
        InstitutionalFeeReceiptV1,
    },
};
use mv::storage::StorageReadOnly;

/// Validate one actual MV generation, never a mixture of current and rollback images.
pub(super) fn validate_cut(
    proposals: &impl StorageReadOnly<InstitutionalProposalKeyV1, InstitutionalFeeProposalV1>,
    receipts: &impl StorageReadOnly<InstitutionalReceiptKeyV1, InstitutionalFeeReceiptV1>,
    heads: &impl StorageReadOnly<AccountId, InstitutionalFeeHeadV1>,
) -> Result<(), String> {
    let mut executed = BTreeSet::new();
    for (key, proposal) in proposals.iter() {
        let (account, id) = key.as_tuple();
        proposal.validate()?;
        if account != &proposal.terms.account_id || id != proposal.proposal_id.as_ref() {
            return Err("institutional proposal key differs from its exact original".into());
        }
        crate::institutional_fee::validate_retained_proposal_spec(proposal)?;
        if proposal.status == InstitutionalFeeProposalStatusV1::Executed {
            executed.insert((account.clone(), *id));
        }
    }
    let mut seen = BTreeSet::new();
    let mut expected_heads: BTreeMap<AccountId, (u64, Hash)> = BTreeMap::new();
    for (key, receipt) in receipts.iter() {
        let (account, sequence) = key.as_tuple();
        receipt.validate()?;
        if account != &receipt.account_id || *sequence != receipt.sequence {
            return Err("institutional receipt key differs from its exact original".into());
        }
        let prior = expected_heads.get(account);
        let next = prior.map_or(Some(1), |(sequence, _)| sequence.checked_add(1));
        if next != Some(*sequence) || receipt.previous_receipt_hash != prior.map(|(_, hash)| *hash)
        {
            return Err("institutional receipt chain has a gap or substituted predecessor".into());
        }
        let proposal_key = (account.clone(), *receipt.proposal_id.as_ref());
        let proposal = proposals
            .get(&proposal_key)
            .ok_or("institutional receipt has no exact retained original proposal")?;
        if proposal.status != InstitutionalFeeProposalStatusV1::Executed
            || proposal.terms != receipt.terms
            || proposal.terms_hash != receipt.terms_hash
            || proposal.proposal_transaction_hash != receipt.proposal_transaction_hash
            || proposal.proposed_at_ms != receipt.proposed_at_ms
            || proposal.proposal_expires_at_ms != receipt.proposal_expires_at_ms
            || !seen.insert(proposal_key)
        {
            return Err("institutional receipt is not the sole exact executed occurrence".into());
        }
        expected_heads.insert(
            account.clone(),
            (
                *sequence,
                receipt.receipt_hash().map_err(|error| error.to_string())?,
            ),
        );
    }
    if executed != seen {
        return Err(
            "executed institutional proposal is missing its exact immutable receipt".into(),
        );
    }
    if heads.iter().count() != expected_heads.len() {
        return Err("institutional receipt head inventory differs from retained receipts".into());
    }
    for (account, head) in heads.iter() {
        head.validate().map_err(str::to_owned)?;
        if account != &head.account_id
            || expected_heads.get(account) != Some(&(head.sequence, head.receipt_hash))
        {
            return Err(
                "institutional receipt head does not identify its exact last receipt".into(),
            );
        }
    }
    Ok(())
}

/// Check both original generations before the World can be restored.
pub(super) fn validate_world(world: &super::World) -> Result<(), String> {
    validate_cut(
        &world.institutional_fee_proposals_v1.view(),
        &world.institutional_fee_receipts_v1.view(),
        &world.institutional_fee_heads_v1.view(),
    )
    .map_err(|error| format!("current institutional original: {error}"))?;
    validate_cut(
        &world.institutional_fee_proposals_v1.block_and_revert(),
        &world.institutional_fee_receipts_v1.block_and_revert(),
        &world.institutional_fee_heads_v1.block_and_revert(),
    )
    .map_err(|error| format!("rollback institutional original: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{StateTransaction, World};
    use mv::storage::Storage;

    fn original_world(stx: &StateTransaction<'_, '_>) -> World {
        let mut world = World::new();
        world.institutional_fee_proposals_v1 = Storage::from_snapshot_parts(
            stx.world
                .institutional_fee_proposals_v1
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
            BTreeMap::new(),
        );
        world.institutional_fee_receipts_v1 = Storage::from_snapshot_parts(
            stx.world
                .institutional_fee_receipts_v1
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
            BTreeMap::new(),
        );
        world.institutional_fee_heads_v1 = Storage::from_snapshot_parts(
            stx.world
                .institutional_fee_heads_v1
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
            BTreeMap::new(),
        );
        world
    }

    #[test]
    fn institutional_restore_requires_exact_executed_original_receipt_and_head() {
        crate::institutional_fee::with_executed_original(|stx, original| {
            let key = (
                original.terms.account_id.clone(),
                original.proposal_id.into(),
            );
            let world = original_world(stx);
            validate_world(&world).unwrap();
            {
                let mut block = world.block();
                block
                    .institutional_fee_proposals_v1
                    .remove(key.clone().into());
                block.commit();
            }
            assert!(
                validate_world(&world)
                    .unwrap_err()
                    .contains("current institutional")
            );

            let world = original_world(stx);
            {
                let mut block = world.block();
                block
                    .institutional_fee_receipts_v1
                    .remove((key.0.clone(), 1).into());
                block.commit();
            }
            assert!(
                validate_world(&world)
                    .unwrap_err()
                    .contains("missing its exact immutable receipt")
            );

            let world = original_world(stx);
            {
                let mut block = world.block();
                let mut head = block
                    .institutional_fee_heads_v1
                    .get(&key.0)
                    .unwrap()
                    .clone();
                head.receipt_hash = Hash::new(b"substituted receipt head");
                block.institutional_fee_heads_v1.insert(key.0.clone(), head);
                block.commit();
            }
            assert!(
                validate_world(&world)
                    .unwrap_err()
                    .contains("exact last receipt")
            );

            let world = original_world(stx);
            {
                let mut block = world.block();
                let mut receipt = block
                    .institutional_fee_receipts_v1
                    .get(&(key.0.clone(), 1))
                    .unwrap()
                    .clone();
                block
                    .institutional_fee_receipts_v1
                    .remove((key.0.clone(), 1).into());
                receipt.sequence = 2;
                block
                    .institutional_fee_receipts_v1
                    .insert((key.0.clone(), 2).into(), receipt);
                block.commit();
            }
            assert!(validate_world(&world).is_err());
        });
    }

    #[test]
    fn institutional_restore_validates_rollback_original_without_rewriting_current() {
        crate::institutional_fee::with_executed_original(|stx, original| {
            let key = (
                original.terms.account_id.clone(),
                original.proposal_id.into(),
            );
            let mut world = original_world(stx);
            let current = world
                .institutional_fee_proposals_v1
                .view()
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            let mut corrupt_original = original.clone();
            corrupt_original.original_multisig_spec.push(0);
            world.institutional_fee_proposals_v1 = Storage::from_snapshot_parts(
                current,
                BTreeMap::from([(key.clone().into(), Some(corrupt_original))]),
            );
            let error = validate_world(&world).unwrap_err();
            assert!(
                error.starts_with("rollback institutional original:"),
                "{error}"
            );
            assert_eq!(
                world.institutional_fee_proposals_v1.view().get(&key),
                Some(original)
            );
        });
    }
}
