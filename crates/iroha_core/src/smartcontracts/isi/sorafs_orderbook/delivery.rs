//! A buyer acknowledges one exact delivery by signing the receipt instruction itself.
//! The receipt inside remains signed by the provider. Neither signature delegates the other.

use super::{
    AccountId, InstructionExecutionError, RecordSorafsOrderbookSettlementReceipt, StateTransaction,
    WorldReadOnly, active_order_count, invalid_parameter, read_policy, read_status,
};
use crate::{
    execution_attempt::ExecutionAttemptError,
    query::signer_check::native_signed_transaction_frame_within_attempt_v1, state::StateReadOnly,
};
use iroha_crypto::Hash;
use iroha_data_model::{
    ValidationFail,
    isi::InstructionBox,
    sorafs::orderbook_submission::ORDERBOOK_TRANSACTION_MAX_CANONICAL_BYTES_V1,
    transaction::{Executable, SignedTransaction},
};

/// A transition in either direction must preserve the terms of every funded channel and bid.
/// The committed counters also cover unfilled asks, which have no custody record.
pub(crate) fn ensure_settlement_drained(world: &impl WorldReadOnly) -> Result<(), String> {
    let policy = read_policy(world).map_err(|error| error.to_string())?;
    let status = read_status(world).map_err(|error| error.to_string())?;
    match (policy, status) {
        (None, None) => Ok(()),
        (Some(_), Some(status)) => {
            let active = active_order_count(&status).map_err(|error| error.to_string())?;
            if active != 0 || status.open_settlement_channels != 0 {
                return Err(format!(
                    "SoraFS settlement change requires draining {active} active orders and {} open channels",
                    status.open_settlement_channels
                ));
            }
            Ok(())
        }
        _ => Err("SoraFS orderbook policy and ledger status disagree".into()),
    }
}

/// One-use custody of an authenticated original instruction. Only the executor can arm it.
pub(crate) struct DirectOrderbookAck {
    buyer: AccountId,
    entrypoint: Hash,
    policy: [u8; 32],
    receipt: blake3::Hash,
}

fn direct_context(tx: &StateTransaction<'_, '_>) -> bool {
    !crate::executor::is_initial_genesis_context(tx)
        && tx.genesis_execution_scope.is_none()
        && !tx.execution_callback_active()
        && tx.completing_obligation.is_none()
        && tx.native_execution.is_none()
        && tx.deferred_expectations.is_empty()
        && tx.world.runtime_selection.get() == tx.world.runtime_selection.canonical()
}

/// Arm only for the original External, after authenticating the exact singleton body.
/// Never charge the installed predecessor for verifying an additional signature.
pub(crate) fn capture_delivery_ack(
    tx: &mut StateTransaction<'_, '_>,
    signed: &SignedTransaction,
    instruction: &InstructionBox,
    index: usize,
    direct: bool,
) -> Result<Option<DirectOrderbookAck>, ValidationFail> {
    let Some(record) = instruction
        .as_any()
        .downcast_ref::<RecordSorafsOrderbookSettlementReceipt>()
    else {
        return Ok(None);
    };
    if !direct
        || index != 0
        || !direct_context(tx)
        || !crate::runtime::sorafs_reliability_enabled(tx.world.runtime_selection.get())
            .map_err(|error| ValidationFail::InternalError(error.to_string()))?
        || signed.network_id() != Some(tx.network_id())
        || !matches!(signed.instructions(), Executable::Instructions(items)
            if items.len() == 1 && items.first() == Some(instruction))
        || tx.current_entrypoint_index.is_none()
    {
        return Ok(None);
    }
    match native_signed_transaction_frame_within_attempt_v1(
        signed,
        ORDERBOOK_TRANSACTION_MAX_CANONICAL_BYTES_V1,
    ) {
        Ok(_) => {}
        Err(ExecutionAttemptError::Rejected(_)) => return Ok(None),
        Err(ExecutionAttemptError::Deferred(reason)) => return Err(tx.defer_execution(reason)),
    }
    let entrypoint = signed.hash_as_entrypoint();
    if tx.current_network_entrypoint_hash != Some(entrypoint)
        || tx.tx_call_hash != Some(Hash::from(entrypoint))
        || tx.current_tx_hash != Some(signed.hash())
    {
        return Ok(None);
    }
    Ok(Some(DirectOrderbookAck {
        buyer: signed.authority().clone(),
        entrypoint: Hash::from(entrypoint),
        policy: record.policy_digest,
        receipt: blake3::hash(&record.receipt_payload),
    }))
}

/// Consume the one-shot marker before any fallible receipt processing. A relayer may carry
/// the buyer's transaction unchanged, but its own transaction cannot acknowledge delivery.
pub(super) fn require_delivery_ack(
    tx: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    instruction: &RecordSorafsOrderbookSettlementReceipt,
) -> Result<bool, InstructionExecutionError> {
    let capture = tx.direct_orderbook_ack.take();
    if !crate::runtime::sorafs_reliability_enabled(tx.world.runtime_selection.get())
        .map_err(|error| super::corrupt_state(error.to_string()))?
    {
        return Ok(false);
    }
    if !direct_context(tx)
        || !capture.is_some_and(|ack| {
            &ack.buyer == authority
                && tx.tx_call_hash == Some(ack.entrypoint)
                && tx.current_network_entrypoint_hash.map(Hash::from) == Some(ack.entrypoint)
                && tx.current_tx_hash.map(Hash::from) == Some(ack.entrypoint)
                && tx.current_entrypoint_index.is_some()
                && ack.policy == instruction.policy_digest
                && ack.receipt == blake3::hash(&instruction.receipt_payload)
        })
    {
        return Err(invalid_parameter(
            "settlement requires the buyer's original signed delivery acknowledgement",
        ));
    }
    Ok(true)
}
