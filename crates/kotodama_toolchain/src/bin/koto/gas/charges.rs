//! Production V1 host quotes and staged numeric gas bounds.

use super::{Bound, OVERFLOW, Pricing, Scope, add, maximum_envelope};
use iroha_primitives::numeric_abi::{
    MAX_DECIMAL_FRAME_BYTES_V1, MAX_INT_FRAME_BYTES_V1, MAX_QUANTITY_FRAME_BYTES_V1,
    NUMERIC_POINTER_ENVELOPE_OVERHEAD_V1,
};
use ivm::{VMError, gas, host, numeric_gas as n, syscalls::*};
use ivm_abi::{
    instruction::wide::{self, arithmetic, memory::LDLIT},
    list::ListLayoutV1,
    state_value::{
        MAX_STATE_VALUE_RECORD_BYTES, MAX_STATE_VALUE_SCHEMA_BYTES, MAX_STATE_VALUE_WORDS,
        StateValueNodeV1 as StateNode, StateValueSchemaV1,
    },
    sum::SumLayoutV1,
};

/// Accept only straight-line ADDI materializations in the same basic block.
/// An allocation quote is based on the requested extent, even on allocation
/// failure. The heap size alone cannot safely bound an arbitrary request.
fn requested_bytes(mut pc: usize, words: &[[u8; 4]], joins: &[bool]) -> Bound {
    let mut register = 10;
    let mut bytes = 0_u64;
    // Bound compiler work independently of the size of a malformed artifact.
    for _ in 0..32 {
        if pc == 0 || joins[pc] {
            break;
        }
        pc -= 1;
        let word = u32::from_le_bytes(words[pc]);
        if wide::opcode(word) != arithmetic::ADDI {
            break;
        }
        if wide::rd(word) == register {
            bytes = bytes.wrapping_add_signed(i64::from(wide::imm14(word)));
            register = wide::rs1(word);
            if register == 0 {
                return Ok(bytes);
            }
        }
    }
    Err("allocation request is not a proved constant")
}

/// A successful allocation or growth fits the instance's configured
/// ceiling. On traps, the quote can reflect a much larger request.
fn heap_price(number: u32, request: Bound, scope: Scope) -> Bound {
    let bytes = match scope {
        Scope::Execution => request?,
        Scope::Returned => request
            .unwrap_or(ivm::Memory::HEAP_MAX_SIZE)
            .min(ivm::Memory::HEAP_MAX_SIZE),
    };
    match number {
        SYSCALL_ALLOC => add(
            gas::ALLOCATION_GAS_BASE,
            bytes.div_ceil(gas::ALLOCATION_GAS_WORD_BYTES),
        ),
        SYSCALL_GROW_HEAP => add(
            gas::GROW_HEAP_GAS_BASE,
            bytes
                .div_ceil(gas::GROW_HEAP_PAGE_BYTES)
                .checked_mul(gas::GROW_HEAP_GAS_PER_PAGE)
                .ok_or(OVERFLOW)?,
        ),
        _ => Err("unrecognized heap request"),
    }
}

/// Each public TLV is confined to one owned region. Count each argument
/// even when two registers point to the same envelope.
fn byte_price(base: u64, count: u64) -> Bound {
    let bytes = maximum_envelope().checked_mul(count).ok_or(OVERFLOW)?;
    add(
        base,
        bytes
            .checked_mul(gas::SYSCALL_GAS_PER_BYTE)
            .ok_or(OVERFLOW)?,
    )
}

/// C10's conservative instruction quote counts each public input independently,
/// even for aliases. The ABI V1 window is at most r10..r15. This is the peak
/// reservation, not the smaller price of the instructions eventually queued.
fn instruction_reservation() -> Bound {
    let inputs = maximum_envelope()
        .checked_mul(gas::prepared::NATIVE_INPUT_SLOTS)
        .and_then(|n| n.checked_mul(gas::CONSERVATIVE_SYSCALL_INPUT_MULTIPLIER))
        .ok_or(OVERFLOW)?;
    let responses = add(ivm::Memory::INPUT_SIZE, ivm::Memory::OUTPUT_SIZE)?
        .checked_mul(gas::CONSERVATIVE_SYSCALL_RESPONSE_MULTIPLIER)
        .ok_or(OVERFLOW)?;
    add(gas::CONSERVATIVE_SYSCALL_GAS_BASE, add(inputs, responses)?)
}

/// Maximum net charge for one successful subscription metadata write.
/// The meter reads the canonical document after serialization. A document
/// that cannot be constructed cannot occur on a normally returning path.
fn subscription_write() -> Bound {
    let bytes = u64::try_from(iroha_primitives::json::MAX_JSON_BYTES).map_err(|_| OVERFLOW)?;
    let payload = gas::native::PER_BYTE_JSON
        .checked_mul(bytes)
        .ok_or(OVERFLOW)?;
    add(gas::native::BASE_SET_KV, payload)
}

