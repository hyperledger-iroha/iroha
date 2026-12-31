//! Fail-closed account-rekey guards for immutable Parliament bindings.

use iroha_data_model::{
    account::AccountId,
    governance::types::{GovernanceAttemptStatusV1, ProposalContentId, ProposalKind},
    isi::error::InstructionExecutionError,
    validation_fee::ValidationFeeTreasuryPayoutBindingV1,
};
use mv::storage::StorageReadOnly;

use crate::{
    governance::parliament::{
        MAX_PARLIAMENT_RANDOMNESS_REDRAWS_V1, canonical_governance_attempt_ids_v1,
        validate_parliament_randomness_redraw_lineage_v1,
    },
    state::{GovernanceProposalStatus, StateTransaction},
};

fn payout_binding_references_account(
    binding: &ValidationFeeTreasuryPayoutBindingV1,
    account: &AccountId,
) -> bool {
    &binding.treasury_account_id == account
        || &binding.pool_vault_account_id == account
        || &binding.reward_pool_account_id == account
        || binding
            .reference_provider_accounts
            .iter()
            .any(|provider| provider == account)
}

fn operator_bound_proposal_references_account(
    proposal: &ProposalKind,
    account: &AccountId,
) -> bool {
    if proposal
        .proposal_operator_v1()
        .is_some_and(|operator| operator == account)
    {
        return true;
    }
    match proposal {
        ProposalKind::ValidationFeePolicy(payload) => {
            &payload.policy.treasury_account_id == account
                || &payload.policy.reward_custody.reward_pool_account_id == account
        }
        ProposalKind::ValidationFeePayoutLifecycle(payload) => {
            payout_binding_references_account(&payload.payout_binding, account)
        }
        ProposalKind::ContractLifecycleGovernance(payload) => matches!(
            &payload.action,
            iroha_data_model::governance::types::ContractLifecycleGovernanceActionV1::OfferOwnership(
                offer,
            ) if &offer.new_owner == account
        ),
        ProposalKind::EconomicMandate(payload) => {
            payload.motion.recusals.binary_search(account).is_ok()
        }
        ProposalKind::DeployContract(_)
        | ProposalKind::RuntimeUpgrade(_)
        | ProposalKind::SccpRouteGovernance(_)
        | ProposalKind::SorafsProviderGovernance(_)
        | ProposalKind::MusubiRegistryGovernance(_)
        | ProposalKind::ContractEmergencyHold(_)
        | ProposalKind::GlobalDataTriggerPermissionGovernance(_) => false,
    }
}

fn terminal_status_matches_attempt(
    status: GovernanceProposalStatus,
    attempt_status: GovernanceAttemptStatusV1,
) -> bool {
    matches!(
        (status, attempt_status),
        (
            GovernanceProposalStatus::Rejected,
            GovernanceAttemptStatusV1::Rejected
        ) | (
            GovernanceProposalStatus::Superseded,
            GovernanceAttemptStatusV1::Superseded
        ) | (
            GovernanceProposalStatus::ExecutionFailed,
            GovernanceAttemptStatusV1::ExecutionFailed
        )
    )
}

/// Prove that a terminal operator-bound proposal has no remaining proposal-wide redraw.
///
/// This intentionally repeats the canonical history checks at the rekey boundary. A missing,
/// sparse, malformed, or proposal-mismatched history must not be mistaken for exhausted history.
fn terminal_operator_bound_retry_budget_is_exhausted(
    state_transaction: &StateTransaction<'_, '_>,
    proposal_id: [u8; 32],
    proposal: &crate::state::GovernanceProposalRecord,
) -> bool {
    let Some(operator) = proposal.kind.proposal_operator_v1() else {
        return false;
    };
    if proposal.kind.fingerprint() != proposal_id || operator != &proposal.proposer {
        return false;
    }

    let proposal_content_id = ProposalContentId::new(proposal_id);
    let attempts = canonical_governance_attempt_ids_v1(proposal_content_id)
        .filter_map(|attempt_id| {
            state_transaction
                .world
                .parliament_attempts
                .get(&attempt_id)
                .map(|attempt| (attempt_id, attempt))
        })
        .collect::<Vec<_>>();
    let Some((_, latest)) = attempts.last().copied() else {
        return false;
    };
    if latest.randomness_redraws_used_v1() != Ok(MAX_PARLIAMENT_RANDOMNESS_REDRAWS_V1)
        || !terminal_status_matches_attempt(proposal.status, latest.attempt().status)
        || validate_parliament_randomness_redraw_lineage_v1(
            attempts.iter().map(|(_, attempt)| *attempt),
        )
        .is_err()
    {
        return false;
    }

    attempts.iter().enumerate().all(|(index, entry)| {
        let (key, attempt) = *entry;
        let Ok(expected_sequence) = u32::try_from(index) else {
            return false;
        };
        key == attempt.attempt().id
            && attempt.attempt().sequence == expected_sequence
            && attempt.validate().is_ok()
            && attempt
                .validate_proposal_bindings_v1(&proposal.kind)
                .is_ok()
            && (index + 1 == attempts.len()
                || matches!(
                    attempt.attempt().status,
                    GovernanceAttemptStatusV1::Rejected
                        | GovernanceAttemptStatusV1::Superseded
                        | GovernanceAttemptStatusV1::ExecutionFailed
                ))
    })
}

