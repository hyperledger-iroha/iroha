//! Witness generation: runs a circuit's hint program over every row.
//!
//! Rows are independent once each row's starting state is known, so they are generated in
//! parallel. The application supplies the state sequence from its native reference execution;
//! every row checks that the circuit's next-state expressions reproduce the following state, so a divergence between
//! the circuit and the caller's reference semantics is caught before any proving work.

use rayon::prelude::*;

use crate::circuit::{
    Circuit, Hint, PUBLIC_ACTIVE, PUBLIC_CHECKPOINT, PUBLIC_FIRST, PUBLIC_LAST, PUBLIC_ROW, Var,
};
use crate::field::Fp;

/// Witness generation failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TraceError {
    /// The statement claims more steps than the circuit holds.
    #[error("{steps} steps exceed the circuit capacity {capacity}")]
    TooManySteps {
        /// Claimed steps.
        steps: usize,
        /// Maximum steps.
        capacity: usize,
    },
    /// A supplied matrix has the wrong shape.
    #[error("{0} has the wrong shape")]
    Shape(&'static str),
    /// A public value lies outside its declared interval.
    #[error("public column {column} row {row} value {value} is outside its declared interval")]
    PublicOutOfRange {
        /// Column.
        column: usize,
        /// Row.
        row: usize,
        /// Value.
        value: i64,
    },
    /// A state value lies outside its register's interval.
    #[error("register {register} row {row} value {value} is outside its declared interval")]
    StateOutOfRange {
        /// Register.
        register: usize,
        /// Row.
        row: usize,
        /// Value.
        value: i64,
    },
    /// The circuit's transition disagrees with the supplied next state.
    #[error(
        "row {row}: circuit computes register {register} = {circuit}, simulation says {native}"
    )]
    Divergence {
        /// Row.
        row: usize,
        /// Register.
        register: usize,
        /// Circuit value.
        circuit: i64,
        /// Supplied value.
        native: i64,
    },
    /// A recorded interval fact does not hold (a circuit bug).
    #[error("row {row}: assumption {assumption} does not hold")]
    Assumption {
        /// Row.
        row: usize,
        /// Assumption index.
        assumption: usize,
    },
    /// A range-checked value is outside its range (the step's arithmetic left its proven bounds), or a
    /// table lookup (numbered after the range lookups) packs no fixed-table row.
    #[error("row {row}: lookup {lookup} value {value} is not in its table")]
    LookupOutOfRange {
        /// Row.
        row: usize,
        /// Lookup index.
        lookup: usize,
        /// Value.
        value: i128,
    },
}

/// Builds every public column (engine columns first) for a statement with `steps` steps and an
/// optional checkpoint step.
///
/// `public_inputs[c][row]` supplies the application's own public columns for all rows.
///
/// # Errors
/// Rejects wrong shapes, too many steps, a checkpoint beyond the last step and values outside
/// declared intervals.
pub fn public_columns(
    circuit: &Circuit,
    steps: usize,
    checkpoint: Option<usize>,
    public_inputs: &[Vec<i64>],
) -> Result<Vec<Vec<i64>>, TraceError> {
    let n = circuit.rows();
    if steps > circuit.max_steps() {
        return Err(TraceError::TooManySteps {
            steps,
            capacity: circuit.max_steps(),
        });
    }
    if checkpoint.is_some_and(|step| step > steps) {
        return Err(TraceError::Shape("checkpoint beyond the last step"));
    }
    let engine = crate::circuit::ENGINE_PUBLIC_COLUMNS as usize;
    if public_inputs.len() + engine != circuit.public.len()
        || public_inputs.iter().any(|c| c.len() != n)
    {
        return Err(TraceError::Shape("public columns"));
    }
    let mut out = Vec::with_capacity(circuit.public.len());
    for column in 0..engine as u32 {
        out.push(
            (0..n)
                .map(|row| match column {
                    PUBLIC_ACTIVE => i64::from(row < steps),
                    PUBLIC_FIRST => i64::from(row == 0),
                    PUBLIC_LAST => i64::from(row == steps),
                    PUBLIC_ROW => i64::try_from(row).expect("trace height fits i64"),
                    PUBLIC_CHECKPOINT => i64::from(checkpoint == Some(row)),
                    _ => unreachable!(),
                })
                .collect(),
        );
    }
    out.extend(public_inputs.iter().cloned());
    for (column, (values, spec)) in out.iter().zip(&circuit.public).enumerate() {
        if let Some((row, value)) = values
            .iter()
            .enumerate()
            .find(|(_, v)| **v < spec.lo || **v > spec.hi)
        {
            return Err(TraceError::PublicOutOfRange {
                column,
                row,
                value: *value,
            });
        }
    }
    Ok(out)
}