/// Bound encode_state_value and decode_state_value after a successful refund.
/// The flat V1 record contains every pointer envelope in full (including
/// repeated aliases). The sum/list layouts are billed separately, so count
/// every node of both arms and repeat each item schema at list capacity.
pub(super) fn state_codec_price(payload: &[u8]) -> Option<u64> {
    if payload.len() > MAX_STATE_VALUE_SCHEMA_BYTES {
        return None;
    }
    let schema: StateValueSchemaV1 = ivm_abi::codec::decode_canonical_norito(payload).ok()?;
    if !schema.validate() {
        return None;
    }
    let words = u64::try_from(schema.word_count()?).ok()?;
    // Both formulas charge the root table and its word count. Decode adds
    // one alignment byte. Allow one record for the frame, one for pointers.
    let mut price = gas::STATE_VALUE_CODEC_BASE
        .checked_add(u64::try_from(payload.len()).ok()?)?
        .checked_add(
            u64::try_from(MAX_STATE_VALUE_RECORD_BYTES)
                .ok()?
                .checked_mul(2)?,
        )?
        .checked_add(words.checked_mul(9)?)?
        .checked_add(1)?;
    let max_words = u64::try_from(MAX_STATE_VALUE_WORDS).ok()?;
    let sum = SumLayoutV1::option(max_words)
        .ok()?
        .allocation_bytes()
        .ok()?;
    let mut stack = vec![(&schema, 1_u64)];
    while let Some((schema, copies)) = stack.pop() {
        for node in &schema.nodes {
            let layout = match node {
                StateNode::Option | StateNode::Result => sum,
                StateNode::List { element, capacity } => {
                    let count = u64::from(*capacity);
                    stack.push((element, copies.checked_mul(count)?));
                    ListLayoutV1::try_new(count, max_words)
                        .ok()?
                        .allocation_bytes()
                        .ok()?
                }
                StateNode::Unit
                | StateNode::Error(_)
                | StateNode::Enum(_)
                | StateNode::StateCursor(_)
                | StateNode::Struct { .. }
                | StateNode::Tuple { .. }
                | StateNode::Leaf(_) => continue,
            };
            price = price.checked_add(copies.checked_mul(layout)?)?;
        }
    }
    Some(price)
}

/// A successful public value conversion reads the schema, visits the live
/// table (including the canonical schema charge), then writes a bounded
/// record or string. The schema is charged separately in both stages.
pub(super) fn value_codec_price(payload: &[u8]) -> Option<u64> {
    use ivm_abi::entrypoint::{
        EntrypointValueTypeV1, MAX_ENTRYPOINT_ARGUMENT_SCHEMA_BYTES,
        MAX_ENTRYPOINT_RETURN_RECORD_BYTES,
    };

    if payload.len() > MAX_ENTRYPOINT_ARGUMENT_SCHEMA_BYTES {
        return None;
    }
    let schema: EntrypointValueTypeV1 = ivm_abi::codec::decode_canonical_norito(payload).ok()?;
    let capture = ivm::value_record::max_value_record_gas(&schema)?;
    ivm::value_utilities::BASE_GAS
        .checked_add(u64::try_from(payload.len()).ok()?)?
        .checked_add(capture)?
        .checked_add(MAX_ENTRYPOINT_RETURN_RECORD_BYTES as u64)
}

/// Require a dominating literal schema in r10. A schema may encode aliases,
/// so the heap size alone does not bound the codec work.
fn literal_codec(
    mut pc: usize,
    words: &[[u8; 4]],
    joins: &[bool],
    prices: &[Option<u64>],
) -> Bound {
    for _ in 0..32 {
        if pc == 0 || joins[pc] {
            break;
        }
        pc -= 1;
        let word = u32::from_le_bytes(words[pc]);
        if wide::opcode(word) == LDLIT && wide::rd(word) == 10 {
            return prices
                .get(wide::literal_index(word))
                .copied()
                .flatten()
                .ok_or("unpriced codec schema");
        }
        if wide::opcode(word) != arithmetic::ADDI || wide::rd(word) == 10 {
            break;
        }
    }
    Err("codec schema is not a proved literal")
}

