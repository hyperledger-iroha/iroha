//! A direct Global payment opens one native allowance. Only a separately signed
//! reverse movement may reduce it. An exhausted row stays exhausted on replay.

use super::*;
use crate::execution_attempt::{
    canonical_decode_attempt_error, canonical_decode_control_attempt_error, canonical_policy_decode,
};
use iroha_crypto::HashOf;
use iroha_data_model::{
    isi::{NativePaymentPartialReturnLink, NativePaymentReturnLink},
    transaction::SignedTransaction,
};
use iroha_model_base::state_path::StatePath;

pub(super) struct AllowanceWrite {
    pub(super) key: StatePath,
    pub(super) value: Vec<u8>,
}

fn invalid(message: &'static str) -> Error {
    Error::InvariantViolation(message.into())
}

/// Prepare exactly one row under the same exclusive transaction as the asset plan.
/// Ordinary transfers, escrow batches and callbacks cannot manufacture a return link.
pub(super) fn prepare(
    stx: &StateTransaction<'_, '_>,
    authority: &AccountId,
    instruction: &SettleAtomic,
    intent_hash: Hash,
) -> Result<Option<AllowanceWrite>, Error> {
    let full = instruction.metadata().get("native_payment_full_return");
    let partial = instruction.metadata().get("native_payment_partial_return");
    let direct = stx.direct_payment_id.as_ref() == Some(instruction.settlement_id())
        && instruction.settlement_id().owner() == authority
        && instruction.escrows().as_slice().is_empty();
    let movement = match instruction.movements().as_slice() {
        [movement]
            if direct
                && movement.source.account() == authority
                && movement.source.scope() == &AssetBalanceScope::Global =>
        {
            movement
        }
        _ if full.is_none() && partial.is_none() => return Ok(None),
        _ => {
            return Err(invalid(
                "return requires one directly signed receiver-owned Global debit",
            ));
        }
    };
    let source = stx
        .current_tx_hash
        .ok_or_else(|| invalid("missing direct payment source"))?;
    let world = &stx.world;
    let malformed = |error| {
        world.attempt_error_to_instruction_error(canonical_decode_attempt_error(error, |_| {
            invalid("invalid native payment return link")
        }))
    };
    let link = match (full, partial) {
        (None, None) => None,
        (Some(_), Some(_)) => return Err(invalid("ambiguous native payment return link")),
        (Some(json), None) => Some((
            norito::core::classify_decode_attempt(|| {
                json.try_into_any::<NativePaymentReturnLink>()
            })
            .map_err(malformed)?,
            None,
        )),
        (None, Some(json)) => {
            let link = norito::core::classify_decode_attempt(|| {
                json.try_into_any::<NativePaymentPartialReturnLink>()
            })
            .map_err(malformed)?;
            Some((link.original, Some(link.part)))
        }
    };
    let (key, row) = if let Some((link, part)) = link {
        let original = world
            .settlement_receipts
            .get(&link.original_settlement_id)
            .ok_or_else(|| invalid("return requires a successful original payment"))?;
        let SettlementDetails::Atomic(details) = &original.details else {
            return Err(invalid("return original must be atomic"));
        };
        let [paid] = details.movements.as_slice() else {
            return Err(invalid("return original must have one movement"));
        };
        let reverse_id =
            norito::core::classify_decode_attempt(|| link.settlement_id(authority.clone(), part))
                .map_err(malformed)?;
        if link.network != stx.network_id
            || details.intent_hash != link.original_intent_hash
            || !details.escrow_ids.is_empty()
            || &original.authority != link.original_settlement_id.owner()
            || paid.source.account() != &original.authority
            || movement.source != paid.destination
            || movement.destination() != paid.source
            || instruction.settlement_id() != &reverse_id
            || (part.is_none() && movement.quantity != paid.quantity)
            || (part.is_some() && movement.quantity >= paid.quantity)
        {
            return Err(invalid(
                "return differs from the original payment or authorized reverse terms",
            ));
        }
        let key = NativePaymentReturnLink::allowance_path(details.intent_hash);
        let bytes = world
            .smart_contract_state
            .get(&key)
            .ok_or_else(|| invalid("original has no native payment return allowance"))?;
        let (carrier, remaining): (HashOf<SignedTransaction>, Quantity) = canonical_policy_decode(
            Some(world),
            bytes,
            norito::canonical_decode_limits(bytes.len()),
        )
        .map_err(|error| {
            world.attempt_error_to_instruction_error(canonical_decode_control_attempt_error(
                error,
                |_| invalid("invalid native payment return allowance"),
            ))
        })?;
        if carrier != link.original_transaction || remaining > paid.quantity {
            return Err(invalid(
                "return does not bind the original successful carrier",
            ));
        }
        let remaining = remaining
            .checked_sub(&movement.quantity)
            .map_err(|_| invalid("return exceeds remaining original principal"))?;
        (key, (carrier, remaining))
    } else {
        let key = NativePaymentReturnLink::allowance_path(intent_hash);
        if world.smart_contract_state.get(&key).is_some() {
            return Err(invalid("payment return allowance already exists"));
        }
        (key, (source, movement.quantity.clone()))
    };
    let value = norito::core::classify_decode_attempt(|| norito::encode_canonical(&row))
        .map_err(malformed)?;
    Ok(Some(AllowanceWrite { key, value }))
}
