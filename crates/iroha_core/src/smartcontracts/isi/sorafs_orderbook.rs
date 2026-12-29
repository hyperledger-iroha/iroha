//! Authoritative SoraFS orderbook policy and signed-payload ledger handlers.

use std::{
    collections::{BTreeMap, BTreeSet},
    str::FromStr,
    sync::OnceLock,
};

use iroha_crypto::Algorithm;
use iroha_data_model::{
    account::AccountId,
    events::data::sorafs::{
        SorafsGatewayEvent, SorafsOrderbookLedgerEvent, SorafsOrderbookLedgerEventKind,
    },
    isi::{
        error::{InstructionExecutionError, InvalidParameterError},
        sorafs::{
            CancelSorafsOrderbookOrder, MaintainSorafsOrderbook, MatchSorafsOrderbook,
            RecordSorafsOrderbookSettlementReceipt, SetSorafsOrderbookPolicy,
            SubmitSorafsOrderbookOrder,
        },
    },
    permission::Permission,
    query::{
        error::{FindError, QueryExecutionFail},
        sorafs::prelude::{
            FindSorafsOrderbookCancellationByOrderId, FindSorafsOrderbookChannelById,
            FindSorafsOrderbookChannels, FindSorafsOrderbookEvents, FindSorafsOrderbookOrderById,
            FindSorafsOrderbookOrders, FindSorafsOrderbookPolicy, FindSorafsOrderbookReceiptById,
            FindSorafsOrderbookReceipts, FindSorafsOrderbookStatus, FindSorafsOrderbookTradeById,
            FindSorafsOrderbookTrades,
        },
    },
    sorafs::{
        capacity::ProviderId,
        orderbook::{
            ORDERBOOK_MAX_FILLS_PER_EXECUTION_V1, ORDERBOOK_MAX_MAINTENANCE_ITEMS_V1,
            ORDERBOOK_MAX_OPEN_ORDERS_V1, ORDERBOOK_MAX_OPEN_SETTLEMENT_CHANNELS_V1,
            ORDERBOOK_MAX_RECEIPTS_PER_CHANNEL_V1, ORDERBOOK_QUERY_MAX_EVENT_PAGE_BYTES_V1,
            ORDERBOOK_QUERY_MAX_INSPECTED_RECORDS_V1, ORDERBOOK_QUERY_MAX_ITEMS_V1,
            ORDERBOOK_QUERY_MAX_READ_BYTES_V1, OrderbookAdmissionPolicyRecord,
            OrderbookBidEscrowBindingV1, OrderbookCancellationRecord, OrderbookFinalizedCursorV1,
            OrderbookFinalizedEventPageV1, OrderbookFinalizedEventV1, OrderbookLedgerStatusV1,
            OrderbookOrderPageV1, OrderbookOrderRecord, OrderbookOrderStatusV1,
            OrderbookOwnerNonceRecord, OrderbookSettlementChannelPageV1,
            OrderbookSettlementChannelRecord, OrderbookSettlementChannelStatusV1,
            OrderbookSettlementIndexRecord, OrderbookSettlementRangeRecord,
            OrderbookSettlementReceiptPageV1, OrderbookSettlementReceiptRecord,
            OrderbookTradePageV1, OrderbookTradeRecord, orderbook_order_escrow_id,
            orderbook_settlement_escrow_id,
        },
        reserve::ReserveLifecycleStage,
    },
    state_path::StatePath,
};
use iroha_primitives::{json::Json, numeric::Quantity};
use mv::storage::StorageReadOnly;
use norito::{DecodeLimits, decode_from_bytes_with_limits};
use sorafs_manifest::{
    XorQuantity,
    orderbook::{
        BYTES_PER_GIB, OrderCancelReasonV1, OrderRequestV1, OrderSideV1, OrderTierV1,
        OrderbookSignatureV1, TradeEventV1, bid_order_escrow_requirement_v1,
        decode_order_cancel_v1, decode_order_request_v1, decode_settlement_receipt_v1,
        derive_orderbook_settlement_channel_id_v1, derive_orderbook_trade_id_v1,
        deterministic_settlement_split_v1, match_orders_v1, trade_escrow_requirement_v1,
        trade_fee_requirement_v1, verify_order_cancel_signature_v1,
        verify_order_request_signature_v1, verify_settlement_receipt_signature_v1,
    },
    provider_advert::SignatureAlgorithm,
};

use super::*;
use crate::smartcontracts::ValidSingularQuery;
use crate::state::{StateTransaction, WorldReadOnly};

const POLICY_STATE_KEY: &str = "sorafs_orderbook_policy_v1";
const STATUS_STATE_KEY: &str = "sorafs_orderbook_status_v1";
const ORDER_STATE_KEY_PREFIX: &str = "sorafs_orderbook_order_v1_";
const NONCE_STATE_KEY_PREFIX: &str = "sorafs_orderbook_nonce_v1_";
const RECEIPT_STATE_KEY_PREFIX: &str = "sorafs_orderbook_receipt_v1_";
const RECEIPT_INDEX_KEY_PREFIX: &str = "sorafs_orderbook_receipt_index_v1_";
const TRADE_STATE_KEY_PREFIX: &str = "sorafs_orderbook_trade_v1_";
const CHANNEL_STATE_KEY_PREFIX: &str = "sorafs_orderbook_channel_v1_";
const EVENT_STATE_KEY_PREFIX: &str = "sorafs_orderbook_event_v1_";
const EVENT_JOURNAL_HEAD_STATE_KEY: &str = "sorafs_orderbook_event_head_v1";
const NONCE_KEY_DOMAIN_V1: &[u8] = b"sorafs.orderbook.owner-nonce-state.v1";
const STATE_MAX_BYTES: usize = 2 * 1024 * 1024;
const STATE_LIMITS: DecodeLimits = DecodeLimits::new(
    ORDERBOOK_MAX_RECEIPTS_PER_CHANNEL_V1 as usize,
    STATE_MAX_BYTES,
    ORDERBOOK_MAX_RECEIPTS_PER_CHANNEL_V1 as usize * 8,
    STATE_MAX_BYTES * 2,
    64,
);

#[derive(Clone, Debug, PartialEq, Eq, norito::NoritoSerialize, norito::NoritoDeserialize)]
struct OrderbookPersistedEventV1 {
    sequence: u64,
    target_block_height: u64,
    event_index: u32,
    event: SorafsOrderbookLedgerEvent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, norito::NoritoSerialize, norito::NoritoDeserialize)]
struct OrderbookEventJournalHeadV1 {
    last_sequence: u64,
    last_target_block_height: u64,
    last_event_index: u32,
}

fn invalid_parameter(message: impl Into<String>) -> InstructionExecutionError {
    InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
        message.into(),
    ))
}

fn corrupt_state(message: impl Into<String>) -> InstructionExecutionError {
    InstructionExecutionError::InvariantViolation(message.into().into())
}

#[allow(clippy::too_many_arguments)]
fn emit_orderbook_event(
    state_transaction: &mut StateTransaction<'_, '_>,
    kind: SorafsOrderbookLedgerEventKind,
    order_id: Option<[u8; 32]>,
    trade_id: Option<[u8; 32]>,
    channel_id: Option<[u8; 32]>,
    receipt_id: Option<[u8; 32]>,
    provider_id: Option<ProviderId>,
    book_revision: u64,
    authority: &AccountId,
    now_unix: u64,
) -> Result<(), InstructionExecutionError> {
    let committed_parent_height = u64::try_from(state_transaction.block_hashes().len())
        .map_err(|_| corrupt_state("committed orderbook parent height does not fit into u64"))?;
    let target_block_height = committed_parent_height
        .checked_add(1)
        .ok_or_else(|| corrupt_state("orderbook event target block height overflow"))?;
    let executing_block_height = state_transaction._curr_block.height().get();
    if target_block_height != executing_block_height {
        return Err(corrupt_state(format!(
            "orderbook event target height {target_block_height} does not match executing block height {executing_block_height}"
        )));
    }
    let occurred_at_unix_ms = now_unix
        .checked_mul(1_000)
        .ok_or_else(|| corrupt_state("orderbook event timestamp overflow"))?;
    let event = SorafsOrderbookLedgerEvent {
        kind,
        order_id,
        trade_id,
        channel_id,
        receipt_id,
        provider_id,
        book_revision,
        authority: authority.clone(),
        occurred_at_unix_ms,
    };
    let head = read_event_journal_head(state_transaction.world())?;
    ensure_no_event_after_head(state_transaction.world(), head)?;
    let (sequence, event_index) = match head {
        Some(head) => {
            let sequence = head
                .last_sequence
                .checked_add(1)
                .ok_or_else(|| corrupt_state("orderbook event sequence overflow"))?;
            let event_index = match head.last_target_block_height.cmp(&target_block_height) {
                core::cmp::Ordering::Less => 0,
                core::cmp::Ordering::Equal => head
                    .last_event_index
                    .checked_add(1)
                    .ok_or_else(|| corrupt_state("orderbook event block index overflow"))?,
                core::cmp::Ordering::Greater => {
                    return Err(corrupt_state(
                        "orderbook event target height regressed behind the journal head",
                    ));
                }
            };
            (sequence, event_index)
        }
        None => {
            let policy = read_policy(state_transaction.world())?
                .ok_or_else(|| corrupt_state("first orderbook event has no active policy"))?;
            let status = read_status(state_transaction.world())?
                .ok_or_else(|| corrupt_state("first orderbook event has no ledger status"))?;
            let counters_empty = status.open_orders == 0
                && status.partially_filled_orders == 0
                && status.filled_orders == 0
                && status.cancelled_orders == 0
                && status.expired_orders == 0
                && status.provider_revoked_orders == 0
                && status.trades == 0
                && status.settlement_receipts == 0
                && status.settlement_channels == 0
                && status.open_settlement_channels == 0
                && status.book_revision == 0
                && status.last_match_scan_book_revision == 0
                && status.next_admission_sequence == 1
                && status.next_trade_sequence == 1;
            if kind != SorafsOrderbookLedgerEventKind::PolicyActivated
                || order_id.is_some()
                || trade_id.is_some()
                || channel_id.is_some()
                || receipt_id.is_some()
                || provider_id.is_some()
                || policy.policy.revision != 1
                || !counters_empty
            {
                return Err(corrupt_state(
                    "orderbook event journal must begin with initial policy activation",
                ));
            }
            (1, 0)
        }
    };
    let key = event_key(sequence);
    if state_transaction
        .world
        .smart_contract_state
        .get(&key)
        .is_some()
    {
        return Err(corrupt_state(
            "orderbook event journal sequence already exists",
        ));
    }
    let record = OrderbookPersistedEventV1 {
        sequence,
        target_block_height,
        event_index,
        event: event.clone(),
    };
    validate_persisted_event(&record, sequence)?;
    let next_head = OrderbookEventJournalHeadV1 {
        last_sequence: sequence,
        last_target_block_height: target_block_height,
        last_event_index: event_index,
    };
    let encoded_record = encode_state(&record, "orderbook committed event")?;
    let encoded_head = encode_state(&next_head, "orderbook event journal head")?;
    state_transaction
        .world
        .smart_contract_state
        .insert(key, encoded_record);
    state_transaction
        .world
        .smart_contract_state
        .insert(event_journal_head_key().clone(), encoded_head);
    state_transaction
        .world
        .emit_events(Some(SorafsGatewayEvent::OrderbookLedger(event)));
    Ok(())
}

fn has_permission(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    permission: &str,
) -> bool {
    let required = Permission::new(permission.to_owned(), Json::new(()));
    if state_transaction
        .world
        .account_permissions
        .get(authority)
        .is_some_and(|permissions| permissions.iter().any(|candidate| candidate == &required))
    {
        return true;
    }

    state_transaction
        .world
        .account_roles_iter(authority)
        .filter_map(|role_id| state_transaction.world.roles.get(role_id))
        .any(|role| role.permissions().any(|candidate| candidate == &required))
}

fn require_permission(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    permission: &str,
) -> Result<(), InstructionExecutionError> {
    if has_permission(state_transaction, authority, permission) {
        Ok(())
    } else {
        Err(invalid_parameter(format!(
            "permission {permission} required for authoritative SoraFS orderbook operation"
        )))
    }
}

fn policy_key() -> &'static StatePath {
    static KEY: OnceLock<StatePath> = OnceLock::new();
    KEY.get_or_init(|| StatePath::from_str(POLICY_STATE_KEY).expect("static state key is valid"))
}

fn status_key() -> &'static StatePath {
    static KEY: OnceLock<StatePath> = OnceLock::new();
    KEY.get_or_init(|| StatePath::from_str(STATUS_STATE_KEY).expect("static state key is valid"))
}

fn digest_key(prefix: &str, digest: [u8; 32]) -> StatePath {
    StatePath::from_str(&format!("{prefix}{}", hex::encode(digest)))
        .expect("static prefix plus lowercase hex is a valid state key")
}

fn order_key(order_id: [u8; 32]) -> StatePath {
    digest_key(ORDER_STATE_KEY_PREFIX, order_id)
}

fn receipt_key(receipt_id: [u8; 32]) -> StatePath {
    digest_key(RECEIPT_STATE_KEY_PREFIX, receipt_id)
}

fn receipt_index_key(channel_id: [u8; 32]) -> StatePath {
    digest_key(RECEIPT_INDEX_KEY_PREFIX, channel_id)
}

fn trade_key(trade_id: [u8; 32]) -> StatePath {
    digest_key(TRADE_STATE_KEY_PREFIX, trade_id)
}

fn channel_key(channel_id: [u8; 32]) -> StatePath {
    digest_key(CHANNEL_STATE_KEY_PREFIX, channel_id)
}

fn event_key(sequence: u64) -> StatePath {
    StatePath::from_str(&format!("{EVENT_STATE_KEY_PREFIX}{sequence:016x}"))
        .expect("static prefix plus fixed-width lowercase hex is a valid state key")
}

fn event_journal_head_key() -> &'static StatePath {
    static KEY: OnceLock<StatePath> = OnceLock::new();
    KEY.get_or_init(|| {
        StatePath::from_str(EVENT_JOURNAL_HEAD_STATE_KEY).expect("static state key is valid")
    })
}

fn nonce_key(owner: &AccountId) -> StatePath {
    let mut hasher = blake3::Hasher::new();
    hasher.update(NONCE_KEY_DOMAIN_V1);
    hasher.update(owner.to_string().as_bytes());
    digest_key(NONCE_STATE_KEY_PREFIX, *hasher.finalize().as_bytes())
}

fn encode_state<T: norito::core::NoritoSerialize>(
    value: &T,
    label: &str,
) -> Result<Vec<u8>, InstructionExecutionError> {
    norito::to_bytes(value)
        .map_err(|error| corrupt_state(format!("failed to encode {label}: {error}")))
}

fn decode_state<T>(bytes: &[u8], label: &str) -> Result<T, InstructionExecutionError>
where
    for<'de> T: norito::core::NoritoDeserialize<'de> + norito::core::NoritoSerialize,
{
    if bytes.len() > STATE_MAX_BYTES {
        return Err(corrupt_state(format!(
            "{label} state exceeds {STATE_MAX_BYTES} bytes"
        )));
    }
    let value = decode_from_bytes_with_limits::<T>(bytes, STATE_LIMITS)
        .map_err(|error| corrupt_state(format!("failed to decode {label}: {error}")))?;
    let canonical = encode_state(&value, label)?;
    if canonical != bytes {
        return Err(corrupt_state(format!(
            "{label} state is not exact canonical Norito"
        )));
    }
    Ok(value)
}