/// Use the full host reservation for all outcomes. Only a normal return
/// guarantees that successful state reads and codecs received their refunds.
pub(super) fn quote(
    number: u32,
    pc: usize,
    words: &[[u8; 4]],
    joins: &[bool],
    pricing: Pricing<'_>,
) -> Bound {
    match number {
        SYSCALL_ALLOC | SYSCALL_GROW_HEAP => {
            heap_price(number, requested_bytes(pc, words, joins), pricing.scope)
        }
        SYSCALL_COMMIT_OUTPUT => Ok(gas::commit_output_gas(ivm::Memory::OUTPUT_SIZE)),
        SYSCALL_DECODE_ARGUMENT_RECORD => Ok(ivm::max_argument_record_gas()),
        // These calls reserve all available gas. A normal return proves the
        // payloads fit and that the unused part of the reservation refunded.
        SYSCALL_BLOB_CONCAT | SYSCALL_UTF8_VALIDATE if pricing.scope == Scope::Returned => {
            let bytes = ivm_abi::entrypoint::MAX_ENTRYPOINT_RETURN_RECORD_BYTES as u64;
            let count = if number == SYSCALL_BLOB_CONCAT { 2 } else { 1 };
            add(
                ivm::value_utilities::BASE_GAS,
                bytes.checked_mul(count).ok_or(OVERFLOW)?,
            )
        }
        SYSCALL_ZK_ROOTS_GET | SYSCALL_ZK_VOTE_GET_TALLY if pricing.scope == Scope::Returned => {
            byte_price(gas::HOST_BYTE_GAS_BASE, 2)
        }
        SYSCALL_DEBUG_PRINT | SYSCALL_ABORT | SYSCALL_EXIT => Ok(gas::HOST_DEBUG_GAS_BASE),
        SYSCALL_DEBUG_LOG => add(gas::HOST_DEBUG_GAS_BASE, maximum_envelope()),
        SYSCALL_CONTRACT_ABORT => add(
            add(
                gas::HOST_DEBUG_GAS_BASE,
                gas::prepared::MAX_ABORT_PAYLOAD_BYTES,
            )?,
            pricing.message_bytes,
        ),
        SYSCALL_CURRENT_TIME_MS | SYSCALL_SYSVAR_BLOCK_TIME_MS | SYSCALL_SYSVAR_BLOCK_HEIGHT => {
            Ok(gas::HOST_BYTE_GAS_BASE)
        }
        // Core always obtains an exact Norito length for the fixed AccountId
        // commitment. A missing contract subject traps before reservation.
        // ContractAddress is either absent or a fixed-length V1 literal.
        // A whole region covers each preflight as well as publication.
        SYSCALL_GET_AUTHORITY
        | SYSCALL_SYSVAR_AUTHORITY
        | SYSCALL_SYSVAR_CONTRACT_SUBJECT
        | SYSCALL_SYSVAR_CONTRACT_ADDRESS => byte_price(gas::HOST_BYTE_GAS_BASE, 1),
        // Only a successful publication proves these runtime strings fit.
        SYSCALL_SYSVAR_CHAIN_ID | SYSCALL_SYSVAR_ENTRYPOINT if pricing.scope == Scope::Returned => {
            byte_price(gas::HOST_BYTE_GAS_BASE, 1)
        }
        SYSCALL_VRF_EPOCH_SEED => {
            Ok(ivm::vrf::epoch_seed_gas(true).max(ivm::vrf::epoch_seed_gas(false)))
        }
        SYSCALL_VERIFY_SIGNATURE => byte_price(gas::HOST_VERIFY_GAS_BASE, 3),
        SYSCALL_SM2_VERIFY => byte_price(gas::HOST_VERIFY_GAS_BASE, 4),
        SYSCALL_SM4_GCM_SEAL | SYSCALL_SM4_GCM_OPEN | SYSCALL_SM4_CCM_SEAL
        | SYSCALL_SM4_CCM_OPEN => {
            // The fixed key and nonce are validated separately. Core prices AAD and data.
            byte_price(gas::HOST_VERIFY_GAS_BASE, 2)
        }
        SYSCALL_VRF_VERIFY | SYSCALL_VRF_VERIFY_BATCH => {
            let items = if number == SYSCALL_VRF_VERIFY {
                1
            } else {
                ivm::vrf::MAX_VRF_VERIFY_BATCH_ITEMS_V1
            };
            Ok(gas::vrf_verify_gas(
                u64::try_from(items).map_err(|_| OVERFLOW)?,
                u64::try_from(ivm::vrf::MAX_VRF_VERIFY_PAYLOAD_BYTES_V1).map_err(|_| OVERFLOW)?,
            ))
        }
        // Core forwards these to the bounded codec host. JSON_GET_JSON
        // accepts a full pointer region in both directions. Other getters
        // use the smaller codec cap. All getters allow 16 extra result bytes.
        SYSCALL_JSON_OBJECT => Ok(gas::syscall_byte_gas(
            gas::HOST_BYTE_GAS_BASE,
            0,
            gas::HOST_CODEC_MAX_OUTPUT_BYTES,
        )),
        SYSCALL_JSON_ENCODE | SYSCALL_JSON_DECODE | SYSCALL_NAME_DECODE => {
            Ok(gas::syscall_byte_gas(
                gas::HOST_BYTE_GAS_BASE,
                gas::HOST_CODEC_MAX_INPUT_BYTES,
                gas::HOST_CODEC_MAX_OUTPUT_BYTES,
            ))
        }
        SYSCALL_JSON_SET_I64 | SYSCALL_JSON_SET_ACCOUNT_ID => Ok(gas::syscall_byte_gas(
            gas::HOST_BYTE_GAS_BASE,
            3 * gas::HOST_CODEC_MAX_INPUT_BYTES,
            gas::HOST_CODEC_MAX_OUTPUT_BYTES,
        )),
        SYSCALL_JSON_GET_JSON => {
            let region = usize::try_from(ivm::Memory::HEAP_SIZE.max(ivm::Memory::INPUT_SIZE))
                .map_err(|_| OVERFLOW)?;
            Ok(gas::syscall_byte_gas(
                gas::HOST_BYTE_GAS_BASE,
                region + gas::HOST_CODEC_MAX_INPUT_BYTES,
                region + gas::prepared::JSON_RESULT_SLACK,
            ))
        }
        SYSCALL_JSON_GET_NAME
        | SYSCALL_JSON_GET_ACCOUNT_ID
        | SYSCALL_JSON_GET_NFT_ID
        | SYSCALL_JSON_GET_BLOB_HEX
        | SYSCALL_JSON_GET_ASSET_DEFINITION_ID
        | SYSCALL_JSON_GET_INT
        | SYSCALL_JSON_GET_DECIMAL
        | SYSCALL_JSON_GET_QUANTITY
        | SYSCALL_JSON_GET_STRING
        | SYSCALL_JSON_GET_BOOL => Ok(gas::syscall_byte_gas(
            gas::HOST_BYTE_GAS_BASE,
            2 * gas::HOST_CODEC_MAX_INPUT_BYTES,
            gas::HOST_CODEC_MAX_OUTPUT_BYTES + gas::prepared::JSON_RESULT_SLACK,
        )),
        SYSCALL_SCHEMA_INFO | SYSCALL_SCHEMA_ENCODE | SYSCALL_SCHEMA_DECODE => {
            let inputs = if number == SYSCALL_SCHEMA_INFO { 1 } else { 2 };
            Ok(gas::syscall_byte_gas(
                gas::HOST_SCHEMA_GAS_BASE,
                inputs * gas::HOST_CODEC_MAX_INPUT_BYTES,
                gas::HOST_CODEC_MAX_OUTPUT_BYTES,
            ))
        }
        SYSCALL_PRIVATE_NUMERIC_VALCOM => Ok(gas::HOST_PRIVATE_NUMERIC_VALCOM_GAS),
        // A complete binary tree with a u64 leaf count has depth at most 64.
        // Compact proofs only shorten that path, including for registers.
        SYSCALL_GET_MERKLE_PATH
        | SYSCALL_GET_MERKLE_COMPACT
        | SYSCALL_GET_REGISTER_MERKLE_COMPACT => {
            Ok(gas::HOST_BYTE_GAS_BASE
                + gas::prepared::MAX_MERKLE_LEVELS * gas::SYSCALL_GAS_PER_BYTE)
        }
        SYSCALL_SORACLOUD_READ_COMMITTED_STATE
        | SYSCALL_SORACLOUD_EMIT_STATE_MUTATION
        | SYSCALL_SORACLOUD_EMIT_MAILBOX_MESSAGE
        | SYSCALL_SORACLOUD_APPEND_JOURNAL
        | SYSCALL_SORACLOUD_PUBLISH_CHECKPOINT
        | SYSCALL_SORACLOUD_READ_CONFIG
        | SYSCALL_SORACLOUD_READ_SECRET_ENVELOPE => byte_price(gas::G_SORACLOUD, 1),
        // Only these C10 calls reach Core's conservative reservation. The
        // registry class alone is insufficient. For example, subscriptions
        // and recovery instead reserve the full remaining gas in Core.
        SYSCALL_REGISTER_DOMAIN
        | SYSCALL_UNREGISTER_DOMAIN
        | SYSCALL_TRANSFER_DOMAIN
        | SYSCALL_REGISTER_ACCOUNT
        | SYSCALL_UNREGISTER_ACCOUNT
        | SYSCALL_REGISTER_PEER
        | SYSCALL_UNREGISTER_PEER
        | SYSCALL_ADD_SIGNATORY
        | SYSCALL_REMOVE_SIGNATORY
        | SYSCALL_SET_ACCOUNT_QUORUM
        | SYSCALL_SET_ACCOUNT_DETAIL
        | SYSCALL_REGISTER_ASSET
        | SYSCALL_UNREGISTER_ASSET
        | SYSCALL_MINT_ASSET
        | SYSCALL_BURN_ASSET
        | SYSCALL_TRANSFER_V1
        | SYSCALL_NFT_MINT_ASSET
        | SYSCALL_NFT_TRANSFER_ASSET
        | SYSCALL_NFT_SET_METADATA
        | SYSCALL_NFT_BURN_ASSET
        | SYSCALL_TRANSFER_V1_BATCH_APPLY
        | SYSCALL_CREATE_ROLE
        | SYSCALL_DELETE_ROLE
        | SYSCALL_GRANT_ROLE
        | SYSCALL_REVOKE_ROLE
        | SYSCALL_GRANT_PERMISSION
        | SYSCALL_REVOKE_PERMISSION
        | SYSCALL_GRANT_CONTRACT_PERMISSION
        | SYSCALL_REVOKE_CONTRACT_PERMISSION
        | SYSCALL_CREATE_TRIGGER
        | SYSCALL_REMOVE_TRIGGER
        | SYSCALL_SET_TRIGGER_ENABLED
        | SYSCALL_DEACTIVATE_CONTRACT_INSTANCE
        | SYSCALL_REMOVE_SMART_CONTRACT_BYTES
        | SYSCALL_REGISTER_SMART_CONTRACT_CODE
        | SYSCALL_REGISTER_SMART_CONTRACT_BYTES
        | SYSCALL_ACTIVATE_CONTRACT_INSTANCE
        | SYSCALL_ESCROW_OPEN_OFFER
        | SYSCALL_ESCROW_ACCEPT
        | SYSCALL_ESCROW_MARK_PAYMENT_SENT
        | SYSCALL_ESCROW_RELEASE
        | SYSCALL_ESCROW_CANCEL
        | SYSCALL_ESCROW_OPEN_DISPUTE
        | SYSCALL_ESCROW_RESOLVE_DISPUTE
        | SYSCALL_ASSET_LOCK_OPEN
        | SYSCALL_ASSET_LOCK_DRAWDOWN
        | SYSCALL_ASSET_LOCK_CANCEL
        | SYSCALL_ASSET_LOCK_EXPIRE
        | SYSCALL_TRANSFER_TO_LINKED_FI
        | SYSCALL_ASSET_LOCK_DRAWDOWN_WATERFALL
        | SYSCALL_ASSET_LOCK_CANCEL_WATERFALL
        | SYSCALL_ASSET_LOCK_EXPIRE_WATERFALL => instruction_reservation(),
        // Core reserves the remaining gas for these calls. The successful
        // refund is usable only on a path that returns through the root frame.
        SYSCALL_SET_ASSET_TRANSFER_AVAILABILITY
        | SYSCALL_SET_ASSET_TRANSFER_DAILY_LIMIT
        | SYSCALL_SET_ASSET_HOLDING_LIMIT
        | SYSCALL_ACCOUNT_RECOVERY_PROPOSE
        | SYSCALL_ACCOUNT_RECOVERY_APPROVE
        | SYSCALL_ACCOUNT_RECOVERY_CANCEL
            if pricing.scope == Scope::Returned =>
        {
            Ok(gas::native::BASE_CUSTOM)
        }
        SYSCALL_ACCOUNT_RECOVERY_FINALIZE if pricing.scope == Scope::Returned => add(
            gas::native::BASE_CUSTOM,
            gas::native::KAIGI_RECORD_READ_ESCROW,
        ),
        SYSCALL_SET_SMARTCONTRACT_EXECUTION_DEPTH if pricing.scope == Scope::Returned => {
            // Zero is a no-op. Otherwise Core queues one SetParameter.
            Ok(gas::HOST_BYTE_GAS_BASE.max(gas::native::BASE_CUSTOM))
        }
        SYSCALL_CREATE_NFTS_FOR_ALL_USERS if pricing.scope == Scope::Returned => {
            // At most one NFT registration and transfer per recipient.
            let cap = u64::try_from(gas::native::CREATE_NFTS_FOR_ALL_MAX_RECIPIENTS)
                .map_err(|_| OVERFLOW)?;
            let pair = add(gas::native::BASE_REGISTER, gas::NATIVE_TRANSFER_GAS)?;
            Ok(gas::HOST_BYTE_GAS_BASE.max(pair.checked_mul(cap).ok_or(OVERFLOW)?))
        }
        SYSCALL_SUBSCRIPTION_RECORD_USAGE if pricing.scope == Scope::Returned => {
            subscription_write()
        }
        SYSCALL_SUBSCRIPTION_BILL if pricing.scope == Scope::Returned => {
            // Include the payment, state, invoice, trigger removal and renewal.
            // Skips and cancellations can only omit effects from this list.
            let write = subscription_write()?;
            let renewal = add(
                gas::native::BASE_REGISTER,
                gas::native::TRIGGER_REGISTRATION_SURCHARGE,
            )?;
            let triggers = add(gas::native::BASE_UNREGISTER, renewal)?;
            add(add(write, write)?, add(gas::NATIVE_TRANSFER_GAS, triggers)?)
        }
        SYSCALL_AXT_TOUCH if pricing.scope == Scope::Returned => {
            // Data space ID and optional manifest are priced independently.
            byte_price(gas::HOST_BYTE_GAS_BASE, 2)
        }
        SYSCALL_VERIFY_DS_PROOF if pricing.scope == Scope::Returned => {
            byte_price(gas::HOST_VERIFY_GAS_BASE, 1)
        }
        SYSCALL_AXT_STAGE_ANCHORED_SPEND if pricing.scope == Scope::Returned => {
            byte_price(gas::HOST_BYTE_GAS_BASE, 1)
        }
        // Only these direct singular lookups bill exactly one item plus
        // the payload they publish. Other queries also meter source traversal.
        SYSCALL_RESOLVE_ACCOUNT_ALIAS
        | SYSCALL_QUERY_GET_PARAMETER
        | SYSCALL_QUERY_GET_CONTRACT_INSTANCE
            if pricing.scope == Scope::Returned =>
        {
            Ok(gas::ledger_query_gas_v1(
                gas::LEDGER_QUERY_GAS_BASE_SINGULAR,
                gas::LEDGER_QUERY_GAS_PER_ITEM,
                0,
                1,
                maximum_envelope(),
            ))
        }
        SYSCALL_TLV_EQ => byte_price(gas::HOST_BYTE_GAS_BASE, 2),
        SYSCALL_AXT_BEGIN
        | SYSCALL_AXT_STAGE_ANCHORED_PAIR
        | SYSCALL_SHA256_HASH
        | SYSCALL_SHA3_HASH
        | SYSCALL_SM3_HASH
        | SYSCALL_BLAKE2B256_HASH
        | SYSCALL_KECCAK256_HASH
        | SYSCALL_IROHA_HASH
        | SYSCALL_NORMALIZE_NORITO_BYTES
        | SYSCALL_INPUT_PUBLISH_TLV
        | SYSCALL_POINTER_TO_NORITO
        | SYSCALL_POINTER_FROM_NORITO
        | SYSCALL_TLV_LEN => byte_price(gas::HOST_BYTE_GAS_BASE, 1),
        SYSCALL_STATE_GET if pricing.scope == Scope::Returned => Ok(host::state_value_gas(
            STATE_MAX_PATH_FRAME_BYTES,
            STATE_MAX_VALUE_BYTES,
        )),
        SYSCALL_STATE_SCAN if pricing.scope == Scope::Returned => {
            Ok(ivm::state_scan::MAX_RETURNED_GAS_V1)
        }
        SYSCALL_EMIT_CONTRACT_EVENT if pricing.scope == Scope::Returned => {
            pricing.event_gas.ok_or("no bounded event declaration")
        }
        SYSCALL_STATE_MAP_KEY_AT => Ok(gas::syscall_byte_gas(
            gas::HOST_BYTE_GAS_BASE,
            STATE_MAP_MAX_PAGE_BYTES + STATE_MAP_MAX_BASE_FRAME_BYTES,
            STATE_MAP_MAX_KEY_BYTES,
        )),
        SYSCALL_STATE_VALUE_ENCODE | SYSCALL_STATE_VALUE_DECODE
            if pricing.scope == Scope::Returned =>
        {
            literal_codec(pc, words, joins, pricing.codec_prices)
        }
        SYSCALL_VALUE_ENCODE | SYSCALL_VALUE_TO_STRING if pricing.scope == Scope::Returned => {
            literal_codec(pc, words, joins, pricing.value_prices)
        }
        SYSCALL_STATE_SET => Ok(host::state_value_gas(
            STATE_MAX_PATH_FRAME_BYTES,
            STATE_MAX_VALUE_BYTES,
        )),
        SYSCALL_STATE_DEL | SYSCALL_STATE_HAS | SYSCALL_STATE_LEN => {
            Ok(host::state_path_gas(STATE_MAX_PATH_FRAME_BYTES))
        }
        SYSCALL_STATE_PATH_FROM_NAME => Ok(gas::syscall_byte_gas(
            gas::HOST_BYTE_GAS_BASE,
            STATE_MAP_MAX_BASE_FRAME_BYTES,
            STATE_MAP_MAX_BASE_FRAME_BYTES,
        )),
        SYSCALL_BUILD_PATH_KEY_NORITO => Ok(gas::syscall_byte_gas(
            gas::HOST_BYTE_GAS_BASE,
            STATE_MAP_MAX_BASE_FRAME_BYTES + STATE_MAP_MAX_KEY_BYTES,
            STATE_MAX_PATH_FRAME_BYTES,
        )),
        SYSCALL_TRANSFER_ASSET_SCOPED => Ok(gas::NATIVE_TRANSFER_GAS),
        SYSCALL_TRANSFER_V1_BATCH_BEGIN | SYSCALL_TRANSFER_V1_BATCH_END => Ok(gas::G_FASTPQ_BATCH),
        number if is_numeric_v1_syscall(number) => numeric(number).map_err(|_| OVERFLOW),
        // A host error can consume the entire remaining reserve on GET
        // or a codec. Cross-contract execution has no local bound either.
        _ => Err("no input-independent bound for this host quote"),
    }
}

