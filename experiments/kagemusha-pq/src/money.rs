//! Checked monetary arithmetic for the isolated wallet proof.

use plonky2::{
    field::types::Field,
    iop::target::{BoolTarget, Target},
};

use crate::{B, F};

/// A u128 in base 2^32, least significant limb first.
pub(crate) type Word = [Target; 4];

/// Encode a balance, payment amount or fee for the witness.
pub(crate) fn limbs(value: u128) -> [F; 4] {
    std::array::from_fn(|i| F::from_canonical_u32((value >> (32 * i)) as u32))
}

/// Bootstrap starts at zero. Send debits the amount and fee. Load and Receive
/// credit only the amount. The caller authenticates the operation and inputs.
pub(crate) fn checked_balance(
    b: &mut B,
    old: Word,
    amount: Word,
    fee: Word,
    is_boot: BoolTarget,
    is_send: BoolTarget,
) -> Word {
    b.assert_bool(is_boot);
    b.assert_bool(is_send);
    let both = b.and(is_boot, is_send);
    b.assert_zero(both.target);

    for limb in old.into_iter().chain(amount).chain(fee) {
        b.range_check(limb, 32);
    }
    // Each sum is below 2^34, so zero is equivalent to all limbs being zero.
    let zero = b.zero();
    let old_sum = b.add_many(old);
    let amount_sum = b.add_many(amount);
    let fee_sum = b.add_many(fee);
    let amount_zero = b.is_equal(amount_sum, zero);
    b.connect(amount_zero.target, is_boot.target);
    b.conditional_assert_eq(is_boot.target, old_sum, zero);
    let no_fee = b.not(is_send);
    b.conditional_assert_eq(no_fee.target, fee_sum, zero);

    // For radix R = 2^32, the signed carry is in [-2, 1]. Store carry + 2.
    // Splitting old + delta + carry + 2R gives the result limb and the next
    // biased carry. The full range [0, 4R - 1] fits exactly in Goldilocks.
    let bias = b.two();
    let mut carry = bias;
    let result = std::array::from_fn(|i| {
        // delta = amount - is_send * (2 * amount + fee)
        let adjustment = b.mul_const_add(F::TWO, amount[i], fee[i]);
        let debit = b.mul_sub(is_send.target, adjustment, amount[i]);
        let offset = b.add_const(old[i], F::from_canonical_u64((2u64 << 32) - 2));
        let with_carry = b.add(offset, carry);
        let total = b.sub(with_carry, debit);
        let (low, high) = b.split_low_high(total, 32, 34);
        carry = high;
        low
    });
    // A final nonzero signed carry would wrap the 128-bit result.
    b.connect(carry, bias);
    result
}

#[cfg(test)]
mod tests {
    use plonky2::{
        iop::witness::{PartialWitness, WitnessWrite},
        plonk::{circuit_data::CircuitConfig, config::PoseidonGoldilocksConfig},
    };

    use super::*;

    #[test]
    fn limbs_follow_little_endian_word_order() {
        assert_eq!(
            limbs(0xaabbccdd_01234567_89abcdef_ffffffff),
            [u32::MAX, 0x89abcdef, 0x01234567, 0xaabbccdd].map(F::from_canonical_u32)
        );
    }

    #[test]
    fn proves_exact_balances_and_rejects_wrapped_or_malformed_inputs() {
        let mut b = B::new(CircuitConfig::standard_recursion_config());
        let old = b.add_virtual_target_arr();
        let amount = b.add_virtual_target_arr();
        let fee = b.add_virtual_target_arr();
        // Deliberately leave both selectors unconstrained outside the gadget.
        let boot = b.add_virtual_bool_target_unsafe();
        let send = b.add_virtual_bool_target_unsafe();
        let result = checked_balance(&mut b, old, amount, fee, boot, send);
        b.register_public_inputs(&result);
        let data = b.build::<PoseidonGoldilocksConfig>();

        let prove = |values: [[F; 4]; 3], flags: [u32; 2]| -> Option<Vec<F>> {
            let mut witness = PartialWitness::new();
            for (targets, value) in [old, amount, fee].into_iter().zip(values) {
                witness.set_target_arr(&targets, &value).unwrap();
            }
            witness
                .set_target_arr(
                    &[boot.target, send.target],
                    &flags.map(F::from_canonical_u32),
                )
                .unwrap();
            let proof = data.prove(witness).ok()?;
            let output = proof.public_inputs.clone();
            data.verify(proof).ok()?;
            Some(output)
        };
        let max = u128::MAX;
        let boundary = 1u128 << 96;
        for (inputs, flags, expected) in [
            ([0, 0, 0], [1, 0], 0),
            ([0, max, 0], [0, 0], max),
            ([boundary - 1, 1, 0], [0, 0], boundary),
            ([boundary, 1, 0], [0, 1], boundary - 1),
            ([100, 98, 2], [0, 1], 0),
            // A borrow of two crosses three consecutive limb boundaries.
            ([2 * boundary, boundary - 1, boundary - 1], [0, 1], 2),
        ] {
            assert_eq!(prove(inputs.map(limbs), flags).unwrap(), limbs(expected));
        }
        for (inputs, flags) in [
            ([max, 1, 0], [0, 0]),
            ([0, 1, 0], [0, 1]),
            ([100, 100, 1], [0, 1]),
            ([max, max, 1], [0, 1]),
            ([0, max, max], [0, 1]),
            ([0, 0, 0], [0, 0]),
            ([100, 0, 1], [0, 1]),
            ([0, 1, 1], [0, 0]),
            ([1, 0, 0], [1, 0]),
            ([0, 1, 0], [1, 0]),
            ([0, 0, 1], [1, 0]),
            ([0, 0, 0], [1, 1]),
            ([0, 0, 0], [2, 0]),
            ([100, 1, 0], [0, 2]),
        ] {
            assert!(
                prove(inputs.map(limbs), flags).is_none(),
                "{inputs:?} {flags:?}"
            );
        }
        // Without range checks these aliases have valid u128 differences.
        for i in 0..3 {
            let mut inputs = [1u128 << 64, 1, 0].map(limbs);
            inputs[i][0] = F::from_canonical_u64(1 << 32);
            assert!(prove(inputs, [0, 1]).is_none(), "oversized word {i}");
        }
    }
}