fn validate_persisted_event(
    record: &OrderbookPersistedEventV1,
    expected_sequence: u64,
) -> Result<(), InstructionExecutionError> {
    if record.sequence == 0
        || record.sequence != expected_sequence
        || record.target_block_height == 0
        || record.event.occurred_at_unix_ms == 0
    {
        return Err(corrupt_state(
            "stored orderbook event cursor metadata is invalid",
        ));
    }
    for (label, digest) in [
        ("order", record.event.order_id),
        ("trade", record.event.trade_id),
        ("channel", record.event.channel_id),
        ("receipt", record.event.receipt_id),
    ] {
        if digest == Some([0; 32]) {
            return Err(corrupt_state(format!(
                "stored orderbook event has a zero {label} identifier"
            )));
        }
    }
    if record
        .event
        .provider_id
        .is_some_and(|provider_id| provider_id.as_bytes() == &[0; 32])
    {
        return Err(corrupt_state(
            "stored orderbook event has a zero provider identifier",
        ));
    }
    let shape_is_valid = match record.event.kind {
        SorafsOrderbookLedgerEventKind::PolicyActivated => {
            record.event.order_id.is_none()
                && record.event.trade_id.is_none()
                && record.event.channel_id.is_none()
                && record.event.receipt_id.is_none()
                && record.event.provider_id.is_none()
        }
        SorafsOrderbookLedgerEventKind::OrderAdmitted => {
            record.event.order_id.is_some()
                && record.event.trade_id.is_none()
                && record.event.channel_id.is_none()
                && record.event.receipt_id.is_none()
        }
        SorafsOrderbookLedgerEventKind::OrderCancelled
        | SorafsOrderbookLedgerEventKind::OrderExpired => {
            record.event.order_id.is_some()
                && record.event.trade_id.is_none()
                && record.event.channel_id.is_none()
                && record.event.receipt_id.is_none()
                && record.event.provider_id.is_none()
        }
        SorafsOrderbookLedgerEventKind::OrderProviderRevoked => {
            record.event.order_id.is_some()
                && record.event.trade_id.is_none()
                && record.event.channel_id.is_none()
                && record.event.receipt_id.is_none()
                && record.event.provider_id.is_some()
        }
        SorafsOrderbookLedgerEventKind::TradeMatched => {
            record.event.order_id.is_some()
                && record.event.trade_id.is_some()
                && record.event.channel_id.is_some()
                && record.event.receipt_id.is_none()
                && record.event.provider_id.is_some()
        }
        SorafsOrderbookLedgerEventKind::ChannelExpired => {
            record.event.order_id.is_none()
                && record.event.trade_id.is_some()
                && record.event.channel_id.is_some()
                && record.event.receipt_id.is_none()
                && record.event.provider_id.is_some()
        }
        SorafsOrderbookLedgerEventKind::ReceiptRecorded => {
            record.event.order_id.is_none()
                && record.event.trade_id.is_some()
                && record.event.channel_id.is_some()
                && record.event.receipt_id.is_some()
                && record.event.provider_id.is_some()
        }
    };
    if !shape_is_valid {
        return Err(corrupt_state(
            "stored orderbook event payload shape is invalid",
        ));
    }
    Ok(())
}

fn validate_event_successor(
    previous: Option<&OrderbookPersistedEventV1>,
    current: &OrderbookPersistedEventV1,
) -> Result<(), InstructionExecutionError> {
    let Some(previous) = previous else {
        if current.sequence != 1 || current.event_index != 0 {
            return Err(corrupt_state(
                "orderbook event journal does not begin at sequence one and block index zero",
            ));
        }
        return Ok(());
    };
    if previous
        .sequence
        .checked_add(1)
        .is_none_or(|next| current.sequence != next)
    {
        return Err(corrupt_state(
            "orderbook event journal sequence is not contiguous",
        ));
    }
    match previous
        .target_block_height
        .cmp(&current.target_block_height)
    {
        core::cmp::Ordering::Less if current.event_index == 0 => Ok(()),
        core::cmp::Ordering::Equal
            if previous
                .event_index
                .checked_add(1)
                .is_some_and(|next| current.event_index == next) =>
        {
            Ok(())
        }
        _ => Err(corrupt_state(
            "orderbook event journal block height/index ordering is invalid",
        )),
    }
}

fn read_persisted_event(
    world: &impl WorldReadOnly,
    sequence: u64,
) -> Result<Option<OrderbookPersistedEventV1>, InstructionExecutionError> {
    if sequence == 0 {
        return Err(corrupt_state(
            "orderbook event sequence zero cannot be read",
        ));
    }
    let Some(bytes) = world.smart_contract_state().get(&event_key(sequence)) else {
        return Ok(None);
    };
    let record: OrderbookPersistedEventV1 = decode_state(bytes, "orderbook committed event")?;
    validate_persisted_event(&record, sequence)?;
    Ok(Some(record))
}

fn read_event_journal_head(
    world: &impl WorldReadOnly,
) -> Result<Option<OrderbookEventJournalHeadV1>, InstructionExecutionError> {
    let Some(bytes) = world.smart_contract_state().get(event_journal_head_key()) else {
        return Ok(None);
    };
    let head: OrderbookEventJournalHeadV1 = decode_state(bytes, "orderbook event journal head")?;
    if head.last_sequence == 0 || head.last_target_block_height == 0 {
        return Err(corrupt_state(
            "stored orderbook event journal head is invalid",
        ));
    }
    let record = read_persisted_event(world, head.last_sequence)?
        .ok_or_else(|| corrupt_state("orderbook event journal head references a missing event"))?;
    if record.target_block_height != head.last_target_block_height
        || record.event_index != head.last_event_index
    {
        return Err(corrupt_state(
            "orderbook event journal head does not match its terminal event",
        ));
    }
    let predecessor = if head.last_sequence == 1 {
        None
    } else {
        let predecessor_sequence = head.last_sequence - 1;
        Some(
            read_persisted_event(world, predecessor_sequence)?.ok_or_else(|| {
                corrupt_state(format!(
                    "orderbook event journal is missing terminal predecessor sequence {predecessor_sequence}"
                ))
            })?,
        )
    };
    validate_event_successor(predecessor.as_ref(), &record)?;
    Ok(Some(head))
}

fn ensure_no_event_after_head(
    world: &impl WorldReadOnly,
    head: Option<OrderbookEventJournalHeadV1>,
) -> Result<(), InstructionExecutionError> {
    let prefix_start =
        StatePath::from_str(EVENT_STATE_KEY_PREFIX).expect("static event prefix is valid");
    let first_event_key = world
        .smart_contract_state()
        .range(prefix_start..)
        .next()
        .and_then(|(key, _)| {
            key.to_string()
                .starts_with(EVENT_STATE_KEY_PREFIX)
                .then_some(key)
        });
    match (head, first_event_key) {
        (None, None) => return Ok(()),
        (None, Some(_)) => {
            return Err(corrupt_state(
                "orderbook event journal contains records without a head",
            ));
        }
        (Some(_), Some(key)) if *key == event_key(1) => {}
        (Some(_), _) => {
            return Err(corrupt_state(
                "orderbook event journal does not begin at sequence one",
            ));
        }
    }
    let start = head.map_or_else(
        || StatePath::from_str(EVENT_STATE_KEY_PREFIX).expect("static event prefix is valid"),
        |head| event_key(head.last_sequence),
    );
    for (key, _) in world.smart_contract_state().range(start..) {
        let rendered = key.to_string();
        if !rendered.starts_with(EVENT_STATE_KEY_PREFIX) {
            break;
        }
        if head.is_some_and(|head| *key == event_key(head.last_sequence)) {
            continue;
        }
        return Err(corrupt_state(
            "orderbook event journal contains a record beyond its head",
        ));
    }
    Ok(())
}

fn block_time_unix(
    state_transaction: &StateTransaction<'_, '_>,
) -> Result<u64, InstructionExecutionError> {
    let now = state_transaction.block_unix_timestamp_ms() / 1_000;
    if now == 0 {
        return Err(invalid_parameter(
            "authoritative orderbook operations require a non-zero block timestamp",
        ));
    }
    Ok(now)
}

fn read_policy(
    world: &impl WorldReadOnly,
) -> Result<Option<OrderbookAdmissionPolicyRecord>, InstructionExecutionError> {
    let Some(bytes) = world.smart_contract_state().get(policy_key()) else {
        return Ok(None);
    };
    let record: OrderbookAdmissionPolicyRecord = decode_state(bytes, "orderbook policy")?;
    record
        .policy
        .validate()
        .map_err(|error| corrupt_state(format!("invalid stored orderbook policy: {error}")))?;
    let expected = record
        .policy
        .digest()
        .map_err(|error| corrupt_state(format!("failed to digest stored policy: {error}")))?;
    if expected != record.policy_digest || record.activated_at_unix == 0 {
        return Err(corrupt_state(
            "stored orderbook policy digest or activation timestamp is invalid",
        ));
    }
    Ok(Some(record))
}

fn read_status(
    world: &impl WorldReadOnly,
) -> Result<Option<OrderbookLedgerStatusV1>, InstructionExecutionError> {
    let Some(bytes) = world.smart_contract_state().get(status_key()) else {
        return Ok(None);
    };
    let status: OrderbookLedgerStatusV1 = decode_state(bytes, "orderbook ledger status")?;
    if status.updated_at_unix == 0
        || status.next_admission_sequence == 0
        || status.next_trade_sequence == 0
        || status.last_match_scan_book_revision > status.book_revision
        || status.open_settlement_channels > status.settlement_channels
        || status.open_settlement_channels > u64::from(ORDERBOOK_MAX_OPEN_SETTLEMENT_CHANNELS_V1)
        || status
            .open_orders
            .checked_add(status.partially_filled_orders)
            .and_then(|count| count.checked_add(status.filled_orders))
            .and_then(|count| count.checked_add(status.cancelled_orders))
            .and_then(|count| count.checked_add(status.expired_orders))
            .and_then(|count| count.checked_add(status.provider_revoked_orders))
            .is_none()
    {
        return Err(corrupt_state(
            "stored orderbook ledger status counters or timestamp are invalid",
        ));
    }
    Ok(Some(status))
}

fn active_status(
    state_transaction: &StateTransaction<'_, '_>,
    now: u64,
) -> Result<OrderbookLedgerStatusV1, InstructionExecutionError> {
    let status = read_status(state_transaction.world())?
        .ok_or_else(|| corrupt_state("active orderbook policy has no ledger status record"))?;
    if status.updated_at_unix > now {
        return Err(corrupt_state(
            "stored orderbook ledger status is later than the current block",
        ));
    }
    Ok(status)
}

fn encode_status(status: &OrderbookLedgerStatusV1) -> Result<Vec<u8>, InstructionExecutionError> {
    encode_state(status, "orderbook ledger status")
}

fn active_order_count(status: &OrderbookLedgerStatusV1) -> Result<u64, InstructionExecutionError> {
    status
        .open_orders
        .checked_add(status.partially_filled_orders)
        .ok_or_else(|| corrupt_state("orderbook active-order counter overflow"))
}

fn advance_book_revision(
    status: &mut OrderbookLedgerStatusV1,
) -> Result<u64, InstructionExecutionError> {
    status.book_revision = status
        .book_revision
        .checked_add(1)
        .ok_or_else(|| corrupt_state("orderbook book revision overflow"))?;
    Ok(status.book_revision)
}

fn active_policy(
    state_transaction: &StateTransaction<'_, '_>,
    supplied_digest: [u8; 32],
) -> Result<(OrderbookAdmissionPolicyRecord, u64), InstructionExecutionError> {
    let now = block_time_unix(state_transaction)?;
    let record = read_policy(state_transaction.world())?
        .ok_or_else(|| invalid_parameter("SoraFS orderbook admission policy is not configured"))?;
    if record.activated_at_unix > now {
        return Err(corrupt_state(
            "stored orderbook policy activation is later than the current block",
        ));
    }
    if supplied_digest != record.policy_digest {
        return Err(invalid_parameter(format!(
            "orderbook policy digest mismatch: supplied {}, active {}",
            hex::encode(supplied_digest),
            hex::encode(record.policy_digest)
        )));
    }
    Ok((record, now))
}

fn require_governed_orderbook_authority(
    authority: &AccountId,
    governed_authority: &AccountId,
    role: &str,
) -> Result<(), InstructionExecutionError> {
    if authority != governed_authority {
        return Err(invalid_parameter(format!(
            "orderbook {role} authority {authority} does not match governed authority {governed_authority}"
        )));
    }
    Ok(())
}

fn canonical_owner(
    owner_bytes: &[u8],
    authority: &AccountId,
) -> Result<AccountId, InstructionExecutionError> {
    let literal = core::str::from_utf8(owner_bytes)
        .map_err(|_| invalid_parameter("orderbook owner account must be canonical UTF-8 I105"))?;
    let parsed = AccountId::parse_encoded(literal).map_err(|error| {
        invalid_parameter(format!(
            "invalid orderbook owner account: {}",
            error.reason()
        ))
    })?;
    if parsed.canonical().as_bytes() != owner_bytes {
        return Err(invalid_parameter(
            "orderbook owner account must be exact canonical I105 bytes",
        ));
    }
    let owner = parsed.account_id().clone();
    if owner.subject_id() != authority.subject_id() {
        return Err(invalid_parameter(format!(
            "orderbook owner {owner} does not match transaction authority {authority}"
        )));
    }
    Ok(owner)
}

fn ensure_payload_signer(
    authority: &AccountId,
    signature: &OrderbookSignatureV1,
) -> Result<(), InstructionExecutionError> {
    if signature.algorithm != SignatureAlgorithm::Ed25519 {
        return Err(invalid_parameter(
            "orderbook payload signer must use Ed25519",
        ));
    }
    let public_key = authority.try_signatory().ok_or_else(|| {
        invalid_parameter(
            "first-release orderbook payload admission requires a single-signatory account",
        )
    })?;
    let (algorithm, payload) = public_key
        .try_to_bytes()
        .map_err(|error| invalid_parameter(format!("invalid authority public key: {error}")))?;
    if algorithm != Algorithm::Ed25519 || payload != signature.public_key.as_slice() {
        return Err(invalid_parameter(
            "embedded orderbook payload signer does not match the transaction authority",
        ));
    }
    Ok(())
}

fn read_nonce(
    world: &impl WorldReadOnly,
    owner: &AccountId,
) -> Result<Option<OrderbookOwnerNonceRecord>, InstructionExecutionError> {
    let key = nonce_key(owner);
    let Some(bytes) = world.smart_contract_state().get(&key) else {
        return Ok(None);
    };
    let record: OrderbookOwnerNonceRecord = decode_state(bytes, "orderbook owner nonce")?;
    if record.owner.subject_id() != owner.subject_id() || record.highest_nonce == 0 {
        return Err(corrupt_state(
            "stored orderbook owner nonce has an invalid owner or zero high-water",
        ));
    }
    Ok(Some(record))
}

fn ensure_nonce_advances(
    world: &impl WorldReadOnly,
    owner: &AccountId,
    nonce: u64,
) -> Result<(), InstructionExecutionError> {
    if let Some(current) = read_nonce(world, owner)?
        && nonce <= current.highest_nonce
    {
        return Err(invalid_parameter(format!(
            "orderbook nonce {nonce} is stale or replayed; highest committed nonce is {}",
            current.highest_nonce
        )));
    }
    Ok(())
}

fn write_nonce(
    state_transaction: &mut StateTransaction<'_, '_>,
    owner: &AccountId,
    nonce: u64,
) -> Result<(), InstructionExecutionError> {
    let record = OrderbookOwnerNonceRecord {
        owner: owner.clone(),
        highest_nonce: nonce,
    };
    let encoded = encode_state(&record, "orderbook owner nonce")?;
    state_transaction
        .world
        .smart_contract_state
        .insert(nonce_key(owner), encoded);
    Ok(())
}