type Work = Result<u64, VMError>;

/// Division work need not increase with divisor length. Check every possible
/// pair instead of evaluating only the widest operands.
fn max_division(width: u64, work: fn(u64, u64) -> Work) -> Work {
    let mut high = 0;
    for a in 1..=width {
        for b in 1..=width {
            high = high.max(work(a, b)?);
        }
    }
    Ok(high)
}

/// The maximum intermediate is a two-mantissa product scaled by 10^56.
/// Reserve one more limb for rounding and sign handling.
fn decimal_work(number: u32) -> Work {
    let width = n::MAX_PRODUCT_LIMBS + n::pow10_limbs(n::MAX_PRODUCT_SCALE)? + 1;
    let align = n::scale_work(width, n::MAX_PRODUCT_SCALE)?.max(n::materialization_work(width));
    let product = n::multiplication_work(n::MAX_VALUE_LIMBS, n::MAX_VALUE_LIMBS)?;
    let finish = n::finalization_work(width);
    let normalize = n::checked_mul(
        u64::from(n::MAX_PRODUCT_SCALE),
        n::quotient_remainder_work(width, 1)?,
    )?;
    let operation = match number {
        SYSCALL_DECIMAL_EQ | SYSCALL_DECIMAL_NE | SYSCALL_DECIMAL_LT | SYSCALL_DECIMAL_LE
        | SYSCALL_DECIMAL_GT | SYSCALL_DECIMAL_GE | SYSCALL_QUANTITY_EQ | SYSCALL_QUANTITY_NE
        | SYSCALL_QUANTITY_LT | SYSCALL_QUANTITY_LE | SYSCALL_QUANTITY_GT | SYSCALL_QUANTITY_GE => {
            return n::checked_add(n::checked_mul(2, align)?, width);
        }
        SYSCALL_DECIMAL_ADD | SYSCALL_DECIMAL_SUB | SYSCALL_QUANTITY_ADD | SYSCALL_QUANTITY_SUB => {
            n::checked_add(n::checked_mul(2, align)?, width)?
        }
        SYSCALL_DECIMAL_MUL | SYSCALL_QUANTITY_MUL_DECIMAL => product,
        SYSCALL_DECIMAL_NEG => width,
        SYSCALL_DECIMAL_DIV_EXACT
        | SYSCALL_QUANTITY_DIV_DECIMAL_EXACT
        | SYSCALL_QUANTITY_RATIO_EXACT => {
            // The first alignment classifies the denominator. Each two
            // Euclidean divisions at least halve it. Dividing out factors
            // of 2 and 5 takes at most one successful division per bit and
            // two failed probes. Include the reduction and the final exact
            // quotient at the classified scale, with a second alignment.
            let bits = n::checked_mul(width, 64)?;
            let divisions = n::checked_add(n::checked_mul(3, bits)?, 4)?;
            let attempts =
                n::checked_mul(divisions, max_division(width, n::quotient_remainder_work)?)?;
            n::checked_add(
                attempts,
                n::checked_add(
                    n::classification_prepare_work(width, width)?,
                    n::checked_mul(4, align)?,
                )?,
            )?
        }
        SYSCALL_DECIMAL_TO_INT_EXACT
        | SYSCALL_DECIMAL_TO_INT_TRUNC
        | SYSCALL_DECIMAL_TO_INT_ROUND
        | SYSCALL_DECIMAL_DIV_ROUND
        | SYSCALL_QUANTITY_DIV_DECIMAL_ROUND
        | SYSCALL_QUANTITY_RATIO_ROUND
        | SYSCALL_DECIMAL_MUL_DIV_ROUND
        | SYSCALL_QUANTITY_MUL_DIV_ROUND => n::checked_add(
            product,
            n::checked_add(
                n::checked_mul(2, align)?,
                max_division(width, n::rounded_division_work)?,
            )?,
        )?,
        // New numeric operations must supply their own work argument.
        _ => return Err(VMError::Trap(ivm::error::VmTrap::UnknownSyscall(number))),
    };
    n::checked_add(operation, n::checked_add(normalize, finish)?)
}

