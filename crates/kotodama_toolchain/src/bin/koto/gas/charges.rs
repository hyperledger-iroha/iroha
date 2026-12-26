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
fn allocation(mut pc: usize, words: &[[u8; 4]], joins: &[bool]) -> Bound {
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
                return add(
                    gas::ALLOCATION_GAS_BASE,
                    bytes.div_ceil(gas::ALLOCATION_GAS_WORD_BYTES),
                );
            }
        }
    }
    Err("allocation request is not a proved constant")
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

/// Require a dominating literal schema in r10. Arbitrary state schemas may
/// encode aliases, so the heap size alone does not bound their codec work.
fn state_codec(mut pc: usize, words: &[[u8; 4]], joins: &[bool], prices: &[Option<u64>]) -> Bound {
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
                .ok_or("unpriced state schema");
        }
        if wide::opcode(word) != arithmetic::ADDI || wide::rd(word) == 10 {
            break;
        }
    }
    Err("state schema is not a proved literal")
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
        SYSCALL_ALLOC => allocation(pc, words, joins),
        SYSCALL_DEBUG_PRINT | SYSCALL_ABORT | SYSCALL_EXIT => Ok(gas::HOST_DEBUG_GAS_BASE),
        SYSCALL_DEBUG_LOG => add(gas::HOST_DEBUG_GAS_BASE, maximum_envelope()),
        SYSCALL_CONTRACT_ABORT => add(
            add(gas::HOST_DEBUG_GAS_BASE, 64 * 1024)?,
            pricing.message_bytes,
        ),
        SYSCALL_CURRENT_TIME_MS | SYSCALL_SYSVAR_BLOCK_TIME_MS | SYSCALL_SYSVAR_BLOCK_HEIGHT => {
            Ok(gas::HOST_BYTE_GAS_BASE)
        }
        SYSCALL_INPUT_PUBLISH_TLV
        | SYSCALL_POINTER_TO_NORITO
        | SYSCALL_POINTER_FROM_NORITO
        | SYSCALL_TLV_LEN
        | SYSCALL_TLV_EQ => {
            let count = if number == SYSCALL_TLV_EQ { 2 } else { 1 };
            let bytes = maximum_envelope().checked_mul(count).ok_or(OVERFLOW)?;
            add(
                gas::HOST_BYTE_GAS_BASE,
                bytes
                    .checked_mul(gas::SYSCALL_GAS_PER_BYTE)
                    .ok_or(OVERFLOW)?,
            )
        }
        SYSCALL_STATE_GET if pricing.scope == Scope::Returned => Ok(host::state_value_gas(
            STATE_MAX_PATH_FRAME_BYTES,
            STATE_MAX_VALUE_BYTES,
        )),
        SYSCALL_STATE_VALUE_ENCODE | SYSCALL_STATE_VALUE_DECODE
            if pricing.scope == Scope::Returned =>
        {
            state_codec(pc, words, joins, pricing.codec_prices)
        }
        SYSCALL_STATE_SET => Ok(host::state_value_gas(
            STATE_MAX_PATH_FRAME_BYTES,
            STATE_MAX_VALUE_BYTES,
        )),
        SYSCALL_STATE_DEL | SYSCALL_STATE_HAS | SYSCALL_STATE_LEN => {
            Ok(host::state_path_gas(STATE_MAX_PATH_FRAME_BYTES))
        }
        SYSCALL_STATE_PATH_FROM_NAME => Ok(host::state_value_gas(
            STATE_MAP_MAX_BASE_FRAME_BYTES,
            STATE_MAP_MAX_BASE_FRAME_BYTES,
        )),
        SYSCALL_BUILD_PATH_KEY_NORITO => Ok(host::state_value_gas(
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