fn read_order(
    world: &impl WorldReadOnly,
    order_id: [u8; 32],
) -> Result<Option<OrderbookOrderRecord>, InstructionExecutionError> {
    let key = order_key(order_id);
    let Some(bytes) = world.smart_contract_state().get(&key) else {
        return Ok(None);
    };
    let record: OrderbookOrderRecord = decode_state(bytes, "orderbook order")?;
    if record.order_id != order_id
        || record.order_id == [0; 32]
        || record.admitted_policy_digest == [0; 32]
        || record.admitted_at_unix == 0
        || record.admission_sequence == 0
        || record.updated_at_unix < record.admitted_at_unix
    {
        return Err(corrupt_state("stored orderbook order metadata is invalid"));
    }
    let order = decode_order_request_v1(&record.canonical_order)
        .map_err(|error| corrupt_state(format!("invalid stored order payload: {error}")))?;
    verify_order_request_signature_v1(&order)
        .map_err(|error| corrupt_state(format!("invalid stored order signature: {error}")))?;
    ensure_payload_signer(&record.owner, &order.signature).map_err(|error| {
        corrupt_state(format!(
            "stored order signer does not match its authoritative owner: {error}"
        ))
    })?;
    if order.expiry_unix <= record.admitted_at_unix {
        return Err(corrupt_state(
            "stored order expiry is not later than its admission timestamp",
        ));
    }
    let owner_literal = core::str::from_utf8(&order.owner_account)
        .map_err(|_| corrupt_state("stored order owner is not UTF-8"))?;
    let owner = AccountId::parse_encoded(owner_literal)
        .map_err(|error| corrupt_state(format!("invalid stored order owner: {error}")))?;
    if owner.canonical().as_bytes() != order.owner_account
        || owner.account_id().subject_id() != record.owner.subject_id()
        || order.order_id != record.order_id
    {
        return Err(corrupt_state(
            "stored order payload does not match authoritative order metadata",
        ));
    }
    match (
        &order.side,
        &record.bid_escrow,
        record.provider_id,
        order.provider_id,
    ) {
        (OrderSideV1::Bid, Some(binding), None, None)
            if binding.escrow_id == orderbook_order_escrow_id(order.order_id)
                && !binding.initial_xor_locked.is_zero() => {}
        (OrderSideV1::Ask, None, Some(provider_id), Some(signed_provider_id))
            if provider_id.as_bytes() == &signed_provider_id => {}
        _ => {
            return Err(corrupt_state(
                "stored orderbook custody/provider binding does not match its signed order",
            ));
        }
    }
    let no_cancel = record.canonical_cancel.is_none()
        && record.cancelled_at_unix.is_none()
        && record.cancelled_policy_digest.is_none();
    let lifecycle_is_consistent = match record.status {
        OrderbookOrderStatusV1::Open => no_cancel && record.remaining_gib == order.quantity_gib,
        OrderbookOrderStatusV1::PartiallyFilled => {
            no_cancel && record.remaining_gib > 0 && record.remaining_gib < order.quantity_gib
        }
        OrderbookOrderStatusV1::Filled => no_cancel && record.remaining_gib == 0,
        OrderbookOrderStatusV1::Cancelled => {
            record.remaining_gib > 0
                && record.remaining_gib <= order.quantity_gib
                && record.canonical_cancel.is_some()
                && record.cancelled_at_unix.is_some()
                && record
                    .cancelled_policy_digest
                    .is_some_and(|digest| digest != [0; 32])
        }
        OrderbookOrderStatusV1::Expired => {
            no_cancel
                && record.remaining_gib > 0
                && record.remaining_gib <= order.quantity_gib
                && record.updated_at_unix >= order.expiry_unix
        }
        OrderbookOrderStatusV1::ProviderRevoked => {
            no_cancel
                && order.side == OrderSideV1::Ask
                && record.remaining_gib > 0
                && record.remaining_gib <= order.quantity_gib
        }
    };
    if !lifecycle_is_consistent {
        return Err(corrupt_state(
            "stored orderbook order lifecycle state is inconsistent",
        ));
    }
    if let Some(canonical_cancel) = record.canonical_cancel.as_ref() {
        let cancel = decode_order_cancel_v1(canonical_cancel)
            .map_err(|error| corrupt_state(format!("invalid stored cancellation: {error}")))?;
        verify_order_cancel_signature_v1(&cancel).map_err(|error| {
            corrupt_state(format!("invalid stored cancellation signature: {error}"))
        })?;
        ensure_payload_signer(&record.owner, &cancel.signature).map_err(|error| {
            corrupt_state(format!(
                "stored cancellation signer does not match its authoritative owner: {error}"
            ))
        })?;
        let cancel_owner_literal = core::str::from_utf8(&cancel.owner_account)
            .map_err(|_| corrupt_state("stored cancellation owner is not UTF-8"))?;
        let cancel_owner = AccountId::parse_encoded(cancel_owner_literal).map_err(|error| {
            corrupt_state(format!("invalid stored cancellation owner: {error}"))
        })?;
        if cancel_owner.canonical().as_bytes() != cancel.owner_account
            || cancel_owner.account_id().subject_id() != record.owner.subject_id()
            || cancel.order_id != record.order_id
            || cancel.nonce <= order.nonce
            || record
                .cancelled_at_unix
                .is_none_or(|cancelled_at| cancelled_at < record.admitted_at_unix)
        {
            return Err(corrupt_state(
                "stored cancellation does not match authoritative order metadata",
            ));
        }
    }
    Ok(Some(record))
}

fn validate_order_policy(
    order: &OrderRequestV1,
    policy: &OrderbookAdmissionPolicyRecord,
    now: u64,
) -> Result<(), InstructionExecutionError> {
    if policy.policy.paused {
        return Err(invalid_parameter(
            "new SoraFS orderbook submissions are paused by governance",
        ));
    }
    if order.remaining_gib != order.quantity_gib {
        return Err(invalid_parameter(
            "new order submission must start with remaining_gib equal to quantity_gib",
        ));
    }
    if order.quantity_gib < policy.policy.min_order_gib
        || order.quantity_gib > policy.policy.max_order_gib
    {
        return Err(invalid_parameter(format!(
            "order quantity {} is outside governed bounds {}..={} GiB",
            order.quantity_gib, policy.policy.min_order_gib, policy.policy.max_order_gib
        )));
    }
    let price_tick = XorQuantity::try_from_micro(u128::from(policy.policy.price_tick_micro_xor))
        .map_err(|error| {
            invalid_parameter(format!("invalid governed order price tick: {error}"))
        })?;
    let price_is_aligned = order
        .price_per_gib
        .as_quantity()
        .try_div_decimal_exact(price_tick.as_quantity().as_numeric())
        .is_ok_and(|quotient| quotient.scale() == 0);
    if !price_is_aligned {
        return Err(invalid_parameter(format!(
            "order price {} is not aligned to governed tick {} micro-XOR",
            order.price_per_gib, policy.policy.price_tick_micro_xor
        )));
    }
    if order.maker_fee_bps > policy.policy.max_maker_fee_bps
        || order.taker_fee_bps > policy.policy.max_taker_fee_bps
    {
        return Err(invalid_parameter(
            "order maker or taker fee exceeds the active governance policy",
        ));
    }
    let lifetime = order
        .expiry_unix
        .checked_sub(now)
        .filter(|lifetime| *lifetime > 0)
        .ok_or_else(|| invalid_parameter("order is expired at ledger admission"))?;
    if lifetime > policy.policy.max_order_lifetime_secs {
        return Err(invalid_parameter(format!(
            "order lifetime {lifetime} seconds exceeds governed maximum {}",
            policy.policy.max_order_lifetime_secs
        )));
    }
    Ok(())
}

fn provider_binding_is_current(
    world: &impl WorldReadOnly,
    provider_id: ProviderId,
    owner: &AccountId,
) -> bool {
    world
        .provider_owners()
        .get(&provider_id)
        .is_some_and(|registered| registered.subject_id() == owner.subject_id())
}

fn provider_advert_is_eligible(
    world: &impl WorldReadOnly,
    provider_id: ProviderId,
    owner: &AccountId,
) -> bool {
    provider_binding_is_current(world, provider_id, owner)
        && matches!(
            super::sorafs_reserve::read_provider(world, provider_id),
            Ok(Some(account))
                if account.terms.provider_account.subject_id() == owner.subject_id()
                    && account.lifecycle_stage != ReserveLifecycleStage::Default
        )
}

fn read_trade(
    world: &impl WorldReadOnly,
    trade_id: [u8; 32],
) -> Result<Option<OrderbookTradeRecord>, InstructionExecutionError> {
    let key = trade_key(trade_id);
    let Some(bytes) = world.smart_contract_state().get(&key) else {
        return Ok(None);
    };
    let record: OrderbookTradeRecord = decode_state(bytes, "orderbook trade")?;
    if record.trade_id != trade_id
        || record.trade_id == [0; 32]
        || record.maker_order_id == [0; 32]
        || record.taker_order_id == [0; 32]
        || record.maker_order_id == record.taker_order_id
        || record.trade_sequence == 0
        || record.channel_id == [0; 32]
        || record.book_revision == 0
        || record.recorded_at_unix == 0
    {
        return Err(corrupt_state("stored orderbook trade metadata is invalid"));
    }
    let trade: TradeEventV1 = decode_state(&record.canonical_trade, "orderbook trade payload")?;
    trade
        .validate()
        .map_err(|error| corrupt_state(format!("invalid stored orderbook trade: {error}")))?;
    let expected_channel = derive_orderbook_settlement_channel_id_v1(&trade).map_err(|error| {
        corrupt_state(format!("failed to derive stored trade channel: {error}"))
    })?;
    if trade.trade_id != record.trade_id
        || trade.maker_order_id != record.maker_order_id
        || trade.taker_order_id != record.taker_order_id
        || expected_channel != record.channel_id
        || trade.timestamp_unix != record.recorded_at_unix
    {
        return Err(corrupt_state(
            "stored orderbook trade payload does not match authoritative metadata",
        ));
    }
    Ok(Some(record))
}

fn read_channel(
    world: &impl WorldReadOnly,
    channel_id: [u8; 32],
) -> Result<Option<OrderbookSettlementChannelRecord>, InstructionExecutionError> {
    let key = channel_key(channel_id);
    let Some(bytes) = world.smart_contract_state().get(&key) else {
        return Ok(None);
    };
    let record: OrderbookSettlementChannelRecord =
        decode_state(bytes, "orderbook settlement channel")?;
    let lifecycle_is_consistent = match record.status {
        OrderbookSettlementChannelStatusV1::Open => {
            record.remaining_bytes > 0 && !record.remaining_xor_locked.is_zero()
        }
        OrderbookSettlementChannelStatusV1::Closed => {
            record.remaining_bytes == 0
                && record.remaining_xor_locked.is_zero()
                && record.remaining_fee_xor_locked.is_zero()
        }
        OrderbookSettlementChannelStatusV1::Expired => {
            record.remaining_bytes > 0
                && record.remaining_xor_locked.is_zero()
                && record.remaining_fee_xor_locked.is_zero()
        }
    };
    if record.channel_id != channel_id
        || record.channel_id == [0; 32]
        || record.trade_id == [0; 32]
        || record.total_bytes == 0
        || record.remaining_bytes > record.total_bytes
        || record.initial_xor_locked.is_zero()
        || record.remaining_xor_locked > record.initial_xor_locked
        || record.initial_fee_xor_locked > record.initial_xor_locked
        || record.remaining_fee_xor_locked > record.initial_fee_xor_locked
        || record.remaining_fee_xor_locked > record.remaining_xor_locked
        || record.opened_at_unix == 0
        || record.expires_at_unix <= record.opened_at_unix
        || record.updated_at_unix < record.opened_at_unix
        || !lifecycle_is_consistent
    {
        return Err(corrupt_state(
            "stored orderbook settlement channel is inconsistent",
        ));
    }
    let trade = read_trade(world, record.trade_id)?
        .ok_or_else(|| corrupt_state("stored orderbook channel references a missing trade"))?;
    if trade.channel_id != record.channel_id {
        return Err(corrupt_state(
            "stored orderbook channel does not match its trade",
        ));
    }
    let trade_payload: TradeEventV1 =
        decode_state(&trade.canonical_trade, "orderbook channel trade payload")?;
    let expected_total_bytes = trade_payload
        .filled_gib
        .checked_mul(BYTES_PER_GIB)
        .ok_or_else(|| corrupt_state("stored orderbook channel byte capacity overflow"))?;
    let expected_initial = trade_escrow_requirement_v1(&trade_payload).map_err(|error| {
        corrupt_state(format!(
            "failed to derive stored channel custody from its trade: {error}"
        ))
    })?;
    let expected_fee = trade_fee_requirement_v1(&trade_payload).map_err(|error| {
        corrupt_state(format!(
            "failed to derive stored channel fee custody from its trade: {error}"
        ))
    })?;
    if record.total_bytes != expected_total_bytes
        || record.initial_xor_locked != expected_initial
        || record.initial_fee_xor_locked != expected_fee
    {
        return Err(corrupt_state(
            "stored orderbook channel economics do not match its immutable trade",
        ));
    }
    Ok(Some(record))
}

fn read_receipt(
    world: &impl WorldReadOnly,
    receipt_id: [u8; 32],
) -> Result<Option<OrderbookSettlementReceiptRecord>, InstructionExecutionError> {
    let key = receipt_key(receipt_id);
    let Some(bytes) = world.smart_contract_state().get(&key) else {
        return Ok(None);
    };
    let record: OrderbookSettlementReceiptRecord =
        decode_state(bytes, "orderbook settlement receipt")?;
    if record.receipt_id != receipt_id
        || record.receipt_id == [0; 32]
        || record.channel_id == [0; 32]
        || record.trade_id == [0; 32]
        || record.admitted_policy_digest == [0; 32]
        || record.admitted_at_unix == 0
    {
        return Err(corrupt_state(
            "stored orderbook settlement receipt metadata is invalid",
        ));
    }
    let receipt = decode_settlement_receipt_v1(&record.canonical_receipt)
        .map_err(|error| corrupt_state(format!("invalid stored settlement receipt: {error}")))?;
    verify_settlement_receipt_signature_v1(&receipt).map_err(|error| {
        corrupt_state(format!(
            "invalid stored settlement receipt signature: {error}"
        ))
    })?;
    let channel = read_channel(world, record.channel_id)?
        .ok_or_else(|| corrupt_state("stored settlement receipt references a missing channel"))?;
    ensure_payload_signer(&channel.provider, &receipt.settlement_signature).map_err(|error| {
        corrupt_state(format!(
            "stored settlement signer does not match its channel provider: {error}"
        ))
    })?;
    if receipt.receipt_id != record.receipt_id
        || receipt.channel_id != record.channel_id
        || receipt.trade_id != record.trade_id
    {
        return Err(corrupt_state(
            "stored settlement receipt payload does not match authoritative metadata",
        ));
    }
    let index = read_receipt_index(world, record.channel_id)?.ok_or_else(|| {
        corrupt_state("stored settlement receipt has no authoritative channel index")
    })?;
    let indexed_range = index
        .ranges
        .iter()
        .find(|range| range.receipt_id == record.receipt_id)
        .ok_or_else(|| {
            corrupt_state("stored settlement receipt is absent from its channel index")
        })?;
    if index.trade_id != record.trade_id
        || indexed_range.start != receipt.range.start
        || indexed_range.end != receipt.range.end
        || indexed_range.issued_at_unix != receipt.issued_at_unix
    {
        return Err(corrupt_state(
            "stored settlement receipt does not match its channel index",
        ));
    }
    Ok(Some(record))
}

fn validate_receipt_index(
    index: &OrderbookSettlementIndexRecord,
    channel_id: [u8; 32],
) -> Result<(), InstructionExecutionError> {
    if index.channel_id != channel_id
        || index.channel_id == [0; 32]
        || index.trade_id == [0; 32]
        || index.ranges.is_empty()
        || index.ranges.len() > ORDERBOOK_MAX_RECEIPTS_PER_CHANNEL_V1 as usize
    {
        return Err(corrupt_state(
            "stored orderbook receipt index header is invalid",
        ));
    }
    let mut previous: Option<&OrderbookSettlementRangeRecord> = None;
    let mut receipt_ids = std::collections::BTreeSet::new();
    for range in &index.ranges {
        if range.receipt_id == [0; 32]
            || !receipt_ids.insert(range.receipt_id)
            || range.start >= range.end
            || range.issued_at_unix == 0
            || previous.is_some_and(|prior| {
                (prior.start, prior.end, prior.receipt_id)
                    >= (range.start, range.end, range.receipt_id)
                    || prior.end > range.start
            })
        {
            return Err(corrupt_state(
                "stored orderbook receipt index is unsorted, overlapping, or malformed",
            ));
        }
        previous = Some(range);
    }
    Ok(())
}

fn read_receipt_index(
    world: &impl WorldReadOnly,
    channel_id: [u8; 32],
) -> Result<Option<OrderbookSettlementIndexRecord>, InstructionExecutionError> {
    let key = receipt_index_key(channel_id);
    let Some(bytes) = world.smart_contract_state().get(&key) else {
        return Ok(None);
    };
    let index: OrderbookSettlementIndexRecord =
        decode_state(bytes, "orderbook settlement receipt index")?;
    validate_receipt_index(&index, channel_id)?;
    Ok(Some(index))
}

#[derive(Clone)]
struct WorkingLedgerOrder {
    record: OrderbookOrderRecord,
    order: OrderRequestV1,
}

struct PlannedFill {
    trade: TradeEventV1,
    trade_record: OrderbookTradeRecord,
    channel: OrderbookSettlementChannelRecord,
    bid_order_id: [u8; 32],
    escrow_amount: Quantity,
}

fn load_active_orders(
    world: &impl WorldReadOnly,
) -> Result<Vec<WorkingLedgerOrder>, InstructionExecutionError> {
    let start = StatePath::from_str(ORDER_STATE_KEY_PREFIX).expect("static state prefix is valid");
    let mut active = Vec::new();
    let mut sequences = BTreeSet::new();
    for (key, payload) in world.smart_contract_state().range(start..) {
        if !key.to_string().starts_with(ORDER_STATE_KEY_PREFIX) {
            break;
        }
        let candidate: OrderbookOrderRecord = decode_state(payload, "orderbook order")?;
        if order_key(candidate.order_id) != *key {
            return Err(corrupt_state(
                "authoritative orderbook order key does not match its record",
            ));
        }
        let record = read_order(world, candidate.order_id)?.ok_or_else(|| {
            corrupt_state("authoritative orderbook order disappeared during matching read")
        })?;
        if !matches!(
            record.status,
            OrderbookOrderStatusV1::Open | OrderbookOrderStatusV1::PartiallyFilled
        ) {
            continue;
        }
        if !sequences.insert(record.admission_sequence) {
            return Err(corrupt_state(
                "authoritative orderbook contains duplicate admission sequences",
            ));
        }
        let mut order = decode_order_request_v1(&record.canonical_order)
            .map_err(|error| corrupt_state(format!("invalid stored order: {error}")))?;
        order.remaining_gib = record.remaining_gib;
        active.push(WorkingLedgerOrder { record, order });
        if active.len() > ORDERBOOK_MAX_OPEN_ORDERS_V1 as usize {
            return Err(corrupt_state(
                "authoritative orderbook exceeds its open-order ceiling",
            ));
        }
    }
    Ok(active)
}