fn arithmetic(number: u32) -> Work {
    let limbs = n::MAX_VALUE_LIMBS;
    match number {
        SYSCALL_INT_FROM_I64
        | SYSCALL_INT_FROM_U64
        | SYSCALL_INT_TO_I64
        | SYSCALL_INT_TO_U64
        | SYSCALL_INT_EQ
        | SYSCALL_INT_NE
        | SYSCALL_INT_LT
        | SYSCALL_INT_LE
        | SYSCALL_INT_GT
        | SYSCALL_INT_GE
        | SYSCALL_DECIMAL_FROM_INT
        | SYSCALL_QUANTITY_FROM_INT
        | SYSCALL_QUANTITY_FROM_DECIMAL
        | SYSCALL_QUANTITY_TO_DECIMAL => Ok(limbs),
        SYSCALL_INT_NEG => n::checked_int_unary_work(limbs),
        SYSCALL_INT_ADD | SYSCALL_INT_SUB => n::checked_int_additive_work(limbs, limbs),
        SYSCALL_INT_MUL => n::checked_int_multiplication_work(limbs, limbs),
        SYSCALL_INT_DIV | SYSCALL_INT_REM => max_division(limbs, n::checked_int_division_work),
        SYSCALL_INT_WRAP_NEG | SYSCALL_INT_WRAP_ADD | SYSCALL_INT_WRAP_SUB
        | SYSCALL_INT_WRAP_MUL => {
            let work = n::wrapping_multiplication_work(limbs, limbs)?
                .max(n::wrapping_additive_work(limbs, limbs)?)
                .max(n::wrapping_unary_work(limbs)?);
            n::checked_add(work, n::wrapping_reduction_work(n::MAX_PRODUCT_LIMBS + 1)?)
        }
        SYSCALL_INT_ABS | SYSCALL_INT_MIN | SYSCALL_INT_MAX | SYSCALL_INT_MEAN
        | SYSCALL_INT_DIV_CEIL | SYSCALL_INT_GCD | SYSCALL_INT_ISQRT => {
            // Absolute values, sums and quotient increments need at most one
            // extra limb. Count input/result checks, copies, signs and adds.
            let width = limbs + 1;
            let bits = n::checked_mul(limbs, 64)?;
            let base = n::checked_mul(8, width)?;
            let division = max_division(width, n::quotient_remainder_work)?;
            let extra = match number {
                SYSCALL_INT_GCD => n::checked_mul(n::checked_mul(2, bits)?, division)?,
                SYSCALL_INT_ISQRT => {
                    // Integer Newton iteration starts above floor(sqrt(x)).
                    // Its excess over floor(sqrt(x)) halves (rounding up)
                    // until at most one, then reaches zero or stops.
                    let iteration = n::checked_mul(2, n::checked_add(division, width)?)?;
                    n::checked_mul(n::checked_add(bits, 3)?, iteration)?
                }
                _ => division,
            };
            n::checked_add(base, extra)
        }
        _ => decimal_work(number),
    }
}

