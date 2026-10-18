//! Additive checked construction helpers for future compiled execution adapters.
//!
//! The retained `RaceV1` profiles do not use this module and do not commit its source.
//! Existing `IntegerAirV1` interval metadata is not a range proof. These helpers emit
//! actual equations, but do not install arbitrary relations or qualify a new profile.

use super::integer_air::{IntegerAirV1, Value};

/// Conservative endpoint cap. A signed interval spans at most 2^46, leaving both
/// decomposition slack and every helper's host operation far below 2^50 and p.
const MAX_ENDPOINT: i64 = 1_i64 << 45;

/// A checked constructor rejected an interval before mutating the arithmetic graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub(super) enum CheckedIntegerAirErrorV1 {
    /// Endpoints are reversed or outside the helper's conservative integer domain.
    #[error("checked AIR endpoints must be ordered and within +/-2^45")]
    Bounds,
}

/// A Boolean field value whose equation was emitted by a checked constructor.
///
/// Like the private raw `Value`, this token belongs to the graph that created it.
/// Checked selection emits its own Boolean equation as well; interval metadata or
/// a token from a different graph is never sufficient to omit that equation.
#[derive(Clone, Copy, Debug)]
pub(super) struct CheckedBooleanV1(Value);

impl CheckedBooleanV1 {
    /// Use the constrained Boolean as an ordinary operand in the same graph.
    pub(super) fn value(self) -> Value {
        self.0
    }
}

fn validate_bounds(low: i64, high: i64) -> Result<i64, CheckedIntegerAirErrorV1> {
    if low > high || low < -MAX_ENDPOINT || high > MAX_ENDPOINT {
        return Err(CheckedIntegerAirErrorV1::Bounds);
    }
    let width = i128::from(high) - i128::from(low);
    i64::try_from(width).map_err(|_| CheckedIntegerAirErrorV1::Bounds)
}

/// Introduce an input and constrain its exact signed integer interval.
///
/// Dividing `x-low` by one forces a nonnegative Boolean/radix-four decomposition,
/// rather than relying on its declared interval. The quotient has at most 47 bits.
/// The final comparison excludes power-of-two slack above `high-low`. Its offset
/// accommodates that *actual* decomposed quotient range, not only the metadata.
/// The represented intervals and all reconstruction sums are less than p, so no
/// second field representative can satisfy the signed bounds.
///
/// # Errors
/// Returns `Bounds` before adding any node for reversed or oversized endpoints.
pub(super) fn bounded_input_v1(
    air: &mut IntegerAirV1,
    low: i64,
    high: i64,
) -> Result<Value, CheckedIntegerAirErrorV1> {
    validate_bounds(low, high)?;
    let value = air.input(low, high);
    bounded_value_v1(air, value, low, high)
}

/// Constrain an existing column/expression to an exact signed interval. Rebinding
/// metadata here only sizes the emitted decomposition; the equations prove it.
/// Rejects unsafe endpoints before mutating the graph.
pub(super) fn bounded_value_v1(
    air: &mut IntegerAirV1,
    value: Value,
    low: i64,
    high: i64,
) -> Result<Value, CheckedIntegerAirErrorV1> {
    let width = validate_bounds(low, high)?;
    let value = Value { low, high, ..value };
    let shifted = air.sub_constant(value, low);
    let (decomposed, _) = air.divmod_unsigned(shifted, 1);
    let inside = air.less(decomposed, Value::constant(width + 1));
    air.equate(inside, Value::constant(1));
    Ok(value)
}

fn enforce_boolean(air: &mut IntegerAirV1, value: Value) {
    // Normalizing metadata here does not assert Booleanity: the polynomial below
    // proves it. It also prevents untrusted broad metadata from overflowing host
    // interval multiplication while constructing this exact degree-two equation.
    let boolean = Value {
        low: 0,
        high: 1,
        ..value
    };
    let complement = air.not(boolean);
    let product = air.mul(boolean, complement);
    air.equate(product, Value::constant(0));
}

/// Introduce an input constrained to the exact field values zero or one.
pub(super) fn boolean_input_v1(air: &mut IntegerAirV1) -> CheckedBooleanV1 {
    let value = air.input(0, 1);
    constrain_boolean_v1(air, value)
}