fn best_crossing_pair(
    orders: &[WorkingLedgerOrder],
    excluded_order_ids: &BTreeSet<[u8; 32]>,
    now: u64,
) -> Option<(usize, usize)> {
    best_crossing_pair_with_work(
        orders,
        excluded_order_ids,
        now,
        &mut MatchCandidateWorkV1::default(),
    )
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct MatchCandidateWorkV1 {
    order_filter_visits: usize,
    bid_sort_comparisons: usize,
    ask_sort_comparisons: usize,
    alternative_ask_visits: usize,
    bid_candidate_visits: usize,
}

fn best_crossing_pair_with_work(
    orders: &[WorkingLedgerOrder],
    excluded_order_ids: &BTreeSet<[u8; 32]>,
    now: u64,
    work: &mut MatchCandidateWorkV1,
) -> Option<(usize, usize)> {
    for tier in [OrderTierV1::Hot, OrderTierV1::Warm, OrderTierV1::Archive] {
        let mut bids = Vec::new();
        let mut asks = Vec::new();
        for (index, entry) in orders.iter().enumerate() {
            work.order_filter_visits = work.order_filter_visits.saturating_add(1);
            if entry.order.tier != tier
                || now >= entry.order.expiry_unix
                || entry.record.remaining_gib == 0
                || excluded_order_ids.contains(&entry.record.order_id)
            {
                continue;
            }
            match entry.order.side {
                OrderSideV1::Bid => bids.push(index),
                OrderSideV1::Ask => asks.push(index),
            }
        }
        bids.sort_by(|lhs, rhs| {
            work.bid_sort_comparisons = work.bid_sort_comparisons.saturating_add(1);
            orders[*rhs]
                .order
                .price_per_gib
                .cmp(&orders[*lhs].order.price_per_gib)
                .then_with(|| {
                    orders[*lhs]
                        .record
                        .admission_sequence
                        .cmp(&orders[*rhs].record.admission_sequence)
                })
                .then_with(|| {
                    orders[*lhs]
                        .record
                        .order_id
                        .cmp(&orders[*rhs].record.order_id)
                })
        });
        asks.sort_by(|lhs, rhs| {
            work.ask_sort_comparisons = work.ask_sort_comparisons.saturating_add(1);
            orders[*lhs]
                .order
                .price_per_gib
                .cmp(&orders[*rhs].order.price_per_gib)
                .then_with(|| {
                    orders[*lhs]
                        .record
                        .admission_sequence
                        .cmp(&orders[*rhs].record.admission_sequence)
                })
                .then_with(|| {
                    orders[*lhs]
                        .record
                        .order_id
                        .cmp(&orders[*rhs].record.order_id)
                })
        });

        let Some(first_ask) = asks.first().copied() else {
            continue;
        };
        let first_ask_owner = orders[first_ask].record.owner.subject_id();
        let alternative_ask = asks.iter().copied().skip(1).find(|ask| {
            work.alternative_ask_visits = work.alternative_ask_visits.saturating_add(1);
            orders[*ask].record.owner.subject_id() != first_ask_owner
        });

        for bid in bids {
            work.bid_candidate_visits = work.bid_candidate_visits.saturating_add(1);
            if orders[bid].order.price_per_gib < orders[first_ask].order.price_per_gib {
                // Bids are descending and the first ask is the global minimum,
                // so this proves no later bid can cross in this tier.
                break;
            }
            let ask = if orders[bid].record.owner.subject_id() == first_ask_owner {
                let Some(alternative_ask) = alternative_ask else {
                    continue;
                };
                alternative_ask
            } else {
                first_ask
            };
            if orders[bid].order.price_per_gib >= orders[ask].order.price_per_gib {
                return Some((bid, ask));
            }
        }
    }
    None
}

fn transition_filled_order(
    entry: &mut WorkingLedgerOrder,
    remaining_gib: u64,
    now: u64,
    status: &mut OrderbookLedgerStatusV1,
) -> Result<(), InstructionExecutionError> {
    match entry.record.status {
        OrderbookOrderStatusV1::Open => {
            status.open_orders = status
                .open_orders
                .checked_sub(1)
                .ok_or_else(|| corrupt_state("orderbook open-order counter underflow"))?;
        }
        OrderbookOrderStatusV1::PartiallyFilled => {
            status.partially_filled_orders = status
                .partially_filled_orders
                .checked_sub(1)
                .ok_or_else(|| corrupt_state("orderbook partial-order counter underflow"))?;
        }
        _ => {
            return Err(corrupt_state(
                "non-active order selected for authoritative fill",
            ));
        }
    }
    entry.order.remaining_gib = remaining_gib;
    entry.record.remaining_gib = remaining_gib;
    entry.record.updated_at_unix = now;
    if remaining_gib == 0 {
        entry.record.status = OrderbookOrderStatusV1::Filled;
        status.filled_orders = status
            .filled_orders
            .checked_add(1)
            .ok_or_else(|| corrupt_state("orderbook filled-order counter overflow"))?;
    } else {
        entry.record.status = OrderbookOrderStatusV1::PartiallyFilled;
        status.partially_filled_orders = status
            .partially_filled_orders
            .checked_add(1)
            .ok_or_else(|| corrupt_state("orderbook partial-order counter overflow"))?;
    }
    Ok(())
}

fn validate_fill_custody(
    state_transaction: &StateTransaction<'_, '_>,
    orders: &[WorkingLedgerOrder],
    fills: &[PlannedFill],
) -> Result<(), InstructionExecutionError> {
    let mut totals = BTreeMap::<iroha_data_model::escrow::EscrowId, Quantity>::new();
    for fill in fills {
        let parent_id = orderbook_order_escrow_id(fill.bid_order_id);
        let child_id = orderbook_settlement_escrow_id(fill.channel.channel_id);
        if state_transaction
            .world
            .asset_escrows
            .get(&child_id)
            .is_some()
            || state_transaction
                .world
                .anonymous_asset_escrows
                .get(&child_id)
                .is_some()
        {
            return Err(corrupt_state(
                "derived orderbook settlement channel custody already exists",
            ));
        }
        if super::escrow::is_orderbook_channel_lock(state_transaction.world(), &child_id)? {
            return Err(corrupt_state(
                "derived orderbook settlement channel custody marker already exists",
            ));
        }
        if super::escrow::is_orderbook_order_lock(state_transaction.world(), &child_id)? {
            return Err(corrupt_state(
                "derived orderbook settlement channel id already marks order custody",
            ));
        }
        let bid = orders
            .iter()
            .find(|entry| entry.record.order_id == fill.bid_order_id)
            .ok_or_else(|| corrupt_state("planned fill bid disappeared from active orders"))?;
        let binding = bid
            .record
            .bid_escrow
            .as_ref()
            .ok_or_else(|| corrupt_state("planned fill bid has no custody binding"))?;
        let expires_at_ms = bid
            .order
            .expiry_unix
            .checked_mul(1_000)
            .ok_or_else(|| corrupt_state("bid order custody expiry overflow"))?;
        super::escrow::validate_active_orderbook_order_asset_lock(
            state_transaction,
            &parent_id,
            &bid.record.owner,
            &binding.asset_definition,
            &binding.initial_xor_locked.clone().into_quantity(),
            expires_at_ms,
        )
        .map_err(|error| {
            corrupt_state(format!(
                "bid order {} custody invariant failed: {error}",
                hex::encode(fill.bid_order_id)
            ))
        })?;
        let total = totals.entry(parent_id).or_insert_with(Quantity::zero);
        *total = total
            .checked_add(&fill.escrow_amount)
            .map_err(|_| invalid_parameter("aggregate orderbook channel custody overflow"))?;
    }
    for (parent_id, total) in totals {
        let parent = state_transaction
            .world
            .asset_escrows
            .get(&parent_id)
            .ok_or_else(|| corrupt_state("validated bid order custody disappeared"))?;
        if total > parent.remaining_amount {
            return Err(corrupt_state(
                "deterministic fills exceed authoritative remaining bid custody",
            ));
        }
    }
    Ok(())
}

fn validate_active_order_bindings(
    state_transaction: &StateTransaction<'_, '_>,
    orders: &[WorkingLedgerOrder],
) -> Result<(), InstructionExecutionError> {
    for entry in orders {
        match entry.order.side {
            OrderSideV1::Bid => {
                let binding = entry
                    .record
                    .bid_escrow
                    .as_ref()
                    .ok_or_else(|| corrupt_state("active bid has no custody binding"))?;
                let expires_at_ms = entry
                    .order
                    .expiry_unix
                    .checked_mul(1_000)
                    .ok_or_else(|| corrupt_state("bid order custody expiry overflow"))?;
                super::escrow::validate_active_orderbook_order_asset_lock(
                    state_transaction,
                    &binding.escrow_id,
                    &entry.record.owner,
                    &binding.asset_definition,
                    &binding.initial_xor_locked.clone().into_quantity(),
                    expires_at_ms,
                )
                .map_err(|error| {
                    corrupt_state(format!(
                        "active bid {} custody invariant failed: {error}",
                        hex::encode(entry.record.order_id)
                    ))
                })?;
            }
            OrderSideV1::Ask => {
                let provider_id = entry
                    .record
                    .provider_id
                    .ok_or_else(|| corrupt_state("active ask has no admitted provider binding"))?;
                if !provider_advert_is_eligible(
                    state_transaction.world(),
                    provider_id,
                    &entry.record.owner,
                ) {
                    return Err(invalid_parameter(format!(
                        "active ask {} provider binding is revoked; run orderbook maintenance",
                        hex::encode(entry.record.order_id)
                    )));
                }
            }
        }
    }
    Ok(())
}

impl Execute for SetSorafsOrderbookPolicy {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), InstructionExecutionError> {
        require_permission(state_transaction, authority, "CanSetSorafsPricing")?;
        self.policy.validate().map_err(|error| {
            invalid_parameter(format!("invalid SoraFS orderbook policy: {error}"))
        })?;
        let now = block_time_unix(state_transaction)?;
        let digest = self.policy.digest().map_err(|error| {
            invalid_parameter(format!("failed to digest orderbook policy: {error}"))
        })?;

        let current_policy = read_policy(state_transaction.world())?;
        let initial_status = match current_policy.as_ref() {
            None => {
                if self.policy.revision != 1 || self.policy.predecessor_policy_digest.is_some() {
                    return Err(invalid_parameter(
                        "first orderbook policy must be revision one without a predecessor",
                    ));
                }
                if read_status(state_transaction.world())?.is_some() {
                    return Err(corrupt_state(
                        "orderbook ledger status exists without an active policy",
                    ));
                }
                Some(OrderbookLedgerStatusV1 {
                    open_orders: 0,
                    partially_filled_orders: 0,
                    filled_orders: 0,
                    cancelled_orders: 0,
                    expired_orders: 0,
                    provider_revoked_orders: 0,
                    trades: 0,
                    settlement_receipts: 0,
                    settlement_channels: 0,
                    open_settlement_channels: 0,
                    book_revision: 0,
                    last_match_scan_book_revision: 0,
                    next_admission_sequence: 1,
                    next_trade_sequence: 1,
                    updated_at_unix: now,
                })
            }
            Some(current) => {
                active_status(state_transaction, now)?;
                let expected_revision =
                    current.policy.revision.checked_add(1).ok_or_else(|| {
                        corrupt_state("stored orderbook policy revision overflowed")
                    })?;
                if self.policy.revision != expected_revision {
                    return Err(invalid_parameter(format!(
                        "orderbook policy revision {} must exactly follow active revision {}",
                        self.policy.revision, current.policy.revision
                    )));
                }
                if self.policy.predecessor_policy_digest != Some(current.policy_digest) {
                    return Err(invalid_parameter(
                        "orderbook policy predecessor does not match the active policy digest",
                    ));
                }
                if self.policy.market_id != current.policy.market_id {
                    return Err(invalid_parameter(
                        "orderbook market id is immutable after first activation",
                    ));
                }
                None
            }
        };

        let record = OrderbookAdmissionPolicyRecord {
            policy: self.policy,
            policy_digest: digest,
            activated_at_unix: now,
            activated_by: authority.clone(),
        };
        let book_revision = match initial_status.as_ref() {
            Some(status) => status.book_revision,
            None => active_status(state_transaction, now)?.book_revision,
        };
        let encoded = encode_state(&record, "orderbook policy")?;
        let encoded_status = initial_status.as_ref().map(encode_status).transpose()?;
        state_transaction
            .world
            .smart_contract_state
            .insert(policy_key().clone(), encoded);
        if let Some(encoded_status) = encoded_status {
            state_transaction
                .world
                .smart_contract_state
                .insert(status_key().clone(), encoded_status);
        }
        emit_orderbook_event(
            state_transaction,
            SorafsOrderbookLedgerEventKind::PolicyActivated,
            None,
            None,
            None,
            None,
            None,
            book_revision,
            authority,
            now,
        )?;
        Ok(())
    }
}

impl Execute for SubmitSorafsOrderbookOrder {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), InstructionExecutionError> {
        let order = decode_order_request_v1(&self.order_payload).map_err(|error| {
            invalid_parameter(format!(
                "invalid canonical orderbook order payload: {error}"
            ))
        })?;
        verify_order_request_signature_v1(&order)
            .map_err(|error| invalid_parameter(format!("invalid order signature: {error}")))?;
        let (policy, now) = active_policy(state_transaction, self.policy_digest)?;
        validate_order_policy(&order, &policy, now)?;
        let owner = canonical_owner(&order.owner_account, authority)?;
        ensure_payload_signer(authority, &order.signature)?;
        let event_provider_id = order.provider_id.map(ProviderId::new);
        if let Some(provider_id) = event_provider_id {
            if !provider_binding_is_current(state_transaction.world(), provider_id, &owner) {
                return Err(invalid_parameter(format!(
                    "ask order exact provider binding {} is not registered to its owner",
                    hex::encode(provider_id.as_bytes())
                )));
            }
            let reserve_account =
                super::sorafs_reserve::read_provider(state_transaction.world(), provider_id)?
                    .ok_or_else(|| {
                        invalid_parameter(format!(
                            "ask order provider {} has no authoritative reserve account",
                            hex::encode(provider_id.as_bytes())
                        ))
                    })?;
            if reserve_account.terms.provider_account.subject_id() != owner.subject_id() {
                return Err(corrupt_state(
                    "ask order provider registry owner diverges from authoritative reserve account",
                ));
            }
            if reserve_account.lifecycle_stage == ReserveLifecycleStage::Default {
                return Err(invalid_parameter(format!(
                    "ask order provider {} is in reserve default and cannot advertise",
                    hex::encode(provider_id.as_bytes())
                )));
            }
        }
        let bid_escrow = if order.side == OrderSideV1::Bid {
            let escrow_id = orderbook_order_escrow_id(order.order_id);
            if super::escrow::is_orderbook_order_lock(state_transaction.world(), &escrow_id)
                .map_err(|error| {
                    corrupt_state(format!("failed to inspect bid custody marker: {error}"))
                })?
            {
                return Err(invalid_parameter(
                    "deterministic orderbook bid custody marker already exists",
                ));
            }
            let initial_xor_locked = bid_order_escrow_requirement_v1(
                &order,
                policy.policy.max_maker_fee_bps,
                policy.policy.max_taker_fee_bps,
            )
            .map_err(|error| {
                invalid_parameter(format!("failed to derive full bid custody: {error}"))
            })?;
            Some(OrderbookBidEscrowBindingV1 {
                escrow_id,
                asset_definition: state_transaction.gov.sorafs_pin_fee_asset_id.clone(),
                initial_xor_locked,
            })
        } else {
            None
        };
        if read_order(state_transaction.world(), order.order_id)?.is_some() {
            return Err(invalid_parameter(format!(
                "order {} is already recorded",
                hex::encode(order.order_id)
            )));
        }
        ensure_nonce_advances(state_transaction.world(), &owner, order.nonce)?;
        let mut status = active_status(state_transaction, now)?;
        if active_order_count(&status)? >= u64::from(ORDERBOOK_MAX_OPEN_ORDERS_V1) {
            return Err(invalid_parameter(format!(
                "authoritative orderbook reached its {} active-order ceiling",
                ORDERBOOK_MAX_OPEN_ORDERS_V1
            )));
        }
        let admission_sequence = status.next_admission_sequence;
        status.next_admission_sequence = status
            .next_admission_sequence
            .checked_add(1)
            .ok_or_else(|| corrupt_state("orderbook admission sequence overflow"))?;
        advance_book_revision(&mut status)?;
        status.open_orders = status
            .open_orders
            .checked_add(1)
            .ok_or_else(|| corrupt_state("orderbook open-order counter overflow"))?;
        status.updated_at_unix = now;

