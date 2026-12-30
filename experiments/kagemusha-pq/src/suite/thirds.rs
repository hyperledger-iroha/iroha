//! Three degree-seven rows implement the pinned width-12 Poseidon2 permutation.
//! All 12 lanes cross each boundary through copy constraints. The first row
//! swaps Merkle inputs and performs the preamble and three full rounds. The
//! middle row completes the fourth round and all 22 partial rounds, then
//! applies seven of the next round's S-boxes. The last row applies the other
//! five, performs the linear mix and completes three more full rounds.
//!
//! Each row fits 53 wires. The split full round uses seven checkpointed
//! S-box inputs before the boundary and five checkpointed S-box outputs
//! after it. The linear mix therefore receives twelve degree-one inputs.

use std::sync::OnceLock;

use crate::F;
use plonky2::{
    field::{
        extension::Extendable,
        types::{Field, PrimeField64},
    },
    gates::{
        gate::Gate,
        poseidon2::{Poseidon2Gate, Poseidon2Params, formal_export},
        util::StridedConstraintConsumer,
    },
    hash::{hashing::PlonkyPermutation, poseidon2::Poseidon2Permutation},
    iop::{
        ext_target::ExtensionTarget,
        generator::{GeneratedValues, SimpleGenerator, WitnessGeneratorRef},
        target::{BoolTarget, Target},
        witness::{PartitionWitness, Witness, WitnessWrite},
    },
    plonk::{
        circuit_builder::CircuitBuilder,
        circuit_data::CommonCircuitData,
        vars::{EvaluationTargets, EvaluationVars, EvaluationVarsBase},
    },
    util::serialization::{Buffer, IoError, IoResult, Read, Write},
};

const WIDTH: usize = 12;
const SWAP: usize = 2 * WIDTH;
const FIRST_SBOXES: usize = 7;
pub(super) const WIRES: usize = 2 * WIDTH + 22 + FIRST_SBOXES;
const _: () = assert!(SWAP + 5 + 2 * WIDTH == WIRES);
const _: () = assert!(2 * WIDTH + (WIDTH - FIRST_SBOXES) + 2 * WIDTH == WIRES);

fn params() -> &'static Poseidon2Params<F, 2> {
    static PARAMS: OnceLock<Poseidon2Params<F, 2>> = OnceLock::new();
    PARAMS.get_or_init(|| Poseidon2Gate::<F, 2>::new().params().clone())
}

pub(super) fn permute<const D: usize>(
    inputs: Poseidon2Permutation<Target>,
    swap: BoolTarget,
    b: &mut CircuitBuilder<F, D>,
) -> Poseidon2Permutation<Target>
where
    F: Extendable<D>,
{
    let first = b.add_gate(PhaseGate::First, vec![]);
    let middle = b.add_gate(PhaseGate::Middle, vec![]);
    let last = b.add_gate(PhaseGate::Last, vec![]);
    b.connect(swap.target, Target::wire(first, SWAP));
    for (i, &input) in inputs.as_ref().iter().enumerate() {
        b.connect(input, Target::wire(first, i));
        b.connect(Target::wire(first, WIDTH + i), Target::wire(middle, i));
        b.connect(Target::wire(middle, WIDTH + i), Target::wire(last, i));
    }
    Poseidon2Permutation::new((0..WIDTH).map(|i| Target::wire(last, WIDTH + i)))
}

// One schedule for witness generation, native evaluation and the recursive
// verifier. Only the arithmetic operations and the checkpoint sinks differ.
trait Arithmetic<T: Copy> {
    fn add(&mut self, a: T, b: T) -> T;
    fn sub(&mut self, a: T, b: T) -> T;
    fn mul(&mut self, a: T, b: T) -> T;
    fn offset(&mut self, a: T, c: F) -> T;
    fn external(&mut self, state: &mut [T; WIDTH]);
    fn internal(&mut self, state: &mut [T; WIDTH], diag: &[F; WIDTH]);
    fn sbox(&mut self, x: T) -> T {
        let x2 = self.mul(x, x);
        let x4 = self.mul(x2, x2);
        let x3 = self.mul(x2, x);
        self.mul(x4, x3)
    }
}