/// Constrain an existing same-graph operand to zero or one, regardless of its
/// former interval metadata, and return a token usable by checked selection.
pub(super) fn constrain_boolean_v1(air: &mut IntegerAirV1, value: Value) -> CheckedBooleanV1 {
    enforce_boolean(air, value);
    CheckedBooleanV1(Value {
        low: 0,
        high: 1,
        ..value
    })
}

/// Select a branch while independently enforcing the selector's Boolean equation.
///
/// Branch integer ranges must already be established by checked inputs or the
/// adapter's verified arithmetic induction; this helper does not turn arbitrary
/// branch metadata into a range proof. Values must belong to this same graph.
///
/// # Errors
/// Returns `Bounds` before adding a node if branch metadata exceeds the checked
/// constructor domain. No caller-selected verifier or wire format is introduced.
pub(super) fn select_v1(
    air: &mut IntegerAirV1,
    condition: CheckedBooleanV1,
    yes: Value,
    no: Value,
) -> Result<Value, CheckedIntegerAirErrorV1> {
    validate_bounds(yes.low, yes.high)?;
    validate_bounds(no.low, no.high)?;
    enforce_boolean(air, condition.value());
    Ok(air.select(condition.value(), yes, no))
}

/// Exact variable positive-divisor division. Every operand and result receives
/// real interval equations, independent of the caller's unproved range metadata.
///
/// The maximum possible reconstructed numerator stays below 2^49, excluding
/// Goldilocks modular aliases even for an adversarial quotient/remainder pair.
/// Reversed ranges, nonpositive divisors and unsafe product bounds are rejected
/// before adding any nodes. This is a compiler building block, not a game proof.
pub(super) fn divmod_unsigned_v1(
    air: &mut IntegerAirV1,
    numerator: Value,
    divisor: Value,
) -> Result<(Value, Value), CheckedIntegerAirErrorV1> {
    let quotient_high = numerator
        .high
        .checked_div(divisor.low)
        .ok_or(CheckedIntegerAirErrorV1::Bounds)?;
    divmod_unsigned_bounded_v1(air, numerator, divisor, quotient_high)
}