        let record = OrderbookOrderRecord {
            order_id: order.order_id,
            owner: owner.clone(),
            canonical_order: self.order_payload,
            admitted_policy_digest: policy.policy_digest,
            admitted_at_unix: now,
            admission_sequence,
            remaining_gib: order.quantity_gib,
            bid_escrow: bid_escrow.clone(),
            provider_id: event_provider_id,
            status: OrderbookOrderStatusV1::Open,
            updated_at_unix: now,
            canonical_cancel: None,
            cancelled_at_unix: None,
            cancelled_policy_digest: None,
        };
        let encoded = encode_state(&record, "orderbook order")?;
        let encoded_status = encode_status(&status)?;
        if let Some(binding) = bid_escrow {
            let expires_at_ms = order
                .expiry_unix
                .checked_mul(1_000)
                .ok_or_else(|| invalid_parameter("bid custody expiry overflow"))?;
            super::escrow::open_orderbook_order_asset_lock(
                state_transaction,
                binding.escrow_id.clone(),
                &owner,
                binding.asset_definition,
                binding.initial_xor_locked.clone().into_quantity(),
                expires_at_ms,
            )
            .map_err(|error| {
                invalid_parameter(format!("failed to fund atomic bid custody: {error}"))
            })?;
        }
        write_nonce(state_transaction, &owner, order.nonce)?;
        state_transaction
            .world
            .smart_contract_state
            .insert(order_key(order.order_id), encoded);
        state_transaction
            .world
            .smart_contract_state
            .insert(status_key().clone(), encoded_status);
        emit_orderbook_event(
            state_transaction,
            SorafsOrderbookLedgerEventKind::OrderAdmitted,
            Some(order.order_id),
            None,
            None,
            None,
            event_provider_id,
            status.book_revision,
            authority,
            now,
        )?;
        Ok(())
    }
}

impl Execute for CancelSorafsOrderbookOrder {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), InstructionExecutionError> {
        let cancel = decode_order_cancel_v1(&self.cancel_payload).map_err(|error| {
            invalid_parameter(format!(
                "invalid canonical order cancellation payload: {error}"
            ))
        })?;
        verify_order_cancel_signature_v1(&cancel).map_err(|error| {
            invalid_parameter(format!("invalid cancellation signature: {error}"))
        })?;
        let (policy, now) = active_policy(state_transaction, self.policy_digest)?;
        let owner = canonical_owner(&cancel.owner_account, authority)?;
        ensure_payload_signer(authority, &cancel.signature)?;
        let mut record =
            read_order(state_transaction.world(), cancel.order_id)?.ok_or_else(|| {
                invalid_parameter(format!("unknown order {}", hex::encode(cancel.order_id)))
            })?;
        if record.owner.subject_id() != owner.subject_id() {
            return Err(invalid_parameter(
                "order cancellation owner does not match stored order owner",
            ));
        }
        if !matches!(
            record.status,
            OrderbookOrderStatusV1::Open | OrderbookOrderStatusV1::PartiallyFilled
        ) {
            return Err(invalid_parameter("order is not cancellable"));
        }
        ensure_nonce_advances(state_transaction.world(), &owner, cancel.nonce)?;

        match cancel.reason {
            OrderCancelReasonV1::Expired => {
                return Err(invalid_parameter(
                    "expired orders must be retired by authoritative orderbook maintenance",
                ));
            }
            OrderCancelReasonV1::Governance
                if !has_permission(state_transaction, authority, "CanSetSorafsPricing") =>
            {
                return Err(invalid_parameter(
                    "governance cancellation reason requires CanSetSorafsPricing",
                ));
            }
            _ => {}
        }

        let mut status = active_status(state_transaction, now)?;
        match record.status {
            OrderbookOrderStatusV1::Open => {
                status.open_orders = status
                    .open_orders
                    .checked_sub(1)
                    .ok_or_else(|| corrupt_state("orderbook open-order counter underflow"))?;
            }
            OrderbookOrderStatusV1::PartiallyFilled => {
                status.partially_filled_orders = status
                    .partially_filled_orders
                    .checked_sub(1)
                    .ok_or_else(|| corrupt_state("orderbook partial-order counter underflow"))?;
            }
            _ => unreachable!("cancellable status checked above"),
        }
        status.cancelled_orders = status
            .cancelled_orders
            .checked_add(1)
            .ok_or_else(|| corrupt_state("orderbook cancelled-order counter overflow"))?;
        advance_book_revision(&mut status)?;
        status.updated_at_unix = now;

        record.status = OrderbookOrderStatusV1::Cancelled;
        record.updated_at_unix = now;
        record.canonical_cancel = Some(self.cancel_payload);
        record.cancelled_at_unix = Some(now);
        record.cancelled_policy_digest = Some(policy.policy_digest);
        let encoded = encode_state(&record, "orderbook order")?;
        let encoded_status = encode_status(&status)?;
        if let Some(binding) = record.bid_escrow.as_ref() {
            let signed_order =
                decode_order_request_v1(&record.canonical_order).map_err(|error| {
                    corrupt_state(format!("failed to decode cancellable stored bid: {error}"))
                })?;
            let expires_at_ms = signed_order
                .expiry_unix
                .checked_mul(1_000)
                .ok_or_else(|| corrupt_state("cancelled bid custody expiry overflow"))?;
            super::escrow::cancel_orderbook_order_asset_lock(
                state_transaction,
                &binding.escrow_id,
                &owner,
                &binding.asset_definition,
                &binding.initial_xor_locked.clone().into_quantity(),
                expires_at_ms,
            )
            .map_err(|error| {
                corrupt_state(format!("failed to refund cancelled bid custody: {error}"))
            })?;
        }
        write_nonce(state_transaction, &owner, cancel.nonce)?;
        state_transaction
            .world
            .smart_contract_state
            .insert(order_key(cancel.order_id), encoded);
        state_transaction
            .world
            .smart_contract_state
            .insert(status_key().clone(), encoded_status);
        emit_orderbook_event(
            state_transaction,
            SorafsOrderbookLedgerEventKind::OrderCancelled,
            Some(cancel.order_id),
            None,
            None,
            None,
            None,
            status.book_revision,
            authority,
            now,
        )?;
        Ok(())
    }
}

impl Execute for MatchSorafsOrderbook {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), InstructionExecutionError> {
        if !(1..=ORDERBOOK_MAX_FILLS_PER_EXECUTION_V1).contains(&self.max_fills) {
            return Err(invalid_parameter(format!(
                "orderbook max_fills {} is outside 1..={ORDERBOOK_MAX_FILLS_PER_EXECUTION_V1}",
                self.max_fills
            )));
        }
        let (policy, now) = active_policy(state_transaction, self.policy_digest)?;
        require_governed_orderbook_authority(
            authority,
            &policy.policy.matcher_authority,
            "matcher",
        )?;
        let mut status = active_status(state_transaction, now)?;
        if self.expected_book_revision != status.book_revision {
            return Err(invalid_parameter(format!(
                "orderbook revision conflict: expected {}, current {}",
                self.expected_book_revision, status.book_revision
            )));
        }
        if status.last_match_scan_book_revision == self.expected_book_revision {
            return Err(invalid_parameter(format!(
                "orderbook revision {} already has an exhaustive match scan",
                self.expected_book_revision
            )));
        }
        let planned_revision = status
            .book_revision
            .checked_add(1)
            .ok_or_else(|| corrupt_state("orderbook book revision overflow"))?;
        let mut orders = load_active_orders(state_transaction.world())?;
        if active_order_count(&status)? != orders.len() as u64 {
            return Err(corrupt_state(
                "orderbook active-order counters do not match authoritative records",
            ));
        }
        validate_active_order_bindings(state_transaction, &orders)?;

        let mut fills = Vec::new();
        let mut changed_orders = BTreeSet::new();
        let excluded_order_ids = BTreeSet::new();
        let mut reserved_custody = BTreeMap::<iroha_data_model::escrow::EscrowId, Quantity>::new();
        let mut scan_exhausted = false;
        while fills.len() < self.max_fills as usize {
            let Some((bid_index, ask_index)) =
                best_crossing_pair(&orders, &excluded_order_ids, now)
            else {
                scan_exhausted = true;
                break;
            };
            let bid_before = orders[bid_index].clone();
            let ask_before = orders[ask_index].clone();
            let maker_is_bid =
                bid_before.record.admission_sequence < ask_before.record.admission_sequence;
            let (maker, taker) = if maker_is_bid {
                (&bid_before.order, &ask_before.order)
            } else {
                (&ask_before.order, &bid_before.order)
            };
            let trade_sequence = status.next_trade_sequence;
            let trade_id = derive_orderbook_trade_id_v1(trade_sequence, maker, taker, now);
            if read_trade(state_transaction.world(), trade_id)?.is_some() {
                return Err(corrupt_state(
                    "derived authoritative orderbook trade id already exists",
                ));
            }
            let outcome = match_orders_v1(maker, taker, trade_id, now).map_err(|error| {
                corrupt_state(format!(
                    "validated authoritative orders failed deterministic matching: {error}"
                ))
            })?;
            let channel_id =
                derive_orderbook_settlement_channel_id_v1(&outcome.trade).map_err(|error| {
                    corrupt_state(format!("failed to derive settlement channel: {error}"))
                })?;
            if read_channel(state_transaction.world(), channel_id)?.is_some() {
                return Err(corrupt_state(
                    "derived authoritative settlement channel already exists",
                ));
            }
            let provider_id = ask_before
                .record
                .provider_id
                .ok_or_else(|| corrupt_state("matched ask has no admitted provider binding"))?;
            if !provider_advert_is_eligible(
                state_transaction.world(),
                provider_id,
                &ask_before.record.owner,
            ) {
                return Err(invalid_parameter(format!(
                    "matched ask {} provider binding is revoked; run orderbook maintenance",
                    hex::encode(ask_before.record.order_id)
                )));
            }
            let total_bytes = outcome
                .trade
                .filled_gib
                .checked_mul(BYTES_PER_GIB)
                .ok_or_else(|| invalid_parameter("orderbook channel byte count overflow"))?;
            let escrow = trade_escrow_requirement_v1(&outcome.trade).map_err(|error| {
                invalid_parameter(format!(
                    "invalid orderbook trade escrow requirement: {error}"
                ))
            })?;
            let fee_escrow = trade_fee_requirement_v1(&outcome.trade).map_err(|error| {
                invalid_parameter(format!("invalid orderbook trade fee requirement: {error}"))
            })?;
            let expires_at_unix = bid_before
                .order
                .expiry_unix
                .min(ask_before.order.expiry_unix);
            let expires_at_ms = expires_at_unix
                .checked_mul(1_000)
                .ok_or_else(|| invalid_parameter("orderbook channel expiry overflow"))?;
            if expires_at_ms <= state_transaction.block_unix_timestamp_ms() {
                return Err(corrupt_state(
                    "expired order selected for authoritative matching",
                ));
            }
            let escrow_amount = escrow.clone().into_quantity();
            let parent_id = orderbook_order_escrow_id(bid_before.record.order_id);
            let next_reserved = reserved_custody
                .get(&parent_id)
                .cloned()
                .unwrap_or_else(Quantity::zero)
                .checked_add(&escrow_amount)
                .map_err(|_| invalid_parameter("aggregate orderbook channel custody overflow"))?;
            let parent_remaining = state_transaction
                .world
                .asset_escrows
                .get(&parent_id)
                .map(|parent| parent.remaining_amount.clone())
                .ok_or_else(|| corrupt_state("validated bid custody disappeared during match"))?;
            if next_reserved > parent_remaining {
                return Err(corrupt_state(
                    "deterministic fills exceed conservative bid custody",
                ));
            }
            reserved_custody.insert(parent_id, next_reserved);

            let (bid_remaining, ask_remaining) = if maker_is_bid {
                (outcome.maker_remaining_gib, outcome.taker_remaining_gib)
            } else {
                (outcome.taker_remaining_gib, outcome.maker_remaining_gib)
            };
            if bid_index < ask_index {
                let (left, right) = orders.split_at_mut(ask_index);
                transition_filled_order(&mut left[bid_index], bid_remaining, now, &mut status)?;
                transition_filled_order(&mut right[0], ask_remaining, now, &mut status)?;
            } else {
                let (left, right) = orders.split_at_mut(bid_index);
                transition_filled_order(&mut right[0], bid_remaining, now, &mut status)?;
                transition_filled_order(&mut left[ask_index], ask_remaining, now, &mut status)?;
            }
            changed_orders.insert(bid_before.record.order_id);
            changed_orders.insert(ask_before.record.order_id);

            status.next_trade_sequence = status
                .next_trade_sequence
                .checked_add(1)
                .ok_or_else(|| corrupt_state("orderbook trade sequence overflow"))?;
            status.trades = status
                .trades
                .checked_add(1)
                .ok_or_else(|| corrupt_state("orderbook trade counter overflow"))?;
            status.settlement_channels = status
                .settlement_channels
                .checked_add(1)
                .ok_or_else(|| corrupt_state("orderbook channel counter overflow"))?;
            status.open_settlement_channels = status
                .open_settlement_channels
                .checked_add(1)
                .ok_or_else(|| corrupt_state("orderbook open-channel counter overflow"))?;
            if status.open_settlement_channels
                > u64::from(ORDERBOOK_MAX_OPEN_SETTLEMENT_CHANNELS_V1)
            {
                return Err(invalid_parameter(
                    "orderbook open settlement-channel ceiling reached",
                ));
            }

            let canonical_trade = encode_state(&outcome.trade, "orderbook trade payload")?;
            let trade_record = OrderbookTradeRecord {
                trade_id: outcome.trade.trade_id,
                maker_order_id: outcome.trade.maker_order_id,
                taker_order_id: outcome.trade.taker_order_id,
                trade_sequence,
                canonical_trade,
                channel_id,
                book_revision: planned_revision,
                recorded_at_unix: now,
            };
            let channel = OrderbookSettlementChannelRecord {
                channel_id,
                trade_id: outcome.trade.trade_id,
                buyer: bid_before.record.owner.clone(),
                provider: ask_before.record.owner.clone(),
                provider_id,
                settlement_authority: policy.policy.settlement_authority.clone(),
                total_bytes,
                remaining_bytes: total_bytes,
                initial_xor_locked: escrow.clone(),
                remaining_xor_locked: escrow.clone(),
                initial_fee_xor_locked: fee_escrow.clone(),
                remaining_fee_xor_locked: fee_escrow,
                status: OrderbookSettlementChannelStatusV1::Open,
                opened_at_unix: now,
                expires_at_unix,
                updated_at_unix: now,
            };
            fills.push(PlannedFill {
                trade: outcome.trade,
                trade_record,
                channel,
                bid_order_id: bid_before.record.order_id,
                escrow_amount,
            });
        }

        if fills.is_empty() {
            if !scan_exhausted {
                return Err(corrupt_state(
                    "bounded orderbook matcher stopped without a fill or exhaustive scan",
                ));
            }
            status.last_match_scan_book_revision = status.book_revision;
            status.updated_at_unix = now;
            let encoded_status = encode_status(&status)?;
            state_transaction
                .world
                .smart_contract_state
                .insert(status_key().clone(), encoded_status);
            return Ok(());
        }
        status.book_revision = planned_revision;
        if scan_exhausted {
            status.last_match_scan_book_revision = planned_revision;
        }
        status.updated_at_unix = now;
        if active_order_count(&status)?
            != orders
                .iter()
                .filter(|entry| {
                    matches!(
                        entry.record.status,
                        OrderbookOrderStatusV1::Open | OrderbookOrderStatusV1::PartiallyFilled
                    )
                })
                .count() as u64
        {
            return Err(corrupt_state(
                "deterministic fill transition produced inconsistent active counters",
            ));
        }
        validate_fill_custody(state_transaction, &orders, &fills)?;