/// The main trace, column-major, with the table multiplicities of its lookups.
#[derive(Clone, Debug)]
pub struct MainTrace {
    /// `columns[c][row]`.
    pub columns: Vec<Vec<Fp>>,
    /// Lookup counts over all rows in [`Circuit::table_len`] order: `multiplicities[v]` for range value
    /// `v`, then one per fixed-table row (empty without lookups).
    pub multiplicities: Vec<u64>,
}

fn eval_row(
    circuit: &Circuit,
    row: usize,
    public: &[Vec<i64>],
    state: &[i64],
    values: &mut [i128],
    field: &mut [Fp],
) {
    let lookup = |values: &[i128], var: Var| -> i128 {
        match var {
            Var::Main(i) => values[i as usize],
            Var::Public(i) => i128::from(public[i as usize][row]),
            Var::Next(_) => unreachable!("hints never read the next row"),
        }
    };
    for (index, column) in circuit.columns.iter().enumerate() {
        let (value, field_value) = match &column.hint {
            Hint::State(r) => (i128::from(state[*r as usize]), None),
            Hint::Quad(q) => (q.eval_i(|v| lookup(values, v)), None),
            Hint::LessThan(a, b) => (
                i128::from(a.eval_i(|v| lookup(values, v)) < b.eval_i(|v| lookup(values, v))),
                None,
            ),
            Hint::Limb { value, shift, bits } => {
                let v = value.eval_i(|x| lookup(values, x));
                ((v >> shift) & ((1i128 << bits) - 1), None)
            }
            Hint::DivTrunc(a, c) => (a.eval_i(|v| lookup(values, v)) / i128::from(*c), None),
            Hint::DivFloor(a, c) => (
                a.eval_i(|v| lookup(values, v)).div_euclid(i128::from(*c)),
                None,
            ),
            Hint::Equals(a, k) => (
                i128::from(a.eval_i(|v| lookup(values, v)) == i128::from(*k)),
                None,
            ),
            Hint::QuotientEquals { value, divisor, k } => (
                i128::from(
                    value
                        .eval_i(|v| lookup(values, v))
                        .div_euclid(i128::from(*divisor))
                        == i128::from(*k),
                ),
                None,
            ),
            Hint::Inverse(q) => {
                let v = Fp::from_i128(q.eval_i(|x| lookup(values, x)));
                // Later integer hints read zero here. Invert field denominators together
                // once the complete witness column has been assembled.
                (0, Some(v))
            }
            // A key outside the table reads zero; its packed row then fails the table lookup below.
            Hint::Table { table, key } => (
                usize::try_from(key.eval_i(|v| lookup(values, v)))
                    .ok()
                    .and_then(|key| circuit.tables[*table as usize].values.get(key))
                    .map_or(0, |value| i128::from(*value)),
                None,
            ),
        };
        values[index] = value;
        field[index] = field_value.unwrap_or_else(|| Fp::from_i128(value));
    }
}

/// Montgomery's trick applied only to the nonzero entries of an inverse-hint column.
fn invert_nonzero(column: &mut [Fp]) {
    let mut product = Fp::ONE;
    let mut prefix = Vec::new();
    for (index, &value) in column.iter().enumerate() {
        if value != Fp::ZERO && value != Fp::ONE {
            prefix.push((index, product));
            product *= value;
        }
    }
    if prefix.is_empty() {
        return;
    }
    let mut inverse = product.inverse().expect("nonzero product");
    for (index, before) in prefix.into_iter().rev() {
        let value = column[index];
        column[index] = inverse * before;
        inverse *= value;
    }
}