/// Positive-divisor Euclidean division with an explicit, constrained quotient cap.
///
/// Unlike interval division, this admits correlated numerator/divisor inputs whose
/// independent worst-case quotient bound is too large. The cap is a real range
/// equation: inputs whose quotient exceeds it have no satisfying witness. All
/// operands receive actual nonnegative range constraints; the reconstruction
/// remains below 2^49. The <2^47 operand cap also leaves room for the comparison
/// offset and decomposition slack below the raw compiler's 50-bit boundary.
///
/// # Errors
/// Returns `Bounds` without graph mutation for invalid/unsafe operand intervals,
/// a negative or excessive quotient cap, or an unsafe reconstruction product.
pub(super) fn divmod_unsigned_bounded_v1(
    air: &mut IntegerAirV1,
    numerator: Value,
    divisor: Value,
    max_quotient: i64,
) -> Result<(Value, Value), CheckedIntegerAirErrorV1> {
    const LIMIT: i64 = 1_i64 << 47;
    if numerator.low < 0
        || numerator.low > numerator.high
        || numerator.high >= LIMIT
        || divisor.low <= 0
        || divisor.low > divisor.high
        || divisor.high >= LIMIT
        || !(0..LIMIT).contains(&max_quotient)
    {
        return Err(CheckedIntegerAirErrorV1::Bounds);
    }
    let quotient_high = max_quotient.min(numerator.high / divisor.low);
    if i128::from(quotient_high) * i128::from(divisor.high) + i128::from(divisor.high - 1)
        >= (1_i128 << 49)
    {
        return Err(CheckedIntegerAirErrorV1::Bounds);
    }
    Ok(air.divmod_unsigned_variable(numerator, divisor, quotient_high))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        execution_proofs::integer_air::{Source, field},
        privacy_engines::transparent_stark::GoldilocksFieldV1 as F,
    };

    fn accepts(air: &IntegerAirV1, input: i64) -> bool {
        let row = air
            .witness(&[input], &[])
            .into_iter()
            .map(field)
            .collect::<Vec<_>>();
        air.residues(&row, &row, &[])
            .iter()
            .all(|value| *value == F::ZERO)
    }

    /// Recompute all algebraic operations at an arbitrary field input. Quotients,
    /// remainders and digits are chosen from canonical nonnegative field residues.
    /// This constructs a complete adversarial assignment, without reusing the
    /// host selector branch that assumes an ordinary Boolean input.
    fn field_assignment(air: &IntegerAirV1, input: F) -> Vec<F> {
        field_assignment_with_overrides(air, &[input], &[])
    }

    fn field_assignment_with_overrides(
        air: &IntegerAirV1,
        inputs: &[F],
        overrides: &[(usize, F)],
    ) -> Vec<F> {
        let outputs = (0..air.width())
            .map(|index| Value {
                source: Source::Column(index),
                low: 0,
                high: 0,
            })
            .collect::<Vec<_>>();
        let (nodes, outputs) = air.export_graph(&outputs);
        fn read(value: &[i64], nodes: &[F], inputs: &[F]) -> F {
            match value[0] {
                0 => field(value[1]),
                2 => nodes[value[1] as usize],
                3 => inputs[value[1] as usize],
                _ => panic!("unexpected fixed operand in selector fixture"),
            }
        }
        let mut fields = Vec::new();
        for (node_index, node) in nodes.into_iter().enumerate() {
            if let Some((_, value)) = overrides
                .iter()
                .find(|(column, _)| outputs[*column] == [2, node_index as i64])
            {
                fields.push(*value);
                continue;
            }
            let operands = node[1..]
                .chunks_exact(2)
                .map(|operand| read(operand, &fields, inputs))
                .collect::<Vec<_>>();
            fields.push(match node[0] {
                0 => operands[0].add(operands[1]),
                1 => operands[0].sub(operands[1]),
                2 => operands[0].mul(operands[1]),
                3 => operands[2].add(operands[0].mul(operands[1].sub(operands[2]))),
                4 => F(operands[0].0.checked_div(operands[1].0).unwrap_or(0)),
                5 => F(operands[0].0.checked_rem(operands[1].0).unwrap_or(0)),
                6 => F((operands[0].0 >> operands[1].0) & 1),
                7 => F((operands[0].0 >> operands[1].0) & 3),
                8 => F(u64::from(operands[0] == operands[1])),
                _ => panic!("unexpected graph opcode"),
            });
        }
        outputs
            .iter()
            .map(|operand| read(operand, &fields, inputs))
            .collect()
    }

    #[test]
    fn variable_division_constrains_inputs_outputs_and_exact_remainder() {
        let mut air = IntegerAirV1::default();
        // Deliberately unchecked inputs: the division helper must emit their bounds.
        let numerator = air.input(0, 1000);
        let denominator = air.input(1, 31);
        let (q, r) = divmod_unsigned_v1(&mut air, numerator, denominator).unwrap();
        let Source::Column(qc) = q.source else {
            panic!("quotient column")
        };
        let Source::Column(rc) = r.source else {
            panic!("remainder column")
        };
        for n in [0, 1, 31, 999, 1000] {
            for d in 1..=31 {
                let values = air.witness(&[n, d], &[]);
                assert_eq!((values[qc], values[rc]), (n / d, n % d));
                let row = values.into_iter().map(field).collect::<Vec<_>>();
                assert!(air.residues(&row, &row, &[]).iter().all(|x| *x == F::ZERO));
                for column in [qc, rc] {
                    let mut forged = row.clone();
                    forged[column] = forged[column].add(F::ONE);
                    assert!(
                        air.residues(&forged, &forged, &[])
                            .iter()
                            .any(|x| *x != F::ZERO)
                    );
                }
            }
        }
        for input in [[-1, 2], [1001, 2], [100, 0], [100, 32], [100, -1]] {
            let row = air
                .witness(&input, &[])
                .into_iter()
                .map(field)
                .collect::<Vec<_>>();
            assert!(air.residues(&row, &row, &[]).iter().any(|x| *x != F::ZERO));
        }
    }

    #[test]
    fn variable_division_rejects_consistent_false_euclidean_and_field_assignments() {
        let mut air = IntegerAirV1::default();
        let n = air.input(0, 1000);
        let d = air.input(1, 31);
        let (q, r) = divmod_unsigned_v1(&mut air, n, d).unwrap();
        let Source::Column(qc) = q.source else {
            panic!("column")
        };
        let Source::Column(rc) = r.source else {
            panic!("column")
        };
        let inputs = [field(100), field(7)];
        let honest = field_assignment_with_overrides(&air, &inputs, &[]);
        assert!(
            air.residues(&honest, &honest, &[])
                .iter()
                .all(|v| *v == F::ZERO)
        );
        for (quotient, remainder) in [
            (field(13), field(9)),
            (field(15), field(-5)),
            (field(100).mul(field(7).inv().unwrap()), F::ZERO),
        ] {
            // Each forgery preserves n=q*d+r, and every downstream auxiliary is
            // recomputed. Only the Euclidean interval/integrality rules reject it.
            assert_eq!(quotient.mul(inputs[1]).add(remainder), inputs[0]);
            let forged =
                field_assignment_with_overrides(&air, &inputs, &[(qc, quotient), (rc, remainder)]);
            assert!(
                air.residues(&forged, &forged, &[])
                    .iter()
                    .any(|v| *v != F::ZERO)
            );
        }
    }

    #[test]
    fn variable_division_rejects_unsafe_graph_before_mutation() {
        let mut air = IntegerAirV1::default();
        for (n, d) in [
            (Value::constant(-1), Value::constant(2)),
            (Value::constant(1), Value::constant(0)),
            (
                Value {
                    low: 0,
                    high: 1_i64 << 44,
                    ..Value::constant(0)
                },
                Value {
                    low: 1,
                    high: 1_i64 << 30,
                    ..Value::constant(1)
                },
            ),
        ] {
            assert!(divmod_unsigned_v1(&mut air, n, d).is_err());
            assert_eq!(air.width(), 0);
        }
    }

    #[test]
    fn bounded_quotient_admits_correlated_slabs_and_enforces_the_exact_cap() {
        let mut air = IntegerAirV1::default();
        let n = air.input(0, 1_i64 << 41);
        let d = air.input(1, 1_i64 << 21);
        let before = air.width();
        assert!(divmod_unsigned_v1(&mut air, n, d).is_err());
        assert_eq!(air.width(), before);
        let (q, r) = divmod_unsigned_bounded_v1(&mut air, n, d, 1 << 20).unwrap();
        let (Source::Column(qc), Source::Column(rc)) = (q.source, r.source) else {
            panic!("quotient/remainder columns")
        };
        for (numerator, divisor) in [(0, 1), (1, 2), (1 << 20, 1), ((1_i64 << 41) - 1, 1 << 21)] {
            let row = air.field_assignment(&[field(numerator), field(divisor)], &[]);
            assert_eq!(row[qc], field(numerator / divisor));
            assert_eq!(row[rc], field(numerator % divisor));
            assert!(air.residues(&row, &row, &[]).iter().all(|v| *v == F::ZERO));
        }
        let inputs = [field((1 << 20) + 1), field(1)];
        let excessive = air.field_assignment(&inputs, &[]);
        assert!(
            air.residues(&excessive, &excessive, &[])
                .iter()
                .any(|v| *v != F::ZERO)
        );
        // This forged pair preserves n=q*d+r but shifts the excess into r.
        let forged = air.field_assignment(&inputs, &[(qc, field(1 << 20)), (rc, F::ONE)]);
        assert!(
            air.residues(&forged, &forged, &[])
                .iter()
                .any(|v| *v != F::ZERO)
        );
    }

    #[test]
    fn bounded_quotient_zero_and_largest_safe_operand_have_actual_range_equations() {
        let mut air = IntegerAirV1::default();
        let n = air.input(0, (1_i64 << 47) - 1);
        let d = air.input(1, 7);
        divmod_unsigned_bounded_v1(&mut air, n, d, 0).unwrap();
        for (numerator, divisor, accepted) in
            [(0, 1, true), (6, 7, true), (7, 7, false), (1, 1, false)]
        {
            let row = air.field_assignment(&[field(numerator), field(divisor)], &[]);
            assert_eq!(
                air.residues(&row, &row, &[]).iter().all(|v| *v == F::ZERO),
                accepted
            );
        }
    }

    #[test]
    fn bounded_quotient_rejects_unsafe_parameters_without_graph_mutation() {
        let value = |low, high| Value {
            low,
            high,
            ..Value::constant(0)
        };
        for (n, d, cap) in [
            (value(0, 10), value(1, 2), -1),
            (value(0, 10), value(1, 2), 1_i64 << 47),
            (value(0, 1_i64 << 47), value(1, 2), 1),
            (value(0, 10), value(1, 1_i64 << 47), 1),
            (value(0, (1_i64 << 48) - 1), value(1, 1), 0),
            (value(0, 1_i64 << 44), value(1, 1_i64 << 30), 1_i64 << 20),
            (value(0, 10), value(0, 2), 1),
        ] {
            let mut air = IntegerAirV1::default();
            assert!(divmod_unsigned_bounded_v1(&mut air, n, d, cap).is_err());
            assert_eq!(air.width(), 0);
            assert_eq!(air.constraint_count(), 0);
        }
    }

    #[test]
    fn checked_signed_input_rejects_outside_both_bounds_and_singleton_aliases() {
        let mut air = IntegerAirV1::default();
        bounded_input_v1(&mut air, -10, 17).unwrap();
        for value in -40..=45 {
            assert_eq!(accepts(&air, value), (-10..=17).contains(&value), "{value}");
        }
        let mut singleton = IntegerAirV1::default();
        bounded_input_v1(&mut singleton, 7, 7).unwrap();
        assert!(accepts(&singleton, 7));
        assert!(!accepts(&singleton, 6));
        assert!(!accepts(&singleton, 8));
    }

    #[test]
    fn checked_input_construction_rejects_unsafe_bounds_without_mutating_graph() {
        let mut air = IntegerAirV1::default();
        for (low, high) in [
            (1, 0),
            (i64::MIN, 0),
            (0, i64::MAX),
            (-MAX_ENDPOINT - 1, 0),
            (0, MAX_ENDPOINT + 1),
        ] {
            assert!(matches!(
                bounded_input_v1(&mut air, low, high),
                Err(CheckedIntegerAirErrorV1::Bounds)
            ));
            assert_eq!(air.width(), 0);
        }
        bounded_input_v1(&mut air, -MAX_ENDPOINT, MAX_ENDPOINT).unwrap();
        assert!(accepts(&air, -MAX_ENDPOINT));
        assert!(accepts(&air, MAX_ENDPOINT));
        assert!(!accepts(&air, -MAX_ENDPOINT - 1));
        assert!(!accepts(&air, MAX_ENDPOINT + 1));
    }

    #[test]
    fn checked_range_rejects_large_field_residues_with_recomputed_auxiliaries() {
        let mut air = IntegerAirV1::default();
        bounded_input_v1(&mut air, -10, 17).unwrap();
        for input in [field(-10), field(-1), F::ZERO, field(17)] {
            let row = field_assignment(&air, input);
            assert!(
                air.residues(&row, &row, &[])
                    .iter()
                    .all(|value| *value == F::ZERO)
            );
        }
        for input in [field(-11), field(18), field(2).inv().unwrap()] {
            let row = field_assignment(&air, input);
            assert!(
                air.residues(&row, &row, &[])
                    .iter()
                    .any(|value| *value != F::ZERO)
            );
        }
    }

    #[test]
    fn checked_select_rejects_recomputed_fractional_witness_accepted_by_metadata_only_graph() {
        let half = field(2).inv().unwrap();
        let mut legacy = IntegerAirV1::default();
        let condition = legacy.input(0, 1);
        let output = legacy.select(condition, Value::constant(2), Value::constant(0));
        let row = field_assignment(&legacy, half);
        let Source::Column(index) = output.source else {
            panic!("output column")
        };
        assert_eq!(row[index], F::ONE);
        assert!(
            legacy
                .residues(&row, &row, &[])
                .iter()
                .all(|value| *value == F::ZERO)
        );

        let mut checked = IntegerAirV1::default();
        let condition = boolean_input_v1(&mut checked);
        select_v1(
            &mut checked,
            condition,
            Value::constant(2),
            Value::constant(0),
        )
        .unwrap();
        for input in [F::ZERO, F::ONE] {
            let row = field_assignment(&checked, input);
            assert!(
                checked
                    .residues(&row, &row, &[])
                    .iter()
                    .all(|value| *value == F::ZERO)
            );
        }
        for input in [half, field(-1), field(2)] {
            let row = field_assignment(&checked, input);
            assert!(
                checked
                    .residues(&row, &row, &[])
                    .iter()
                    .any(|value| *value != F::ZERO)
            );
        }
    }
}