        let mut encoded_records = Vec::new();
        for order_id in &changed_orders {
            let record = orders
                .iter()
                .find(|entry| &entry.record.order_id == order_id)
                .ok_or_else(|| corrupt_state("changed order disappeared from match plan"))?;
            encoded_records.push((
                order_key(*order_id),
                encode_state(&record.record, "orderbook order")?,
            ));
        }
        for fill in &fills {
            encoded_records.push((
                trade_key(fill.trade.trade_id),
                encode_state(&fill.trade_record, "orderbook trade")?,
            ));
            encoded_records.push((
                channel_key(fill.channel.channel_id),
                encode_state(&fill.channel, "orderbook settlement channel")?,
            ));
        }
        let encoded_status = encode_status(&status)?;

        for fill in &fills {
            super::escrow::partition_orderbook_asset_lock(
                state_transaction,
                &orderbook_order_escrow_id(fill.bid_order_id),
                orderbook_settlement_escrow_id(fill.channel.channel_id),
                fill.channel.provider.clone(),
                fill.channel.settlement_authority.clone(),
                fill.escrow_amount.clone(),
                fill.channel
                    .expires_at_unix
                    .checked_mul(1_000)
                    .ok_or_else(|| corrupt_state("encoded channel expiry overflow"))?,
            )
            .map_err(|error| {
                invalid_parameter(format!("orderbook custody partition failed: {error}"))
            })?;
        }
        for entry in orders.iter().filter(|entry| {
            entry.order.side == OrderSideV1::Bid
                && entry.record.status == OrderbookOrderStatusV1::Filled
                && changed_orders.contains(&entry.record.order_id)
        }) {
            let binding = entry
                .record
                .bid_escrow
                .as_ref()
                .ok_or_else(|| corrupt_state("filled bid has no custody binding"))?;
            let expires_at_ms = entry
                .order
                .expiry_unix
                .checked_mul(1_000)
                .ok_or_else(|| corrupt_state("filled bid custody expiry overflow"))?;
            super::escrow::close_filled_orderbook_order_asset_lock(
                state_transaction,
                &binding.escrow_id,
                authority,
                &entry.record.owner,
                &binding.asset_definition,
                &binding.initial_xor_locked.clone().into_quantity(),
                expires_at_ms,
            )
            .map_err(|error| {
                corrupt_state(format!(
                    "failed to close filled bid {} custody: {error}",
                    hex::encode(entry.record.order_id)
                ))
            })?;
        }
        for (key, encoded) in encoded_records {
            state_transaction
                .world
                .smart_contract_state
                .insert(key, encoded);
        }
        state_transaction
            .world
            .smart_contract_state
            .insert(status_key().clone(), encoded_status);
        for fill in &fills {
            emit_orderbook_event(
                state_transaction,
                SorafsOrderbookLedgerEventKind::TradeMatched,
                Some(fill.bid_order_id),
                Some(fill.trade.trade_id),
                Some(fill.channel.channel_id),
                None,
                Some(fill.channel.provider_id),
                status.book_revision,
                authority,
                now,
            )?;
        }
        Ok(())
    }
}

impl Execute for MaintainSorafsOrderbook {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), InstructionExecutionError> {
        if !(1..=ORDERBOOK_MAX_MAINTENANCE_ITEMS_V1).contains(&self.max_items) {
            return Err(invalid_parameter(format!(
                "orderbook maintenance max_items {} is outside 1..={ORDERBOOK_MAX_MAINTENANCE_ITEMS_V1}",
                self.max_items
            )));
        }
        let (policy, now) = active_policy(state_transaction, self.policy_digest)?;
        require_governed_orderbook_authority(
            authority,
            &policy.policy.matcher_authority,
            "matcher",
        )?;
        let mut status = active_status(state_transaction, now)?;
        if self.expected_book_revision != status.book_revision {
            return Err(invalid_parameter(format!(
                "orderbook revision conflict: expected {}, current {}",
                self.expected_book_revision, status.book_revision
            )));
        }

        let mut remaining_budget = self.max_items as usize;
        let mut expired_orders = Vec::new();
        let mut provider_revoked_orders = Vec::new();
        for mut entry in load_active_orders(state_transaction.world())? {
            if remaining_budget == 0 {
                break;
            }
            let provider_revoked = entry.order.side == OrderSideV1::Ask
                && entry.record.provider_id.is_some_and(|provider_id| {
                    !provider_advert_is_eligible(
                        state_transaction.world(),
                        provider_id,
                        &entry.record.owner,
                    )
                });
            let expired = now >= entry.order.expiry_unix;
            if !provider_revoked && !expired {
                continue;
            }
            match entry.record.status {
                OrderbookOrderStatusV1::Open => {
                    status.open_orders = status
                        .open_orders
                        .checked_sub(1)
                        .ok_or_else(|| corrupt_state("orderbook open-order counter underflow"))?;
                }
                OrderbookOrderStatusV1::PartiallyFilled => {
                    status.partially_filled_orders = status
                        .partially_filled_orders
                        .checked_sub(1)
                        .ok_or_else(|| {
                            corrupt_state("orderbook partial-order counter underflow")
                        })?;
                }
                _ => unreachable!("active-order loader returned a terminal order"),
            }
            entry.record.updated_at_unix = now;
            if provider_revoked {
                status.provider_revoked_orders = status
                    .provider_revoked_orders
                    .checked_add(1)
                    .ok_or_else(|| corrupt_state("orderbook provider-revoked counter overflow"))?;
                entry.record.status = OrderbookOrderStatusV1::ProviderRevoked;
                provider_revoked_orders.push(entry.record);
            } else {
                status.expired_orders = status
                    .expired_orders
                    .checked_add(1)
                    .ok_or_else(|| corrupt_state("orderbook expired-order counter overflow"))?;
                entry.record.status = OrderbookOrderStatusV1::Expired;
                expired_orders.push(entry.record);
            }
            remaining_budget -= 1;
        }

        let channel_start =
            StatePath::from_str(CHANNEL_STATE_KEY_PREFIX).expect("static state prefix is valid");
        let mut expired_channels = Vec::new();
        if remaining_budget > 0 {
            for (key, payload) in state_transaction
                .world
                .smart_contract_state()
                .range(channel_start..)
            {
                if !key.to_string().starts_with(CHANNEL_STATE_KEY_PREFIX) {
                    break;
                }
                let candidate: OrderbookSettlementChannelRecord =
                    decode_state(payload, "orderbook settlement channel")?;
                let mut channel = read_channel(state_transaction.world(), candidate.channel_id)?
                    .ok_or_else(|| {
                        corrupt_state(
                            "authoritative settlement channel disappeared during maintenance",
                        )
                    })?;
                if channel_key(channel.channel_id) != *key
                    || channel.status != OrderbookSettlementChannelStatusV1::Open
                    || now < channel.expires_at_unix
                {
                    continue;
                }
                let escrow_id = orderbook_settlement_escrow_id(channel.channel_id);
                if !super::escrow::is_orderbook_channel_lock(state_transaction.world(), &escrow_id)?
                {
                    return Err(corrupt_state(
                        "expired settlement channel has no authoritative custody marker",
                    ));
                }
                let escrow = state_transaction
                    .world
                    .asset_escrows
                    .get(&escrow_id)
                    .ok_or_else(|| {
                        corrupt_state("expired settlement channel has no native custody")
                    })?;
                let expected_expiry_ms = channel
                    .expires_at_unix
                    .checked_mul(1_000)
                    .ok_or_else(|| corrupt_state("settlement channel custody expiry overflow"))?;
                let custody_matches = escrow.id == escrow_id
                    && escrow.asset_definition == state_transaction.gov.sorafs_pin_fee_asset_id
                    && escrow.seller.subject_id() == channel.buyer.subject_id()
                    && escrow
                        .buyer
                        .as_ref()
                        .is_some_and(|buyer| buyer.subject_id() == channel.provider.subject_id())
                    && escrow.release_authority.as_ref() == Some(&channel.settlement_authority)
                    && escrow.amount == channel.initial_xor_locked.clone().into_quantity()
                    && escrow.expires_at_ms == Some(expected_expiry_ms);
                if !custody_matches {
                    return Err(corrupt_state(
                        "expired settlement channel custody binding is inconsistent",
                    ));
                }
                if escrow.status != iroha_data_model::escrow::AssetEscrowStatus::Locked
                    || escrow.closed_at_ms.is_some()
                    || escrow.remaining_amount
                        != channel.remaining_xor_locked.clone().into_quantity()
                {
                    return Err(corrupt_state(
                        "expired settlement channel custody is not an active exact refund",
                    ));
                }
                channel.status = OrderbookSettlementChannelStatusV1::Expired;
                channel.remaining_xor_locked = XorQuantity::zero();
                channel.remaining_fee_xor_locked = XorQuantity::zero();
                channel.updated_at_unix = now;
                status.open_settlement_channels = status
                    .open_settlement_channels
                    .checked_sub(1)
                    .ok_or_else(|| corrupt_state("orderbook open-channel counter underflow"))?;
                expired_channels.push(channel);
                remaining_budget -= 1;
                if remaining_budget == 0 {
                    break;
                }
            }
        }

        if expired_orders.is_empty()
            && provider_revoked_orders.is_empty()
            && expired_channels.is_empty()
        {
            return Ok(());
        }
        advance_book_revision(&mut status)?;
        status.updated_at_unix = now;

        let mut encoded_records = Vec::with_capacity(
            expired_orders.len() + provider_revoked_orders.len() + expired_channels.len(),
        );
        for record in expired_orders.iter().chain(&provider_revoked_orders) {
            encoded_records.push((
                order_key(record.order_id),
                encode_state(record, "orderbook order")?,
            ));
        }
        for channel in &expired_channels {
            encoded_records.push((
                channel_key(channel.channel_id),
                encode_state(channel, "orderbook settlement channel")?,
            ));
        }
        let encoded_status = encode_status(&status)?;

        for record in &expired_orders {
            if let Some(binding) = record.bid_escrow.as_ref() {
                let signed_order =
                    decode_order_request_v1(&record.canonical_order).map_err(|error| {
                        corrupt_state(format!("failed to decode expiring stored bid: {error}"))
                    })?;
                let expires_at_ms = signed_order
                    .expiry_unix
                    .checked_mul(1_000)
                    .ok_or_else(|| corrupt_state("expired bid custody expiry overflow"))?;
                super::escrow::expire_orderbook_order_asset_lock(
                    state_transaction,
                    &binding.escrow_id,
                    authority,
                    &record.owner,
                    &binding.asset_definition,
                    &binding.initial_xor_locked.clone().into_quantity(),
                    expires_at_ms,
                )
                .map_err(|error| {
                    corrupt_state(format!("failed to refund expired bid custody: {error}"))
                })?;
            }
        }
        for channel in &expired_channels {
            super::escrow::expire_orderbook_channel_asset_lock(
                state_transaction,
                &orderbook_settlement_escrow_id(channel.channel_id),
                authority,
            )
            .map_err(|error| {
                corrupt_state(format!(
                    "failed to refund expired settlement custody: {error}"
                ))
            })?;
        }
        for (key, encoded) in encoded_records {
            state_transaction
                .world
                .smart_contract_state
                .insert(key, encoded);
        }
        state_transaction
            .world
            .smart_contract_state
            .insert(status_key().clone(), encoded_status);
        for record in &expired_orders {
            emit_orderbook_event(
                state_transaction,
                SorafsOrderbookLedgerEventKind::OrderExpired,
                Some(record.order_id),
                None,
                None,
                None,
                None,
                status.book_revision,
                authority,
                now,
            )?;
        }
        for record in &provider_revoked_orders {
            emit_orderbook_event(
                state_transaction,
                SorafsOrderbookLedgerEventKind::OrderProviderRevoked,
                Some(record.order_id),
                None,
                None,
                None,
                record.provider_id,
                status.book_revision,
                authority,
                now,
            )?;
        }
        for channel in &expired_channels {
            emit_orderbook_event(
                state_transaction,
                SorafsOrderbookLedgerEventKind::ChannelExpired,
                None,
                Some(channel.trade_id),
                Some(channel.channel_id),
                None,
                Some(channel.provider_id),
                status.book_revision,
                authority,
                now,
            )?;
        }
        Ok(())
    }
}

impl Execute for RecordSorafsOrderbookSettlementReceipt {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), InstructionExecutionError> {
        let receipt = decode_settlement_receipt_v1(&self.receipt_payload).map_err(|error| {
            invalid_parameter(format!("invalid canonical settlement receipt: {error}"))
        })?;
        verify_settlement_receipt_signature_v1(&receipt).map_err(|error| {
            invalid_parameter(format!("invalid settlement receipt signature: {error}"))
        })?;
        let (policy, now) = active_policy(state_transaction, self.policy_digest)?;
        let mut channel = read_channel(state_transaction.world(), receipt.channel_id)?
            .ok_or_else(|| invalid_parameter("settlement receipt references an unknown channel"))?;
        // Receipt transactions are deliberately relayable. The provider
        // signature authorizes delivery, while the immutable channel authority
        // authorizes native custody release. Policy rotation only affects newly
        // opened channels; an existing channel retains its original release
        // authority until it closes or expires.
        if channel.status != OrderbookSettlementChannelStatusV1::Open {
            return Err(invalid_parameter("settlement receipt channel is not open"));
        }
        if receipt.trade_id != channel.trade_id {
            return Err(invalid_parameter(
                "settlement receipt trade does not match its authoritative channel",
            ));
        }
        if now >= channel.expires_at_unix || receipt.issued_at_unix >= channel.expires_at_unix {
            return Err(invalid_parameter("settlement receipt channel is expired"));
        }
        ensure_payload_signer(&channel.provider, &receipt.settlement_signature)?;
        if receipt.bytes_delivered > policy.policy.max_receipt_bytes {
            return Err(invalid_parameter(format!(
                "settlement receipt covers {} bytes; governed maximum is {}",
                receipt.bytes_delivered, policy.policy.max_receipt_bytes
            )));
        }
        if receipt.issued_at_unix > now {
            let skew = receipt.issued_at_unix - now;
            if skew > policy.policy.max_clock_skew_secs {
                return Err(invalid_parameter(format!(
                    "settlement receipt is {skew} seconds in the future"
                )));
            }
        } else {
            let age = now - receipt.issued_at_unix;
            if age > policy.policy.max_receipt_age_secs {
                return Err(invalid_parameter(format!(
                    "settlement receipt age {age} exceeds governed maximum {} seconds",
                    policy.policy.max_receipt_age_secs
                )));
            }
        }
        if read_receipt(state_transaction.world(), receipt.receipt_id)?.is_some() {
            return Err(invalid_parameter(format!(
                "settlement receipt {} is already recorded",
                hex::encode(receipt.receipt_id)
            )));
        }
        if receipt.range.end > channel.total_bytes
            || receipt.bytes_delivered > channel.remaining_bytes
        {
            return Err(invalid_parameter(
                "settlement receipt exceeds remaining authoritative channel bytes",
            ));
        }
        let expected_split = deterministic_settlement_split_v1(
            &channel.remaining_xor_locked,
            &channel.remaining_fee_xor_locked,
            receipt.bytes_delivered,
            channel.remaining_bytes,
        )
        .map_err(|error| {
            invalid_parameter(format!(
                "failed to derive authoritative settlement split: {error}"
            ))
        })?;
        if receipt.xor_debited != expected_split.xor_debited
            || receipt.provider_credit != expected_split.provider_credit
            || receipt.fee_amount != expected_split.fee_amount
        {
            return Err(invalid_parameter(format!(
                "settlement receipt split ({}, {}, {}) does not equal deterministic channel split ({}, {}, {})",
                receipt.xor_debited,
                receipt.provider_credit,
                receipt.fee_amount,
                expected_split.xor_debited,
                expected_split.provider_credit,
                expected_split.fee_amount,
            )));
        }

        let existing_index = read_receipt_index(state_transaction.world(), receipt.channel_id)?;
        let mut index = existing_index.unwrap_or_else(|| OrderbookSettlementIndexRecord {
            channel_id: receipt.channel_id,
            trade_id: receipt.trade_id,
            ranges: Vec::new(),
        });
        if index.trade_id != receipt.trade_id {
            return Err(invalid_parameter(
                "settlement receipt trade does not match the channel replay index",
            ));
        }
        if index.ranges.len() >= policy.policy.max_receipts_per_channel as usize {
            return Err(invalid_parameter(
                "settlement channel reached the governed receipt-count ceiling",
            ));
        }
        if let Some(existing) = index.ranges.iter().find(|existing| {
            receipt.range.start < existing.end && existing.start < receipt.range.end
        }) {
            return Err(invalid_parameter(format!(
                "settlement receipt range overlaps receipt {}",
                hex::encode(existing.receipt_id)
            )));
        }
        index.ranges.push(OrderbookSettlementRangeRecord {
            receipt_id: receipt.receipt_id,
            start: receipt.range.start,
            end: receipt.range.end,
            issued_at_unix: receipt.issued_at_unix,
        });
        index
            .ranges
            .sort_by_key(|range| (range.start, range.end, range.receipt_id));
        validate_receipt_index(&index, receipt.channel_id)?;