/// Validate the integer witness and add this row's lookup multiplicities to its group's histogram.
fn check_row(
    circuit: &Circuit,
    row: usize,
    public: &[Vec<i64>],
    values: &[i128],
    active: bool,
    next_state: Option<&[i64]>,
    counts: &mut [u64],
) -> Result<(), TraceError> {
    let lookup = |var| match var {
        Var::Main(i) => values[i as usize],
        Var::Public(i) => i128::from(public[i as usize][row]),
        Var::Next(_) => unreachable!("row checks read the current row"),
    };
    if let Some(next_state) = next_state {
        for (register, spec) in circuit.registers.iter().enumerate() {
            let expected = i128::from(next_state[register]);
            let computed = if active {
                spec.next.eval_i(lookup)
            } else {
                values[spec.column as usize]
            };
            if computed != expected {
                return Err(TraceError::Divergence {
                    row,
                    register,
                    circuit: i64::try_from(computed).unwrap_or(i64::MAX),
                    native: next_state[register],
                });
            }
        }
    }
    for (index, fact) in circuit.assumptions.iter().enumerate() {
        let v = fact.value.eval_i(lookup);
        if v < fact.lo || v > fact.hi {
            return Err(TraceError::Assumption {
                row,
                assumption: index,
            });
        }
    }
    // Multiplicity positions: range values first, then fixed-table rows.
    for (index, lin) in circuit.lookups.iter().enumerate() {
        let v = lin.eval_i(lookup);
        if v < 0 || v >= 1i128 << circuit.range_bits {
            return Err(TraceError::LookupOutOfRange {
                row,
                lookup: index,
                value: v,
            });
        }
        counts[v as usize] += 1;
    }
    for (index, lin) in circuit.table_lookups.iter().enumerate() {
        let v = lin.eval_i(lookup);
        let Some(position) = u64::try_from(v)
            .ok()
            .and_then(|packed| circuit.fixed_row_index(packed))
        else {
            return Err(TraceError::LookupOutOfRange {
                row,
                lookup: circuit.lookups.len() + index,
                value: v,
            });
        };
        counts[position + (1usize << circuit.range_bits)] += 1;
    }
    Ok(())
}

/// Generates the main trace.
///
/// `states[row]` is the state before step `row`; rows `steps..rows` repeat the final state.
///
/// # Errors
/// Rejects shape errors, divergence from the supplied states and failed range checks.
pub fn generate(
    circuit: &Circuit,
    public: &[Vec<i64>],
    steps: usize,
    states: &[Vec<i64>],
) -> Result<MainTrace, TraceError> {
    generate_inner(circuit, public, steps, states, true)
}