/// Return whether the proposal binds its operator into its immutable fingerprint.
pub(super) const fn is_operator_bound_proposal(proposal: &ProposalKind) -> bool {
    proposal.proposal_operator_v1().is_some()
}

/// Reject a controller-derived account-ID change that would strand a hash-bound
/// Parliament member or invalidate an immutable proposal authorization.
pub(super) fn ensure_account_rekey_preserves_bindings(
    state_transaction: &StateTransaction<'_, '_>,
    old_account: &AccountId,
) -> Result<(), InstructionExecutionError> {
    if state_transaction
        .world
        .parliament_member_reference_counts
        .get(old_account)
        .copied()
        .is_some_and(crate::state::ParliamentMemberReferenceCountsV1::retains_citizenship_bond)
        || crate::state::parliament_anonymous_tables::retains_citizenship_bond(
            &state_transaction.world,
            old_account,
        )
    {
        return Err(InstructionExecutionError::InvariantViolation(
            format!(
                "cannot rekey account {old_account}: it is retained by an active or certified Parliament attempt"
            )
            .into(),
        ));
    }
    if crate::smartcontracts::isi::producer_finance::kept_account(state_transaction, old_account) {
        return Err(InstructionExecutionError::InvariantViolation(
            format!("cannot rekey account {old_account}: it is retained by a Parliament economic obligation").into(),
        ));
    }
    for (proposal_id, proposal) in state_transaction.world.governance_proposals.iter() {
        if !is_operator_bound_proposal(&proposal.kind)
            || (proposal.proposer != *old_account
                && !operator_bound_proposal_references_account(&proposal.kind, old_account))
        {
            continue;
        }
        let rekey_is_safe = matches!(
            proposal.status,
            GovernanceProposalStatus::Rejected
                | GovernanceProposalStatus::Superseded
                | GovernanceProposalStatus::ExecutionFailed
        ) && terminal_operator_bound_retry_budget_is_exhausted(
            state_transaction,
            *proposal_id,
            proposal,
        );
        if !rekey_is_safe {
            return Err(InstructionExecutionError::InvariantViolation(
                format!(
                    "cannot rekey account {old_account}: it is retained by a live, operational, retryable, or noncanonical operator-bound Parliament authorization"
                )
                .into(),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod economic_tests {
    use super::*;
    use crate::{
        governance::economic_authority::tests::example,
        runtime::{
            activate_additions_for_testing,
            catalog::additions::{PARLIAMENT_ANONYMOUS, PARLIAMENT_ECONOMICS},
        },
        state::{State, World},
    };
    use iroha_data_model::{
        block::BlockHeader,
        governance::economics::{digest, frame, sample_mandate},
    };
    use iroha_test_samples::ALICE_ID;

    #[test]
    fn rekey_does_not_strand_a_servicing_account_or_an_immutable_officer() {
        let proposal = ProposalKind::EconomicMandate(Box::new(example()));
        let m = sample_mandate();
        assert!(operator_bound_proposal_references_account(
            &proposal, &m.auditor
        ));
        assert!(!operator_bound_proposal_references_account(
            &proposal, &ALICE_ID
        ));
        let world = World::default();
        activate_additions_for_testing(&world, PARLIAMENT_ANONYMOUS.module).unwrap();
        activate_additions_for_testing(&world, PARLIAMENT_ECONOMICS.module).unwrap();
        let state = State::new_for_testing(
            world,
            crate::kura::Kura::blank_kura_for_testing(),
            crate::query::store::LiveQueryStore::start_test(),
        );
        let mut block = state.block(BlockHeader::new(
            std::num::NonZeroU64::new(1).unwrap(),
            None,
            None,
            1000,
            0,
        ));
        let mut tx = block.transaction();
        let key = format!("party/{}", hex::encode(digest(&m.custodian).unwrap()));
        tx.world
            .economic_records
            .insert(key.clone(), frame(&1_u64).unwrap());
        let error = ensure_account_rekey_preserves_bindings(&tx, &m.custodian).unwrap_err();
        assert!(error.to_string().contains("economic obligation"));
        ensure_account_rekey_preserves_bindings(&tx, &m.manager).unwrap();
        tx.world.economic_records.remove(key);
        ensure_account_rekey_preserves_bindings(&tx, &m.custodian).unwrap();

        // Someone who signed for an office keeps their ID until the motion is over.
        let key = format!("nominee/{}", hex::encode(digest(&m.custodian).unwrap()));
        for (until, kept) in [(1_001_u64, true), (1_000, false)] {
            tx.world
                .economic_records
                .insert(key.clone(), frame(&until).unwrap());
            let result = ensure_account_rekey_preserves_bindings(&tx, &m.custodian);
            assert_eq!(result.is_err(), kept, "{result:?}");
        }
    }
}