        let record = OrderbookSettlementReceiptRecord {
            receipt_id: receipt.receipt_id,
            channel_id: receipt.channel_id,
            trade_id: receipt.trade_id,
            canonical_receipt: self.receipt_payload,
            admitted_policy_digest: policy.policy_digest,
            admitted_at_unix: now,
            recorded_by: authority.clone(),
        };
        let encoded_record = encode_state(&record, "orderbook settlement receipt")?;
        let encoded_index = encode_state(&index, "orderbook settlement receipt index")?;
        let mut status = active_status(state_transaction, now)?;
        status.settlement_receipts = status
            .settlement_receipts
            .checked_add(1)
            .ok_or_else(|| corrupt_state("orderbook settlement-receipt counter overflow"))?;
        channel.remaining_bytes = channel
            .remaining_bytes
            .checked_sub(receipt.bytes_delivered)
            .ok_or_else(|| corrupt_state("settlement channel byte counter underflow"))?;
        channel.remaining_xor_locked = channel
            .remaining_xor_locked
            .checked_sub(&receipt.xor_debited)
            .map_err(|error| {
                corrupt_state(format!("settlement channel escrow underflow: {error}"))
            })?;
        channel.remaining_fee_xor_locked = channel
            .remaining_fee_xor_locked
            .checked_sub(&receipt.fee_amount)
            .map_err(|error| {
                corrupt_state(format!("settlement channel fee-custody underflow: {error}"))
            })?;
        channel.updated_at_unix = now;
        if channel.remaining_bytes == 0 {
            if !channel.remaining_xor_locked.is_zero()
                || !channel.remaining_fee_xor_locked.is_zero()
            {
                return Err(corrupt_state(
                    "final deterministic receipt did not consume all channel and fee custody",
                ));
            }
            channel.status = OrderbookSettlementChannelStatusV1::Closed;
            status.open_settlement_channels = status
                .open_settlement_channels
                .checked_sub(1)
                .ok_or_else(|| corrupt_state("orderbook open-channel counter underflow"))?;
        }
        status.updated_at_unix = now;
        let encoded_status = encode_status(&status)?;
        let encoded_channel = encode_state(&channel, "orderbook settlement channel")?;

        let escrow_id = orderbook_settlement_escrow_id(receipt.channel_id);
        let escrow = state_transaction
            .world
            .asset_escrows
            .get(&escrow_id)
            .cloned()
            .ok_or_else(|| {
                invalid_parameter(
                    "settlement receipt channel has no funded authoritative asset lock",
                )
            })?;
        if escrow.asset_definition != state_transaction.gov.sorafs_pin_fee_asset_id {
            return Err(invalid_parameter(
                "settlement asset lock does not use the configured SoraFS XOR fee asset",
            ));
        }
        let expected_expiry_ms = channel
            .expires_at_unix
            .checked_mul(1_000)
            .ok_or_else(|| corrupt_state("settlement channel custody expiry overflow"))?;
        let provider = escrow.buyer.as_ref().ok_or_else(|| {
            invalid_parameter("settlement asset lock has no provider destination")
        })?;
        if escrow.id != escrow_id
            || escrow.amount != channel.initial_xor_locked.clone().into_quantity()
            || escrow.expires_at_ms != Some(expected_expiry_ms)
            || provider.subject_id() != channel.provider.subject_id()
            || escrow.seller.subject_id() != channel.buyer.subject_id()
            || escrow.release_authority.as_ref() != Some(&channel.settlement_authority)
            || escrow.remaining_amount
                != channel
                    .remaining_xor_locked
                    .checked_add(&receipt.xor_debited)
                    .map_err(|error| {
                        corrupt_state(format!(
                            "failed to reconstruct pre-receipt channel custody: {error}"
                        ))
                    })?
                    .into_quantity()
        {
            return Err(invalid_parameter(
                "settlement asset lock does not match authoritative channel custody",
            ));
        }
        if !provider_binding_is_current(
            state_transaction.world(),
            channel.provider_id,
            &channel.provider,
        ) {
            return Err(invalid_parameter(
                "settlement channel's exact governed provider binding is no longer active",
            ));
        }
        let fee_recipient = state_transaction
            .gov
            .sorafs_pin_fee_treasury_account
            .clone();
        super::escrow::settle_orderbook_asset_lock(
            state_transaction,
            &escrow_id,
            &channel.settlement_authority,
            &fee_recipient,
            receipt.provider_credit.clone().into_quantity(),
            receipt.fee_amount.clone().into_quantity(),
        )
        .map_err(|error| {
            invalid_parameter(format!("settlement asset-lock mutation failed: {error}"))
        })?;
        state_transaction
            .world
            .smart_contract_state
            .insert(receipt_index_key(receipt.channel_id), encoded_index);
        state_transaction
            .world
            .smart_contract_state
            .insert(receipt_key(receipt.receipt_id), encoded_record);
        state_transaction
            .world
            .smart_contract_state
            .insert(channel_key(receipt.channel_id), encoded_channel);
        state_transaction
            .world
            .smart_contract_state
            .insert(status_key().clone(), encoded_status);
        emit_orderbook_event(
            state_transaction,
            SorafsOrderbookLedgerEventKind::ReceiptRecorded,
            None,
            Some(receipt.trade_id),
            Some(receipt.channel_id),
            Some(receipt.receipt_id),
            Some(channel.provider_id),
            status.book_revision,
            authority,
            now,
        )?;
        Ok(())
    }
}

fn query_failure(error: impl core::fmt::Display) -> QueryExecutionFail {
    QueryExecutionFail::Conversion(error.to_string())
}

fn ensure_orderbook_query_state(world: &impl WorldReadOnly) -> Result<(), QueryExecutionFail> {
    let policy = read_policy(world).map_err(query_failure)?;
    let status = read_status(world).map_err(query_failure)?;
    match (policy, status) {
        (Some(_), Some(_)) => Ok(()),
        (None, None) => Err(QueryExecutionFail::Find(FindError::SorafsOrderbookPolicy)),
        _ => Err(QueryExecutionFail::Conversion(
            "authoritative SoraFS orderbook policy/status state is inconsistent".to_owned(),
        )),
    }
}

fn checked_query_limit(limit: u32) -> Result<usize, QueryExecutionFail> {
    if !(1..=ORDERBOOK_QUERY_MAX_ITEMS_V1).contains(&limit) {
        return Err(QueryExecutionFail::Conversion(format!(
            "SoraFS orderbook query limit {limit} is outside 1..={ORDERBOOK_QUERY_MAX_ITEMS_V1}"
        )));
    }
    usize::try_from(limit).map_err(|_| {
        QueryExecutionFail::Conversion("SoraFS orderbook query limit conversion failed".to_owned())
    })
}

#[derive(Clone, Copy, Debug)]
struct OrderbookQueryScanLimitsV1 {
    max_inspected_records: u32,
    max_read_bytes: usize,
}

const ORDERBOOK_QUERY_SCAN_LIMITS_V1: OrderbookQueryScanLimitsV1 = OrderbookQueryScanLimitsV1 {
    max_inspected_records: ORDERBOOK_QUERY_MAX_INSPECTED_RECORDS_V1,
    max_read_bytes: ORDERBOOK_QUERY_MAX_READ_BYTES_V1,
};

#[derive(Debug)]
struct OrderbookQueryScanBudgetV1 {
    limits: OrderbookQueryScanLimitsV1,
    inspected_records: u32,
    read_bytes: usize,
}

impl OrderbookQueryScanBudgetV1 {
    const fn new(limits: OrderbookQueryScanLimitsV1) -> Self {
        Self {
            limits,
            inspected_records: 0,
            read_bytes: 0,
        }
    }

    fn inspect(&mut self, payload_len: usize, page_label: &str) -> Result<(), QueryExecutionFail> {
        let inspected_records = self
            .inspected_records
            .checked_add(1)
            .filter(|count| *count <= self.limits.max_inspected_records)
            .ok_or_else(|| {
                QueryExecutionFail::Conversion(format!(
                    "SoraFS orderbook {page_label} query exceeded inspected-record budget {}",
                    self.limits.max_inspected_records
                ))
            })?;
        let read_bytes = self
            .read_bytes
            .checked_add(payload_len)
            .filter(|bytes| *bytes <= self.limits.max_read_bytes)
            .ok_or_else(|| {
                QueryExecutionFail::Conversion(format!(
                    "SoraFS orderbook {page_label} query exceeded encoded-read-byte budget {}",
                    self.limits.max_read_bytes
                ))
            })?;
        self.inspected_records = inspected_records;
        self.read_bytes = read_bytes;
        Ok(())
    }
}

fn resolve_finalized_cursor(
    state_ro: &impl crate::state::StateReadOnly,
) -> Result<OrderbookFinalizedCursorV1, QueryExecutionFail> {
    let height = u64::try_from(state_ro.block_hashes().len()).map_err(|_| {
        QueryExecutionFail::Conversion(
            "finalized orderbook height does not fit into u64".to_owned(),
        )
    })?;
    let block_hash = state_ro
        .block_hashes()
        .last()
        .map(|hash| *hash.as_ref())
        .ok_or_else(|| {
            QueryExecutionFail::Conversion(
                "finalized orderbook queries require at least one committed block".to_owned(),
            )
        })?;
    if height == 0 || block_hash == [0; 32] {
        return Err(QueryExecutionFail::Conversion(
            "finalized orderbook query anchor is invalid".to_owned(),
        ));
    }
    Ok(OrderbookFinalizedCursorV1 { height, block_hash })
}

fn resolve_query_finalized_cursor(
    expected: Option<OrderbookFinalizedCursorV1>,
    state_ro: &impl crate::state::StateReadOnly,
) -> Result<OrderbookFinalizedCursorV1, QueryExecutionFail> {
    let actual = resolve_finalized_cursor(state_ro)?;
    if expected.is_some_and(|expected| expected != actual) {
        return Err(QueryExecutionFail::Expired);
    }
    Ok(actual)
}

fn resolve_committed_event(
    state_ro: &impl crate::state::StateReadOnly,
    record: &OrderbookPersistedEventV1,
) -> Result<OrderbookFinalizedEventV1, QueryExecutionFail> {
    let hash_index = record
        .target_block_height
        .checked_sub(1)
        .and_then(|height| usize::try_from(height).ok())
        .ok_or_else(|| {
            QueryExecutionFail::Conversion(
                "orderbook event target height cannot index finalized block hashes".to_owned(),
            )
        })?;
    let block_hash = state_ro
        .block_hashes()
        .get(hash_index)
        .map(|hash| *hash.as_ref())
        .ok_or_else(|| {
            QueryExecutionFail::Conversion(format!(
                "orderbook event sequence {} targets non-finalized block height {}",
                record.sequence, record.target_block_height
            ))
        })?;
    if block_hash == [0; 32] {
        return Err(QueryExecutionFail::Conversion(format!(
            "orderbook event sequence {} resolved a zero block hash",
            record.sequence
        )));
    }
    Ok(OrderbookFinalizedEventV1 {
        sequence: record.sequence,
        block_height: record.target_block_height,
        block_hash,
        event_index: record.event_index,
        event: record.event.clone(),
    })
}

fn read_event_sequence(
    state_ro: &impl crate::state::StateReadOnly,
    sequence: u64,
    previous: Option<&OrderbookPersistedEventV1>,
) -> Result<(OrderbookPersistedEventV1, OrderbookFinalizedEventV1), QueryExecutionFail> {
    let record = read_persisted_event(state_ro.world(), sequence)
        .map_err(query_failure)?
        .ok_or_else(|| {
            QueryExecutionFail::Conversion(format!(
                "orderbook event journal is missing sequence {sequence}"
            ))
        })?;
    validate_event_successor(previous, &record).map_err(query_failure)?;
    let resolved = resolve_committed_event(state_ro, &record)?;
    Ok((record, resolved))
}

fn query_order_page(
    query: &FindSorafsOrderbookOrders,
    state_ro: &impl crate::state::StateReadOnly,
    finalized_cursor: OrderbookFinalizedCursorV1,
) -> Result<OrderbookOrderPageV1, QueryExecutionFail> {
    let mut scan_budget = OrderbookQueryScanBudgetV1::new(ORDERBOOK_QUERY_SCAN_LIMITS_V1);
    query_order_page_with_budget(query, state_ro, finalized_cursor, &mut scan_budget)
}

fn query_order_page_with_budget(
    query: &FindSorafsOrderbookOrders,
    state_ro: &impl crate::state::StateReadOnly,
    finalized_cursor: OrderbookFinalizedCursorV1,
    scan_budget: &mut OrderbookQueryScanBudgetV1,
) -> Result<OrderbookOrderPageV1, QueryExecutionFail> {
    let limit = checked_query_limit(query.limit)?;
    let world = state_ro.world();
    let start = order_key(query.after_order_id.unwrap_or([0; 32]));
    let mut orders = Vec::with_capacity(limit.saturating_add(1));
    for (key, payload) in world.smart_contract_state().range(start..) {
        if !key.to_string().starts_with(ORDER_STATE_KEY_PREFIX) {
            break;
        }
        scan_budget.inspect(payload.len(), "order page")?;
        let candidate: OrderbookOrderRecord =
            decode_state(payload, "orderbook order").map_err(query_failure)?;
        if order_key(candidate.order_id) != *key {
            return Err(QueryExecutionFail::Conversion(
                "authoritative orderbook order key does not match its record".to_owned(),
            ));
        }
        if query
            .after_order_id
            .is_some_and(|cursor| candidate.order_id <= cursor)
        {
            continue;
        }
        let record = read_order(world, candidate.order_id)
            .map_err(query_failure)?
            .ok_or_else(|| {
                QueryExecutionFail::Conversion(
                    "authoritative orderbook order disappeared during read".to_owned(),
                )
            })?;
        if query.status.is_some_and(|status| record.status != status) {
            continue;
        }
        orders.push(record);
        if orders.len() > limit {
            break;
        }
    }
    let has_more = orders.len() > limit;
    if has_more {
        orders.pop();
    }
    let next_after_order_id = if has_more {
        Some(
            orders
                .last()
                .ok_or_else(|| {
                    QueryExecutionFail::Conversion(
                        "orderbook page cursor invariant failed".to_owned(),
                    )
                })?
                .order_id,
        )
    } else {
        None
    };
    Ok(OrderbookOrderPageV1 {
        finalized_cursor,
        orders,
        has_more,
        next_after_order_id,
    })
}

fn query_receipt_page(
    query: &FindSorafsOrderbookReceipts,
    state_ro: &impl crate::state::StateReadOnly,
    finalized_cursor: OrderbookFinalizedCursorV1,
) -> Result<OrderbookSettlementReceiptPageV1, QueryExecutionFail> {
    let mut scan_budget = OrderbookQueryScanBudgetV1::new(ORDERBOOK_QUERY_SCAN_LIMITS_V1);
    query_receipt_page_with_budget(query, state_ro, finalized_cursor, &mut scan_budget)
}

fn query_receipt_page_with_budget(
    query: &FindSorafsOrderbookReceipts,
    state_ro: &impl crate::state::StateReadOnly,
    finalized_cursor: OrderbookFinalizedCursorV1,
    scan_budget: &mut OrderbookQueryScanBudgetV1,
) -> Result<OrderbookSettlementReceiptPageV1, QueryExecutionFail> {
    let limit = checked_query_limit(query.limit)?;
    let world = state_ro.world();
    let start = receipt_key(query.after_receipt_id.unwrap_or([0; 32]));
    let mut receipts = Vec::with_capacity(limit.saturating_add(1));
    for (key, payload) in world.smart_contract_state().range(start..) {
        if !key.to_string().starts_with(RECEIPT_STATE_KEY_PREFIX) {
            break;
        }
        scan_budget.inspect(payload.len(), "receipt page")?;
        let candidate: OrderbookSettlementReceiptRecord =
            decode_state(payload, "orderbook settlement receipt").map_err(query_failure)?;
        if receipt_key(candidate.receipt_id) != *key {
            return Err(QueryExecutionFail::Conversion(
                "authoritative orderbook receipt key does not match its record".to_owned(),
            ));
        }
        if query
            .after_receipt_id
            .is_some_and(|cursor| candidate.receipt_id <= cursor)
        {
            continue;
        }
        let record = read_receipt(world, candidate.receipt_id)
            .map_err(query_failure)?
            .ok_or_else(|| {
                QueryExecutionFail::Conversion(
                    "authoritative orderbook receipt disappeared during read".to_owned(),
                )
            })?;
        if query
            .channel_id
            .is_some_and(|channel_id| record.channel_id != channel_id)
        {
            continue;
        }
        receipts.push(record);
        if receipts.len() > limit {
            break;
        }
    }
    let has_more = receipts.len() > limit;
    if has_more {
        receipts.pop();
    }
    let next_after_receipt_id = if has_more {
        Some(
            receipts
                .last()
                .ok_or_else(|| {
                    QueryExecutionFail::Conversion(
                        "orderbook receipt-page cursor invariant failed".to_owned(),
                    )
                })?
                .receipt_id,
        )
    } else {
        None
    };
    Ok(OrderbookSettlementReceiptPageV1 {
        finalized_cursor,
        receipts,
        has_more,
        next_after_receipt_id,
    })
}