/// Numeric headers impose a frame cap before any variable-length debit.
/// Allow a canonicality probe per input during both decoding and arithmetic,
/// plus result-length inspection and one complete output even on a trap.
fn numeric(number: u32) -> Work {
    let inputs = match number {
        SYSCALL_DECIMAL_MUL_DIV_ROUND | SYSCALL_QUANTITY_MUL_DIV_ROUND => 4,
        SYSCALL_DECIMAL_DIV_ROUND
        | SYSCALL_QUANTITY_DIV_DECIMAL_ROUND
        | SYSCALL_QUANTITY_RATIO_ROUND => 3,
        _ => 2,
    };
    let frame = MAX_INT_FRAME_BYTES_V1
        .max(MAX_DECIMAL_FRAME_BYTES_V1)
        .max(MAX_QUANTITY_FRAME_BYTES_V1);
    let envelope = n::checked_bytes(frame + NUMERIC_POINTER_ENVELOPE_OVERHEAD_V1)?;
    let validation = n::checked_add(
        n::numeric_frame_validation_work(frame)?,
        n::checked_mul(2, n::quotient_remainder_work(n::MAX_VALUE_LIMBS, 1)?)?,
    )?;
    n::successful_call_gas(n::SuccessfulCallGas {
        input_envelope_bytes: n::checked_mul(inputs, envelope)?,
        input_hash_frame_bytes: n::checked_mul(inputs, n::checked_bytes(frame)?)?,
        output_envelope_bytes: envelope,
        output_frame_bytes: n::checked_bytes(frame)?,
        output_length_limb_work: n::finalization_work(n::MAX_VALUE_LIMBS + 1),
        arithmetic_limb_work: arithmetic(number)?,
        validation_limb_work: n::checked_mul(inputs, validation)?,
        normalization_limb_work: 0, // Included in decimal_work.
    })
}
