//! Keys of the orders that can still trade, and of the open channels in expiry order.
//!
//! Closed orders and channels stay in the ledger for queries. Matching and maintenance under the
//! original rules read all of them, so their cost grows with history. The reliability rules keep
//! these empty-valued keys and read only what is live. No order or channel is open when a root
//! selects those rules ([`super::ensure_settlement_drained`]), so the index starts complete.

use std::str::FromStr;

use iroha_model_base::state_path::StatePath;
use mv::storage::StorageReadOnly;

use super::{
    InstructionExecutionError, OrderbookSettlementChannelRecord, StateTransaction, WorldReadOnly,
    corrupt_state,
};

const ORDER_PREFIX: &str = "sorafs_orderbook_active_order_v1_";
const CHANNEL_PREFIX: &str = "sorafs_orderbook_open_channel_v1_";

/// Does this root apply the reliability rules?
pub(super) fn selected(world: &impl WorldReadOnly) -> Result<bool, InstructionExecutionError> {
    crate::runtime::sorafs_reliability_enabled(world.runtime_selection())
        .map_err(|error| corrupt_state(error.to_string()))
}

fn path(text: &str) -> StatePath {
    StatePath::from_str(text).expect("fixed-size orderbook index key")
}

fn order_path(order_id: &[u8; 32]) -> StatePath {
    path(&format!("{ORDER_PREFIX}{}", hex::encode(order_id)))
}

fn channel_path(channel: &OrderbookSettlementChannelRecord) -> StatePath {
    path(&format!(
        "{CHANNEL_PREFIX}{:016x}_{}",
        channel.expires_at_unix,
        hex::encode(channel.channel_id)
    ))
}

fn add(tx: &mut StateTransaction<'_, '_>, key: StatePath) -> Result<(), InstructionExecutionError> {
    if selected(tx.world())?
        && tx
            .world
            .smart_contract_state
            .insert(key, Vec::new())
            .is_some()
    {
        return Err(corrupt_state("orderbook index entry already exists"));
    }
    Ok(())
}

fn remove(
    tx: &mut StateTransaction<'_, '_>,
    key: StatePath,
) -> Result<(), InstructionExecutionError> {
    if selected(tx.world())? && tx.world.smart_contract_state.remove(key).is_none() {
        return Err(corrupt_state("orderbook index entry is missing"));
    }
    Ok(())
}

/// Index an admitted order.
pub(super) fn add_order(
    tx: &mut StateTransaction<'_, '_>,
    order_id: &[u8; 32],
) -> Result<(), InstructionExecutionError> {
    add(tx, order_path(order_id))
}

/// Forget an order that was filled, cancelled, expired or lost its provider.
pub(super) fn remove_order(
    tx: &mut StateTransaction<'_, '_>,
    order_id: &[u8; 32],
) -> Result<(), InstructionExecutionError> {
    remove(tx, order_path(order_id))
}

/// Index a funded settlement channel.
pub(super) fn add_channel(
    tx: &mut StateTransaction<'_, '_>,
    channel: &OrderbookSettlementChannelRecord,
) -> Result<(), InstructionExecutionError> {
    add(tx, channel_path(channel))
}

/// Forget a channel that was settled in full or refunded.
pub(super) fn remove_channel(
    tx: &mut StateTransaction<'_, '_>,
    channel: &OrderbookSettlementChannelRecord,
) -> Result<(), InstructionExecutionError> {
    remove(tx, channel_path(channel))
}

fn identifier(text: &str) -> Result<[u8; 32], InstructionExecutionError> {
    let mut id = [0; 32];
    hex::decode_to_slice(text, &mut id)
        .map_err(|_| corrupt_state("malformed orderbook index key"))?;
    Ok(id)
}

/// Every order that can still trade, in the order of the stored records.
pub(super) fn orders(
    world: &impl WorldReadOnly,
) -> Result<Vec<[u8; 32]>, InstructionExecutionError> {
    let mut result = Vec::new();
    for (key, _) in world.smart_contract_state().range(path(ORDER_PREFIX)..) {
        let Some(id) = key.as_ref().strip_prefix(ORDER_PREFIX) else {
            break;
        };
        result.push(identifier(id)?);
    }
    Ok(result)
}

/// Up to `limit` open channels whose expiry has come, earliest first.
pub(super) fn expired_channels(
    world: &impl WorldReadOnly,
    now: u64,
    limit: usize,
) -> Result<Vec<[u8; 32]>, InstructionExecutionError> {
    let mut result = Vec::new();
    for (key, _) in world.smart_contract_state().range(path(CHANNEL_PREFIX)..) {
        let Some((expiry, id)) = key
            .as_ref()
            .strip_prefix(CHANNEL_PREFIX)
            .map(|suffix| suffix.split_once('_').unwrap_or((suffix, "")))
        else {
            break;
        };
        let expiry = u64::from_str_radix(expiry, 16)
            .map_err(|_| corrupt_state("malformed orderbook index key"))?;
        if expiry > now || result.len() == limit {
            break;
        }
        result.push(identifier(id)?);
    }
    Ok(result)
}
