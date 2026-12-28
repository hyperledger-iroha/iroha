//! Two-input P128Pow5T3 for the Axiom IPA smoke circuits and benchmark.
//!
//! The primitive owns the domain, schedule, constants and native reference.
//! The constraint system and all cells belong to the workspace Halo2 backend.

use halo2_poseidon::{ConstantLength, Domain, Hash, Mds, P128Pow5T3, Spec};
use halo2_proofs::{
    circuit::{Cell, Region, Value},
    halo2curves::pasta::Fp,
    plonk::{Advice, Column, ConstraintSystem, Error, Expression, Fixed, Selector},
    poly::Rotation,
};

pub(crate) type Word = (Cell, Value<Fp>);

pub(crate) fn hash(left: Fp, right: Fp) -> Fp {
    Hash::<Fp, P128Pow5T3, ConstantLength<2>, 3, 2>::init().hash([left, right])
}

fn capacity() -> Fp {
    <ConstantLength<2> as Domain<Fp, 2>>::initial_capacity_element()
}

#[derive(Clone, Debug)]
pub struct Config {
    state: [Column<Advice>; 3],
    constants: [Column<Fixed>; 3],
    start: Selector,
    full: Selector,
    partial: Selector,
    round_constants: Vec<[Fp; 3]>,
    mds: Mds<Fp, 3>,
}

impl Config {
    pub(crate) fn configure(meta: &mut ConstraintSystem<Fp>) -> Self {
        let state = std::array::from_fn(|_| {
            let column = meta.advice_column();
            meta.enable_equality(column);
            column
        });
        let constants = std::array::from_fn(|_| meta.fixed_column());
        let start = meta.selector();
        let full = meta.selector();
        let partial = meta.selector();
        let (round_constants, mds, _) = <P128Pow5T3 as Spec<Fp, 3, 2>>::constants();

        meta.create_gate("two-word Poseidon domain", |meta| {
            let q = meta.query_selector(start);
            let last = meta.query_advice(state[2], Rotation::cur());
            [q * (last - Expression::Constant(capacity()))]
        });
        for (name, selector, all) in [
            ("Poseidon full round", full, true),
            ("Poseidon partial round", partial, false),
        ] {
            meta.create_gate(name, |meta| {
                let q = meta.query_selector(selector);
                let words: [_; 3] = std::array::from_fn(|i| {
                    let x = meta.query_advice(state[i], Rotation::cur())
                        + meta.query_fixed(constants[i], Rotation::cur());
                    if all || i == 0 {
                        let square = x.clone() * x.clone();
                        square.clone() * square * x
                    } else {
                        x
                    }
                });
                state
                    .iter()
                    .zip(mds)
                    .map(|(&column, row)| {
                        let expected = words
                            .iter()
                            .zip(row)
                            .fold(Expression::Constant(Fp::zero()), |sum, (word, c)| {
                                sum + word.clone() * c
                            });
                        let next = meta.query_advice(column, Rotation::next());
                        q.clone() * (next - expected)
                    })
                    .collect::<Vec<_>>()
            });
        }
        Self {
            state,
            constants,
            start,
            full,
            partial,
            round_constants,
            mds,
        }
    }

    /// Assign one permutation at the next free row. Axiom uses absolute row offsets.
    pub(crate) fn hash(
        &self,
        region: &mut Region<'_, Fp>,
        offset: &mut usize,
        inputs: [Word; 2],
    ) -> Result<Word, Error> {
        self.start.enable(region, *offset)?;
        let mut values = [inputs[0].1, inputs[1].1, Value::known(capacity())];
        let mut cells: [_; 3] = std::array::from_fn(|i| {
            region
                .assign_advice(self.state[i], *offset, values[i])
                .cell()
        });
        for (input, assigned) in inputs.iter().zip(cells) {
            region.constrain_equal(input.0, assigned);
        }
        let first = <P128Pow5T3 as Spec<Fp, 3, 2>>::full_rounds() / 2;
        let partial = first..first + <P128Pow5T3 as Spec<Fp, 3, 2>>::partial_rounds();
        for (round, constants) in self.round_constants.iter().enumerate() {
            let all = !partial.contains(&round);
            let selector = if all { self.full } else { self.partial };
            selector.enable(region, *offset)?;
            for (i, &constant) in constants.iter().enumerate() {
                region.assign_fixed(self.constants[i], *offset, constant);
                values[i] = values[i].map(|value| {
                    let x = value + constant;
                    if all || i == 0 {
                        <P128Pow5T3 as Spec<Fp, 3, 2>>::sbox(x)
                    } else {
                        x
                    }
                });
            }
            values = self.mds.map(|row| {
                values
                    .iter()
                    .zip(row)
                    .fold(Value::known(Fp::zero()), |sum, (value, c)| {
                        sum + value.map(|x| x * c)
                    })
            });
            *offset += 1;
            cells = std::array::from_fn(|i| {
                region
                    .assign_advice(self.state[i], *offset, values[i])
                    .cell()
            });
        }
        *offset += 1;
        Ok((cells[0], values[0]))
    }
}