/// [`generate`] with an optional next-state check; with `check_transitions` off, `states` may also
/// hold one entry per row (padding included). Tests use it to build forged traces.
pub(crate) fn generate_inner(
    circuit: &Circuit,
    public: &[Vec<i64>],
    steps: usize,
    states: &[Vec<i64>],
    check_transitions: bool,
) -> Result<MainTrace, TraceError> {
    let n = circuit.rows();
    let registers = circuit.registers.len();
    let per_row = !check_transitions && states.len() == n;
    if (!per_row && states.len() != steps + 1) || states.iter().any(|s| s.len() != registers) {
        return Err(TraceError::Shape("states"));
    }
    for (row, state) in states.iter().enumerate() {
        for (register, (value, spec)) in state.iter().zip(&circuit.registers).enumerate() {
            if *value < spec.lo || *value > spec.hi {
                return Err(TraceError::StateOutOfRange {
                    register,
                    row,
                    value: *value,
                });
            }
        }
    }
    let width = circuit.columns.len();
    // Each group owns one histogram and reuses its integer scratch across rows.
    // Bound the number of histograms even when a table is as tall as the trace.
    let table_len = circuit.table_len();
    let max_groups = (n.saturating_mul(width) / table_len.max(1)).max(1);
    let groups_wanted = (4 * rayon::current_num_threads().clamp(1, 16)).min(max_groups);
    let group_rows = n.div_ceil(groups_wanted);
    let groups: Vec<_> = (0..n.div_ceil(group_rows))
        .into_par_iter()
        .map(|group| {
            let first = group * group_rows;
            let height = group_rows.min(n - first);
            let mut fields = vec![Fp::ZERO; height * width];
            let mut counts = vec![0u64; table_len];
            let mut values = vec![0i128; width];
            for offset in 0..height {
                let row = first + offset;
                let state = &states[if per_row { row } else { row.min(steps) }];
                values.fill(0);
                eval_row(
                    circuit,
                    row,
                    public,
                    state,
                    &mut values,
                    &mut fields[offset * width..(offset + 1) * width],
                );
                let next = (check_transitions && row + 1 < n)
                    .then(|| states[(row + 1).min(states.len() - 1)].as_slice());
                check_row(
                    circuit,
                    row,
                    public,
                    &values,
                    row < steps,
                    next,
                    &mut counts,
                )?;
            }
            Ok((fields, counts))
        })
        .collect();
    // Consume errors in row order, as the scalar row loop does.
    let mut counts = vec![0u64; table_len];
    let mut row_groups = Vec::with_capacity(groups.len());
    for group in groups {
        let (fields, local) = group?;
        for (total, count) in counts.iter_mut().zip(local) {
            *total += count;
        }
        row_groups.push(fields);
    }

    let mut columns = vec![vec![Fp::ZERO; n]; width];
    const TILE: usize = 16;
    columns
        .par_chunks_mut(TILE)
        .enumerate()
        .for_each(|(tile, outputs)| {
            let first_column = tile * TILE;
            for (group, fields) in row_groups.iter().enumerate() {
                for (offset, row) in fields.chunks_exact(width).enumerate() {
                    for (column, &value) in outputs.iter_mut().zip(&row[first_column..]) {
                        column[group * group_rows + offset] = value;
                    }
                }
            }
            for (column, spec) in outputs.iter_mut().zip(&circuit.columns[first_column..]) {
                if matches!(spec.hint, Hint::Inverse(_)) {
                    for batch in column.chunks_mut(4096) {
                        invert_nonzero(batch);
                    }
                }
            }
        });
    Ok(MainTrace {
        columns,
        multiplicities: counts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grouped_trace_preserves_columns_counts_and_first_error() {
        use crate::circuit::{Builder, Column, Lin, Quad};
        let mut builder = Builder::new("grouped witness", 8);
        builder.set_range_bits(8);
        let mut circuit = builder.finish();
        let input = Lin::var(Var::Public(PUBLIC_ROW));
        for column in 0..19 {
            let value = Quad {
                lin: input.clone(),
                products: vec![],
            };
            let hint = if column == 16 {
                Hint::Inverse(value)
            } else {
                Hint::Limb {
                    value,
                    shift: 0,
                    bits: 4,
                }
            };
            circuit.columns.push(Column {
                label: column.to_string(),
                hint,
            });
        }
        circuit.lookups = vec![Lin::var(Var::Main(0)), Lin::var(Var::Main(18))];
        let public = public_columns(&circuit, 0, None, &[]).unwrap();
        let states = vec![vec![]];
        let trace = generate(&circuit, &public, 0, &states).unwrap();
        let mut counts = vec![0; 256];
        counts[..16].fill(32);
        assert_eq!(trace.multiplicities, counts);
        for (index, column) in trace.columns.iter().enumerate() {
            for (row, &cell) in column.iter().enumerate() {
                let value = if index == 16 {
                    Fp::new(row as u64).inverse().unwrap_or(Fp::ZERO)
                } else {
                    Fp::new((row % 16) as u64)
                };
                assert_eq!(cell, value);
            }
        }
        circuit.lookups.push(Lin {
            constant: 240,
            ..input
        });
        assert_eq!(
            generate(&circuit, &public, 0, &states).unwrap_err(),
            TraceError::LookupOutOfRange {
                row: 16,
                lookup: 2,
                value: 256
            }
        );
    }

    #[test]
    fn inverse_hint_columns_match_scalar_including_zeros() {
        for input in [
            vec![],
            vec![Fp::ZERO; 32],
            vec![Fp::ONE; 15],
            vec![Fp::TWO, Fp::ZERO, Fp::ONE, -Fp::TWO, Fp::TWO, -Fp::ONE],
        ] {
            let expected: Vec<_> = input
                .iter()
                .map(|v| v.inverse().unwrap_or(Fp::ZERO))
                .collect();
            let mut actual = input;
            invert_nonzero(&mut actual);
            assert_eq!(actual, expected);
        }
    }
}