struct Native;
impl<T: Field> Arithmetic<T> for Native {
    fn add(&mut self, a: T, b: T) -> T {
        a + b
    }
    fn sub(&mut self, a: T, b: T) -> T {
        a - b
    }
    fn mul(&mut self, a: T, b: T) -> T {
        a * b
    }
    fn offset(&mut self, a: T, c: F) -> T {
        a + T::from_canonical_u64(c.to_canonical_u64())
    }
    fn external(&mut self, state: &mut [T; WIDTH]) {
        formal_export::mds_light_base(state)
    }
    fn internal(&mut self, state: &mut [T; WIDTH], diag: &[F; WIDTH]) {
        *state = formal_export::internal_mix_base(
            state,
            &diag.map(|x| T::from_canonical_u64(x.to_canonical_u64())),
        );
    }
}

type Ext<const D: usize> = ExtensionTarget<D>;
impl<const D: usize> Arithmetic<Ext<D>> for CircuitBuilder<F, D>
where
    F: Extendable<D>,
{
    fn add(&mut self, a: Ext<D>, b: Ext<D>) -> Ext<D> {
        self.add_extension(a, b)
    }
    fn sub(&mut self, a: Ext<D>, b: Ext<D>) -> Ext<D> {
        self.sub_extension(a, b)
    }
    fn mul(&mut self, a: Ext<D>, b: Ext<D>) -> Ext<D> {
        self.mul_extension(a, b)
    }
    fn offset(&mut self, a: Ext<D>, c: F) -> Ext<D> {
        self.add_const_extension(a, c)
    }
    fn external(&mut self, state: &mut [Ext<D>; WIDTH]) {
        // On each four-lane block, y_i = sum(x) + x_i + 2*x_(i+1).
        for block in state.as_chunks_mut::<4>().0 {
            let x = *block;
            let sum = self.add_many_extension(x);
            for (i, v) in block.iter_mut().enumerate() {
                let base = self.add_extension(sum, x[i]);
                *v = self.mul_const_add_extension(F::TWO, x[(i + 1) % 4], base);
            }
        }
        for i in 0..4 {
            let sum = self.add_many_extension([state[i], state[i + 4], state[i + 8]]);
            for j in [i, i + 4, i + 8] {
                state[j] = self.add_extension(state[j], sum);
            }
        }
    }
    fn internal(&mut self, state: &mut [Ext<D>; WIDTH], diag: &[F; WIDTH]) {
        let sum = self.add_many_extension(*state);
        for (x, &c) in state.iter_mut().zip(diag) {
            *x = self.mul_const_add_extension(c, *x, sum);
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub(super) enum PhaseGate {
    First = 0,
    Middle = 1,
    Last = 2,
}

impl PhaseGate {
    fn read(src: &mut Buffer<'_>) -> IoResult<Self> {
        match src.read_u8()? {
            0 => Ok(Self::First),
            1 => Ok(Self::Middle),
            2 => Ok(Self::Last),
            _ => Err(IoError),
        }
    }

    // Each callback records an expected wire value or enforces it and
    // returns the claimed value so that the next round starts at degree one.
    fn trace<T: Copy, A: Arithmetic<T>>(
        self,
        ops: &mut A,
        mut state: [T; WIDTH],
        swap: Option<T>,
        mut checkpoint: impl FnMut(&mut A, usize, T) -> T,
        mut require_zero: impl FnMut(T),
    ) {
        let p = params();
        let mut next = SWAP;
        if let Some(bit) = swap {
            // No generator or external gadget gets to choose the path order.
            let square = ops.mul(bit, bit);
            require_zero(ops.sub(square, bit));
            next += 1;
            for i in 0..4 {
                let gap = ops.sub(state[i + 4], state[i]);
                let product = ops.mul(bit, gap);
                let delta = checkpoint(ops, next, product);
                next += 1;
                state[i] = ops.add(state[i], delta);
                state[i + 4] = ops.sub(state[i + 4], delta);
            }
            ops.external(&mut state);
        }
        let mut save = |ops: &mut A, x| {
            let result = checkpoint(ops, next, x);
            next += 1;
            result
        };
        let full_round = |ops: &mut A,
                          state: &mut [T; WIDTH],
                          round: &[F; WIDTH],
                          first: bool,
                          save: &mut dyn FnMut(&mut A, T) -> T| {
            for (x, &c) in state.iter_mut().zip(round) {
                let input = ops.offset(*x, c);
                let wire = if first { input } else { save(ops, input) };
                *x = ops.sbox(wire);
            }
            ops.external(state);
        };
        match self {
            Self::First => {
                for (i, round) in p.ext_init[..3].iter().enumerate() {
                    full_round(ops, &mut state, round, i == 0, &mut save);
                }
            }
            Self::Middle => {
                full_round(ops, &mut state, &p.ext_init[3], true, &mut save);
                for &c in &p.int_rc {
                    let input = ops.offset(state[0], c);
                    let wire = save(ops, input);
                    state[0] = ops.sbox(wire);
                    ops.internal(&mut state, &p.diag);
                }
                // Route the first seven nonlinear outputs together with
                // the five untouched lanes. The linear layer still waits.
                for (x, &c) in state[..FIRST_SBOXES].iter_mut().zip(&p.ext_term[0]) {
                    let input = ops.offset(*x, c);
                    let wire = save(ops, input);
                    *x = ops.sbox(wire);
                }
            }
            Self::Last => {
                for (x, &c) in state[FIRST_SBOXES..]
                    .iter_mut()
                    .zip(&p.ext_term[0][FIRST_SBOXES..])
                {
                    let input = ops.offset(*x, c);
                    let output = ops.sbox(input);
                    *x = save(ops, output);
                }
                ops.external(&mut state);
                for (i, round) in p.ext_term[1..].iter().enumerate() {
                    full_round(ops, &mut state, round, i == 0, &mut save);
                }
            }
        }
        debug_assert_eq!(next, WIRES);
        for (i, x) in state.into_iter().enumerate() {
            checkpoint(ops, WIDTH + i, x);
        }
    }

    fn evaluate<T: Copy, A: Arithmetic<T>>(
        self,
        ops: &mut A,
        local: &(impl std::ops::Index<usize, Output = T> + ?Sized),
        mut emit: impl FnMut(T),
    ) {
        let mut bit_check = None;
        self.trace(
            ops,
            std::array::from_fn(|i| local[i]),
            (self == Self::First).then(|| local[SWAP]),
            |a, i, x| {
                emit(a.sub(x, local[i]));
                local[i]
            },
            |x| bit_check = Some(x),
        );
        if let Some(check) = bit_check {
            emit(check);
        }
    }
    fn generate(self, row: &mut [F; WIRES]) {
        let inputs = std::array::from_fn(|i| row[i]);
        self.trace(
            &mut Native,
            inputs,
            (self == Self::First).then(|| row[SWAP]),
            |_, i, x| {
                row[i] = x;
                x
            },
            |_| {},
        );
    }
}

impl<const D: usize> Gate<F, D> for PhaseGate
where
    F: Extendable<D>,
{
    fn id(&self) -> String {
        format!("WalletPoseidon2Thirds53({self:?})")
    }
    fn serialize(&self, dst: &mut Vec<u8>, _: &CommonCircuitData<F, D>) -> IoResult<()> {
        dst.write_u8(*self as u8)
    }
    fn deserialize(src: &mut Buffer<'_>, _: &CommonCircuitData<F, D>) -> IoResult<Self> {
        Self::read(src)
    }
    fn num_wires(&self) -> usize {
        WIRES
    }
    fn num_constants(&self) -> usize {
        0
    }
    fn num_constraints(&self) -> usize {
        WIRES - WIDTH
    }
    fn degree(&self) -> usize {
        7
    }
    fn eval_unfiltered(&self, vars: EvaluationVars<F, D>) -> Vec<<F as Extendable<D>>::Extension> {
        let mut out = Vec::with_capacity(WIRES - WIDTH);
        self.evaluate(&mut Native, vars.local_wires, |x| out.push(x));
        out
    }
    fn eval_unfiltered_base_one(
        &self,
        vars: EvaluationVarsBase<F>,
        mut out: StridedConstraintConsumer<F>,
    ) {
        self.evaluate(&mut Native, &vars.local_wires, |x| out.one(x))
    }
    fn eval_unfiltered_circuit(
        &self,
        b: &mut CircuitBuilder<F, D>,
        vars: EvaluationTargets<D>,
    ) -> Vec<Ext<D>> {
        let mut out = Vec::with_capacity(WIRES - WIDTH);
        self.evaluate(b, vars.local_wires, |x| out.push(x));
        out
    }
    fn generators(&self, row: usize, _: &[F]) -> Vec<WitnessGeneratorRef<F, D>> {
        let g = Fill { row, gate: *self };
        vec![WitnessGeneratorRef::new(
            <Fill as SimpleGenerator<F, D>>::adapter(g),
        )]
    }
}

#[derive(Debug)]
struct Fill {
    row: usize,
    gate: PhaseGate,
}
impl<const D: usize> SimpleGenerator<F, D> for Fill
where
    F: Extendable<D>,
{
    fn id(&self) -> String {
        format!("WalletPoseidon2FillThirds53({:?})", self.gate)
    }
    fn dependencies(&self) -> Vec<Target> {
        let mut inputs: Vec<_> = (0..WIDTH).map(|i| Target::wire(self.row, i)).collect();
        if self.gate == PhaseGate::First {
            inputs.push(Target::wire(self.row, SWAP));
        }
        inputs
    }
    fn run_once(
        &self,
        pw: &PartitionWitness<F>,
        out: &mut GeneratedValues<F>,
    ) -> anyhow::Result<()> {
        let mut row = [F::ZERO; WIRES];
        for (i, x) in row[..WIDTH].iter_mut().enumerate() {
            *x = pw.get_target(Target::wire(self.row, i));
        }
        if self.gate == PhaseGate::First {
            row[SWAP] = pw.get_target(Target::wire(self.row, SWAP));
        }
        self.gate.generate(&mut row);
        for (i, &v) in row.iter().enumerate().skip(WIDTH) {
            if self.gate != PhaseGate::First || i != SWAP {
                out.set_target(Target::wire(self.row, i), v)?;
            }
        }
        Ok(())
    }
    fn serialize(&self, dst: &mut Vec<u8>, _: &CommonCircuitData<F, D>) -> IoResult<()> {
        dst.write_usize(self.row)?;
        dst.write_u8(self.gate as u8)
    }
    fn deserialize(src: &mut Buffer<'_>, _: &CommonCircuitData<F, D>) -> IoResult<Self> {
        Ok(Self {
            row: src.read_usize()?,
            gate: PhaseGate::read(src)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use plonky2::gates::gate_testing::{test_eval_fns, test_low_degree};

    use super::*;
    use crate::suite::Config;

    fn valid(gate: PhaseGate, row: &[F; WIRES]) -> bool {
        let mut checks = Vec::new();
        gate.evaluate(&mut Native, row, |y| checks.push(y));
        assert_eq!(
            checks.len(),
            <PhaseGate as Gate<F, 2>>::num_constraints(&gate)
        );
        checks.iter().all(|&y| y == F::ZERO)
    }

    #[test]
    fn all_rows_agree_with_the_full_native_permutation() {
        // Cover all lanes and boundary values as well as all-zero input.
        for k in 0..=WIDTH + 1 {
            let input = std::array::from_fn::<_, WIDTH, _>(|i| {
                if k == i {
                    F::NEG_ONE
                } else if k == WIDTH {
                    F::ZERO
                } else {
                    F::from_canonical_usize(17 * i + k + 1)
                }
            });
            for swap in [false, true] {
                let mut expected = input;
                if swap {
                    for i in 0..4 {
                        expected.swap(i, i + 4);
                    }
                }
                let mut reference = Poseidon2Permutation::<F>::new(expected);
                reference.permute();
                let mut first = [F::ZERO; WIRES];
                first[..WIDTH].copy_from_slice(&input);
                first[SWAP] = F::from_bool(swap);
                PhaseGate::First.generate(&mut first);
                let mut middle = [F::ZERO; WIRES];
                middle[..WIDTH].copy_from_slice(&first[WIDTH..2 * WIDTH]);
                PhaseGate::Middle.generate(&mut middle);
                assert!(valid(PhaseGate::Middle, &middle));
                let mut last = [F::ZERO; WIRES];
                last[..WIDTH].copy_from_slice(&middle[WIDTH..2 * WIDTH]);
                PhaseGate::Last.generate(&mut last);
                assert!(valid(PhaseGate::First, &first));
                assert!(valid(PhaseGate::Last, &last));
                assert_eq!(&last[WIDTH..2 * WIDTH], reference.as_ref());
            }
        }
    }

    #[test]
    fn all_rows_constrain_each_wire_and_reject_non_boolean_swaps() {
        for gate in [PhaseGate::First, PhaseGate::Middle, PhaseGate::Last] {
            let mut row = std::array::from_fn(|i| F::from_canonical_usize(i + 1));
            if gate == PhaseGate::First {
                row[SWAP] = F::TWO;
                gate.generate(&mut row);
                assert!(!valid(gate, &row));
                row[SWAP] = F::ZERO;
            }
            gate.generate(&mut row);
            assert!(valid(gate, &row));
            for i in 0..WIRES {
                let mut altered = row;
                altered[i] += F::ONE;
                assert!(!valid(gate, &altered), "gate={gate:?} wire={i}");
            }
        }
    }

    #[test]
    fn all_rows_have_the_declared_degree_and_match_recursive_evaluation() -> anyhow::Result<()> {
        for gate in [PhaseGate::First, PhaseGate::Middle, PhaseGate::Last] {
            test_low_degree::<F, _, 2>(gate);
            test_eval_fns::<F, Config, _, 2>(gate)?;
        }
        Ok(())
    }
}
