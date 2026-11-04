//! Preserve the exact payer identity until an admitted original reaches a native terminal state.

use iroha_data_model::{
    account::AccountId, institutional_fee::InstitutionalFeeProposalStatusV1,
    isi::error::InstructionExecutionError,
};
use mv::storage::StorageReadOnly as _;

use crate::state::WorldReadOnly;

/// Reject identity removal/rekey before any mutation while exact cancellation still needs it.
/// Expired time alone is not a committed terminal outcome. Terminal history remains untouched,
/// but does not create this pending-money restriction.
pub(crate) fn ensure_pending_payer_retained(
    world: &impl WorldReadOnly,
    account: &AccountId,
) -> Result<(), InstructionExecutionError> {
    // The frozen baseline has no installed institutional tables. Only its mapped handler
    // under the separate selected service may read and enforce the new protocol's originals.
    if super::selected_protocol(world)
        .map_err(super::invalid)?
        .is_none()
    {
        return Ok(());
    }
    for (key, original) in world
        .institutional_fee_proposals_v1()
        .range((account.clone(), [0; 32])..=(account.clone(), [u8::MAX; 32]))
    {
        let (payer, _) = key.as_tuple();
        if payer != &original.terms.account_id {
            return Err(super::invalid(
                "institutional payer key differs from its retained original",
            ));
        }
        if original.status == InstitutionalFeeProposalStatusV1::Pending {
            return Err(InstructionExecutionError::InvariantViolation(
                format!(
                    "account {account} is the retained payer of pending institutional proposal {}",
                    original.proposal_id,
                )
                .into(),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::smartcontracts::Execute;
    use iroha_data_model::isi::Unregister;

    #[test]
    fn unregister_pending_institutional_payer_preserves_original_and_account() {
        crate::institutional_fee::with_pending_original(|stx, original| {
            let account = &original.terms.account_id;
            let key = (account.clone(), original.proposal_id.into());
            let before = stx.world.accounts.get(account).unwrap().clone();
            let error = Unregister::account(account.clone())
                .execute(account, stx)
                .unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("retained payer of pending institutional proposal")
            );
            assert_eq!(stx.world.accounts.get(account), Some(&before));
            assert_eq!(
                stx.world.institutional_fee_proposals_v1.get(&key),
                Some(original)
            );
            assert!(
                stx.world
                    .institutional_fee_receipts_v1
                    .iter()
                    .next()
                    .is_none()
            );
        });
    }

    #[test]
    fn terminal_institutional_history_does_not_imply_pending_payment() {
        crate::institutional_fee::with_executed_original(|stx, original| {
            ensure_pending_payer_retained(&stx.world, &original.terms.account_id).unwrap();
            assert_eq!(original.status, InstitutionalFeeProposalStatusV1::Executed);
        });
    }
}