fn query_trade_page(
    query: &FindSorafsOrderbookTrades,
    state_ro: &impl crate::state::StateReadOnly,
    finalized_cursor: OrderbookFinalizedCursorV1,
) -> Result<OrderbookTradePageV1, QueryExecutionFail> {
    let limit = checked_query_limit(query.limit)?;
    let world = state_ro.world();
    let start = trade_key(query.after_trade_id.unwrap_or([0; 32]));
    let mut trades = Vec::with_capacity(limit.saturating_add(1));
    for (key, payload) in world.smart_contract_state().range(start..) {
        if !key.to_string().starts_with(TRADE_STATE_KEY_PREFIX) {
            break;
        }
        let candidate: OrderbookTradeRecord =
            decode_state(payload, "orderbook trade").map_err(query_failure)?;
        if trade_key(candidate.trade_id) != *key {
            return Err(QueryExecutionFail::Conversion(
                "authoritative orderbook trade key does not match its record".to_owned(),
            ));
        }
        if query
            .after_trade_id
            .is_some_and(|cursor| candidate.trade_id <= cursor)
        {
            continue;
        }
        let record = read_trade(world, candidate.trade_id)
            .map_err(query_failure)?
            .ok_or_else(|| {
                QueryExecutionFail::Conversion(
                    "authoritative orderbook trade disappeared during read".to_owned(),
                )
            })?;
        trades.push(record);
        if trades.len() > limit {
            break;
        }
    }
    let has_more = trades.len() > limit;
    if has_more {
        trades.pop();
    }
    let next_after_trade_id = if has_more {
        Some(
            trades
                .last()
                .ok_or_else(|| {
                    QueryExecutionFail::Conversion(
                        "orderbook trade-page cursor invariant failed".to_owned(),
                    )
                })?
                .trade_id,
        )
    } else {
        None
    };
    Ok(OrderbookTradePageV1 {
        finalized_cursor,
        trades,
        has_more,
        next_after_trade_id,
    })
}

fn query_channel_page(
    query: &FindSorafsOrderbookChannels,
    state_ro: &impl crate::state::StateReadOnly,
    finalized_cursor: OrderbookFinalizedCursorV1,
) -> Result<OrderbookSettlementChannelPageV1, QueryExecutionFail> {
    let mut scan_budget = OrderbookQueryScanBudgetV1::new(ORDERBOOK_QUERY_SCAN_LIMITS_V1);
    query_channel_page_with_budget(query, state_ro, finalized_cursor, &mut scan_budget)
}

fn query_channel_page_with_budget(
    query: &FindSorafsOrderbookChannels,
    state_ro: &impl crate::state::StateReadOnly,
    finalized_cursor: OrderbookFinalizedCursorV1,
    scan_budget: &mut OrderbookQueryScanBudgetV1,
) -> Result<OrderbookSettlementChannelPageV1, QueryExecutionFail> {
    let limit = checked_query_limit(query.limit)?;
    let world = state_ro.world();
    let start = channel_key(query.after_channel_id.unwrap_or([0; 32]));
    let mut channels = Vec::with_capacity(limit.saturating_add(1));
    for (key, payload) in world.smart_contract_state().range(start..) {
        if !key.to_string().starts_with(CHANNEL_STATE_KEY_PREFIX) {
            break;
        }
        scan_budget.inspect(payload.len(), "channel page")?;
        let candidate: OrderbookSettlementChannelRecord =
            decode_state(payload, "orderbook settlement channel").map_err(query_failure)?;
        if channel_key(candidate.channel_id) != *key {
            return Err(QueryExecutionFail::Conversion(
                "authoritative orderbook channel key does not match its record".to_owned(),
            ));
        }
        if query
            .after_channel_id
            .is_some_and(|cursor| candidate.channel_id <= cursor)
        {
            continue;
        }
        let record = read_channel(world, candidate.channel_id)
            .map_err(query_failure)?
            .ok_or_else(|| {
                QueryExecutionFail::Conversion(
                    "authoritative orderbook channel disappeared during read".to_owned(),
                )
            })?;
        if query.status.is_some_and(|status| record.status != status) {
            continue;
        }
        channels.push(record);
        if channels.len() > limit {
            break;
        }
    }
    let has_more = channels.len() > limit;
    if has_more {
        channels.pop();
    }
    let next_after_channel_id = if has_more {
        Some(
            channels
                .last()
                .ok_or_else(|| {
                    QueryExecutionFail::Conversion(
                        "orderbook channel-page cursor invariant failed".to_owned(),
                    )
                })?
                .channel_id,
        )
    } else {
        None
    };
    Ok(OrderbookSettlementChannelPageV1 {
        finalized_cursor,
        channels,
        has_more,
        next_after_channel_id,
    })
}

fn query_event_page(
    query: &FindSorafsOrderbookEvents,
    state_ro: &impl crate::state::StateReadOnly,
    finalized_cursor: OrderbookFinalizedCursorV1,
) -> Result<OrderbookFinalizedEventPageV1, QueryExecutionFail> {
    let limit = checked_query_limit(query.limit)?;
    let head = read_event_journal_head(state_ro.world())
        .map_err(query_failure)?
        .ok_or_else(|| {
            QueryExecutionFail::Conversion(
                "active orderbook state has no committed-event journal".to_owned(),
            )
        })?;
    let terminal = read_persisted_event(state_ro.world(), head.last_sequence)
        .map_err(query_failure)?
        .ok_or_else(|| {
            QueryExecutionFail::Conversion(
                "orderbook event journal terminal record disappeared during read".to_owned(),
            )
        })?;
    resolve_committed_event(state_ro, &terminal)?;
    let head = Some(head);
    ensure_no_event_after_head(state_ro.world(), head).map_err(query_failure)?;
    let mut previous = match query.after {
        Some(after) => {
            let head = head.ok_or(QueryExecutionFail::Expired)?;
            if after.sequence == 0 || after.sequence > head.last_sequence {
                return Err(QueryExecutionFail::Expired);
            }
            let record = read_persisted_event(state_ro.world(), after.sequence)
                .map_err(query_failure)?
                .ok_or(QueryExecutionFail::Expired)?;
            let resolved = resolve_committed_event(state_ro, &record)?;
            if resolved.cursor() != after {
                return Err(QueryExecutionFail::Expired);
            }
            let predecessor = if after.sequence == 1 {
                None
            } else {
                let predecessor_sequence = after.sequence - 1;
                Some(
                    read_persisted_event(state_ro.world(), predecessor_sequence)
                        .map_err(query_failure)?
                        .ok_or_else(|| {
                            QueryExecutionFail::Conversion(format!(
                                "orderbook event journal is missing predecessor sequence {predecessor_sequence}"
                            ))
                        })?,
                )
            };
            validate_event_successor(predecessor.as_ref(), &record).map_err(query_failure)?;
            Some(record)
        }
        None => None,
    };
    let start = query
        .after
        .map_or(Some(1), |after| after.sequence.checked_add(1));
    let last_sequence = head.map_or(0, |head| head.last_sequence);
    let mut events = Vec::with_capacity(limit);
    let mut encoded_event_bytes = 0usize;
    let mut sequence = start;
    while let Some(current_sequence) = sequence {
        if current_sequence > last_sequence || events.len() >= limit {
            break;
        }
        let (record, resolved) =
            read_event_sequence(state_ro, current_sequence, previous.as_ref())?;
        encoded_event_bytes = encoded_event_bytes
            .checked_add(
                norito::to_bytes(&resolved)
                    .map_err(|error| {
                        QueryExecutionFail::Conversion(format!(
                            "failed to encode committed orderbook event: {error}"
                        ))
                    })?
                    .len(),
            )
            .ok_or_else(|| {
                QueryExecutionFail::Conversion(
                    "committed orderbook event page byte counter overflow".to_owned(),
                )
            })?;
        if encoded_event_bytes > ORDERBOOK_QUERY_MAX_EVENT_PAGE_BYTES_V1 {
            return Err(QueryExecutionFail::Conversion(format!(
                "committed orderbook event page exceeds {ORDERBOOK_QUERY_MAX_EVENT_PAGE_BYTES_V1} bytes"
            )));
        }
        previous = Some(record);
        events.push(resolved);
        sequence = current_sequence.checked_add(1);
    }
    let has_more = events
        .last()
        .is_some_and(|event| event.sequence < last_sequence);
    let next_after = has_more.then(|| {
        events
            .last()
            .expect("has_more requires a non-empty orderbook event page")
            .cursor()
    });
    let page = OrderbookFinalizedEventPageV1 {
        finalized_cursor,
        events,
        has_more,
        next_after,
    };
    let encoded_len = norito::to_bytes(&page)
        .map_err(|error| {
            QueryExecutionFail::Conversion(format!(
                "failed to encode committed orderbook event page: {error}"
            ))
        })?
        .len();
    if encoded_len > ORDERBOOK_QUERY_MAX_EVENT_PAGE_BYTES_V1 {
        return Err(QueryExecutionFail::Conversion(format!(
            "committed orderbook event page encodes to {encoded_len} bytes, above {ORDERBOOK_QUERY_MAX_EVENT_PAGE_BYTES_V1}"
        )));
    }
    Ok(page)
}

impl ValidSingularQuery for FindSorafsOrderbookPolicy {
    fn execute(
        &self,
        state_ro: &impl crate::state::StateReadOnly,
    ) -> Result<OrderbookAdmissionPolicyRecord, QueryExecutionFail> {
        read_policy(state_ro.world())
            .map_err(query_failure)?
            .ok_or_else(|| QueryExecutionFail::Find(FindError::SorafsOrderbookPolicy))
    }
}

impl ValidSingularQuery for FindSorafsOrderbookOrderById {
    fn execute(
        &self,
        state_ro: &impl crate::state::StateReadOnly,
    ) -> Result<OrderbookOrderRecord, QueryExecutionFail> {
        read_order(state_ro.world(), self.order_id)
            .map_err(query_failure)?
            .ok_or_else(|| QueryExecutionFail::Find(FindError::SorafsOrderbookOrder(self.order_id)))
    }
}

impl ValidSingularQuery for FindSorafsOrderbookCancellationByOrderId {
    fn execute(
        &self,
        state_ro: &impl crate::state::StateReadOnly,
    ) -> Result<OrderbookCancellationRecord, QueryExecutionFail> {
        let order = read_order(state_ro.world(), self.order_id)
            .map_err(query_failure)?
            .ok_or_else(|| {
                QueryExecutionFail::Find(FindError::SorafsOrderbookCancellation(self.order_id))
            })?;
        if order.status != OrderbookOrderStatusV1::Cancelled {
            return Err(QueryExecutionFail::Conversion(format!(
                "authoritative SoraFS orderbook order {} is not cancelled",
                hex::encode(self.order_id)
            )));
        }
        let (Some(canonical_cancel), Some(cancelled_at_unix), Some(cancelled_policy_digest)) = (
            order.canonical_cancel,
            order.cancelled_at_unix,
            order.cancelled_policy_digest,
        ) else {
            return Err(QueryExecutionFail::Conversion(
                "authoritative SoraFS cancellation state is inconsistent".to_owned(),
            ));
        };
        Ok(OrderbookCancellationRecord {
            order_id: order.order_id,
            owner: order.owner,
            canonical_cancel,
            cancelled_at_unix,
            cancelled_policy_digest,
        })
    }
}

impl ValidSingularQuery for FindSorafsOrderbookReceiptById {
    fn execute(
        &self,
        state_ro: &impl crate::state::StateReadOnly,
    ) -> Result<OrderbookSettlementReceiptRecord, QueryExecutionFail> {
        read_receipt(state_ro.world(), self.receipt_id)
            .map_err(query_failure)?
            .ok_or_else(|| {
                QueryExecutionFail::Find(FindError::SorafsOrderbookReceipt(self.receipt_id))
            })
    }
}

impl ValidSingularQuery for FindSorafsOrderbookTradeById {
    fn execute(
        &self,
        state_ro: &impl crate::state::StateReadOnly,
    ) -> Result<OrderbookTradeRecord, QueryExecutionFail> {
        read_trade(state_ro.world(), self.trade_id)
            .map_err(query_failure)?
            .ok_or_else(|| QueryExecutionFail::Find(FindError::SorafsOrderbookTrade(self.trade_id)))
    }
}

impl ValidSingularQuery for FindSorafsOrderbookChannelById {
    fn execute(
        &self,
        state_ro: &impl crate::state::StateReadOnly,
    ) -> Result<OrderbookSettlementChannelRecord, QueryExecutionFail> {
        read_channel(state_ro.world(), self.channel_id)
            .map_err(query_failure)?
            .ok_or_else(|| {
                QueryExecutionFail::Find(FindError::SorafsOrderbookChannel(self.channel_id))
            })
    }
}

impl ValidSingularQuery for FindSorafsOrderbookStatus {
    fn execute(
        &self,
        state_ro: &impl crate::state::StateReadOnly,
    ) -> Result<OrderbookLedgerStatusV1, QueryExecutionFail> {
        let policy = read_policy(state_ro.world()).map_err(query_failure)?;
        let status = read_status(state_ro.world()).map_err(query_failure)?;
        match (policy, status) {
            (Some(_), Some(status)) => Ok(status),
            (None, None) => Err(QueryExecutionFail::Find(FindError::SorafsOrderbookStatus)),
            _ => Err(QueryExecutionFail::Conversion(
                "authoritative SoraFS orderbook policy/status state is inconsistent".to_owned(),
            )),
        }
    }
}

impl ValidSingularQuery for FindSorafsOrderbookOrders {
    fn execute(
        &self,
        state_ro: &impl crate::state::StateReadOnly,
    ) -> Result<OrderbookOrderPageV1, QueryExecutionFail> {
        ensure_orderbook_query_state(state_ro.world())?;
        let finalized_cursor =
            resolve_query_finalized_cursor(self.expected_finalized_cursor, state_ro)?;
        query_order_page(self, state_ro, finalized_cursor)
    }
}

impl ValidSingularQuery for FindSorafsOrderbookReceipts {
    fn execute(
        &self,
        state_ro: &impl crate::state::StateReadOnly,
    ) -> Result<OrderbookSettlementReceiptPageV1, QueryExecutionFail> {
        ensure_orderbook_query_state(state_ro.world())?;
        let finalized_cursor =
            resolve_query_finalized_cursor(self.expected_finalized_cursor, state_ro)?;
        query_receipt_page(self, state_ro, finalized_cursor)
    }
}

impl ValidSingularQuery for FindSorafsOrderbookTrades {
    fn execute(
        &self,
        state_ro: &impl crate::state::StateReadOnly,
    ) -> Result<OrderbookTradePageV1, QueryExecutionFail> {
        ensure_orderbook_query_state(state_ro.world())?;
        let finalized_cursor =
            resolve_query_finalized_cursor(self.expected_finalized_cursor, state_ro)?;
        query_trade_page(self, state_ro, finalized_cursor)
    }
}

impl ValidSingularQuery for FindSorafsOrderbookChannels {
    fn execute(
        &self,
        state_ro: &impl crate::state::StateReadOnly,
    ) -> Result<OrderbookSettlementChannelPageV1, QueryExecutionFail> {
        ensure_orderbook_query_state(state_ro.world())?;
        let finalized_cursor =
            resolve_query_finalized_cursor(self.expected_finalized_cursor, state_ro)?;
        query_channel_page(self, state_ro, finalized_cursor)
    }
}

impl ValidSingularQuery for FindSorafsOrderbookEvents {
    fn execute(
        &self,
        state_ro: &impl crate::state::StateReadOnly,
    ) -> Result<OrderbookFinalizedEventPageV1, QueryExecutionFail> {
        ensure_orderbook_query_state(state_ro.world())?;
        let finalized_cursor =
            resolve_query_finalized_cursor(self.expected_finalized_cursor, state_ro)?;
        query_event_page(self, state_ro, finalized_cursor)
    }
}

#[cfg(test)]
mod tests;
