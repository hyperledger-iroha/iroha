//! SHA-384 bit operations and 32-bit addition for the recursive source check.
//! Each sigma row shares repeated input bits and emits two exact partial sums.
//! Limb inputs come from constrained sigma, word and carry outputs or constants.

use crate::F;
use plonky2::{
    field::{
        extension::Extendable,
        types::{Field, PrimeField64},
    },
    gates::{gate::Gate, util::StridedConstraintConsumer},
    iop::{
        ext_target::ExtensionTarget,
        generator::{GeneratedValues, SimpleGenerator, WitnessGeneratorRef},
        target::Target,
        witness::{PartitionWitness, Witness, WitnessWrite},
    },
    plonk::{
        circuit_builder::CircuitBuilder,
        circuit_data::CommonCircuitData,
        vars::{EvaluationTargets, EvaluationVars, EvaluationVarsBase},
    },
    util::serialization::{Buffer, IoError, IoResult, Read, Write},
};
use std::ops::Index;

type X = ExtensionTarget<2>;
type E = <F as Extendable<2>>::Extension;
const RADIX: u64 = 1 << LimbGate::BITS;

/// The two constants are the function (expand, choose, majority) and the phase.
/// Inputs are Boolean, including any unused zero wires. Outputs 47 and 48
/// are sums of contributions at their actual positions in each 32-bit limb.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct SigmaGate;

/// The six partials, three words and incoming carry use wires 0..10.
/// Outputs are bits 10..42, packed word 42, carry 43 and carry bits 44..47.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct LimbGate;

impl LimbGate {
    pub(super) const BITS: usize = 32;
    pub(super) const START: usize = 10;
    pub(super) const WORD: usize = Self::START + Self::BITS;
    pub(super) const CARRY: usize = Self::WORD + 1;
    const CARRY_BITS: usize = Self::CARRY + 1;
    const WIRES: usize = Self::CARRY_BITS + 3;
}

const GROUP: usize = 11;
const INPUTS: usize = 47;
const ZERO: usize = 192;
#[derive(Clone, Copy)]
struct Schedule {
    len: usize,
    bit: [usize; GROUP],
    index: [[usize; 6]; GROUP],
    // A bit of x, y, z or zero for each of the two rows using this schedule.
    inputs: [[usize; 2]; INPUTS],
}

// For each output bit, encode the six SHA operands as bit indices in
// [x, y, z]. A logical shift beyond the word returns the zero sentinel.
const fn operands(mode: usize, i: usize) -> [usize; 6] {
    match mode {
        0 => [
            (i + 1) % 64,
            (i + 8) % 64,
            if i + 7 < 64 { i + 7 } else { ZERO },
            64 + (i + 19) % 64,
            64 + (i + 61) % 64,
            if i + 6 < 64 { 64 + i + 6 } else { ZERO },
        ],
        1 => [
            (i + 14) % 64,
            (i + 18) % 64,
            (i + 41) % 64,
            i,
            64 + i,
            128 + i,
        ],
        _ => [
            (i + 28) % 64,
            (i + 34) % 64,
            (i + 39) % 64,
            i,
            64 + i,
            128 + i,
        ],
    }
}

// One representative of each pair {i,i+32} modulo 64. Ordering is
// chosen only to maximize repeated operands within each group of 11/11/10.
// Odd strides 23 and 25 permute all positions modulo 32.
const EXPAND: [usize; 32] = [
    2, 30, 16, 23, 24, 1, 11, 3, 12, 10, 4, 21, 29, 0, 9, 28, 31, 15, 7, 22, 8, 6, 18, 5, 14, 17,
    19, 25, 27, 20, 26, 13,
];

const fn schedule(mode: usize, phase: usize) -> Schedule {
    let mut result = Schedule {
        len: if phase == 2 { 10 } else { 11 },
        bit: [0; GROUP],
        index: [[0; 6]; GROUP],
        inputs: [[ZERO; 2]; INPUTS],
    };
    let mut used = 0;
    let mut j = 0;
    while j < result.len {
        let t = phase * GROUP + j;
        let i = match mode {
            0 => EXPAND[t],
            1 => (23 * t) % 64,
            _ => (25 * t) % 64,
        };
        result.bit[j] = i;
        let a = operands(mode, i);
        let b = operands(mode, i ^ 32);
        let mut k = 0;
        while k < 6 {
            // Share only if both rows agree, including zero-fill on shifts.
            let mut slot = 0;
            while slot < used && (result.inputs[slot][0] != a[k] || result.inputs[slot][1] != b[k])
            {
                slot += 1;
            }
            if slot == used {
                assert!(used < INPUTS);
                result.inputs[slot] = [a[k], b[k]];
                used += 1;
            }
            result.index[j][k] = slot;
            k += 1;
        }
        j += 1;
    }
    result
}

const fn phases(mode: usize) -> [Schedule; 3] {
    [schedule(mode, 0), schedule(mode, 1), schedule(mode, 2)]
}

static SCHEDULES: [[Schedule; 3]; 3] = [phases(0), phases(1), phases(2)];

impl SigmaGate {
    pub(super) const OUT: usize = INPUTS;

    pub(super) fn sources(mode: usize, phase: usize, half: usize) -> [usize; INPUTS] {
        SCHEDULES[mode][phase].inputs.map(|pair| pair[half])
    }
}

// Keep the evaluation order identical in the base, extension and circuit.
trait Ops<T: Copy> {
    fn add(&mut self, a: T, b: T) -> T;
    fn sub(&mut self, a: T, b: T) -> T;
    fn mul(&mut self, a: T, b: T) -> T;
    fn mac(&mut self, k: F, a: T, b: T, c: T) -> T;
    fn shift_add(&mut self, bits: usize, hi: T, lo: T) -> T;
    fn boolean(&mut self, x: T) -> T;
}

struct Native;
impl<T: Field> Ops<T> for Native {
    fn add(&mut self, a: T, b: T) -> T {
        a + b
    }
    fn sub(&mut self, a: T, b: T) -> T {
        a - b
    }
    fn mul(&mut self, a: T, b: T) -> T {
        a * b
    }
    fn mac(&mut self, k: F, a: T, b: T, c: T) -> T {
        T::from_canonical_u64(k.to_canonical_u64()) * a * b + c
    }
    fn shift_add(&mut self, bits: usize, hi: T, lo: T) -> T {
        T::from_canonical_u64(1 << bits) * hi + lo
    }
    fn boolean(&mut self, x: T) -> T {
        x * x - x
    }
}

impl Ops<X> for CircuitBuilder<F, 2> {
    fn add(&mut self, a: X, b: X) -> X {
        self.add_extension(a, b)
    }
    fn sub(&mut self, a: X, b: X) -> X {
        self.sub_extension(a, b)
    }
    fn mul(&mut self, a: X, b: X) -> X {
        self.mul_extension(a, b)
    }
    fn mac(&mut self, k: F, a: X, b: X, c: X) -> X {
        self.arithmetic_extension(k, F::ONE, a, b, c)
    }
    fn shift_add(&mut self, bits: usize, hi: X, lo: X) -> X {
        self.mul_const_add_extension(F::from_canonical_u64(1 << bits), hi, lo)
    }
    fn boolean(&mut self, x: X) -> X {
        self.mul_sub_extension(x, x, x)
    }
}

fn xor<T: Copy>(ops: &mut impl Ops<T>, a: T, b: T) -> T {
    let sum = ops.add(a, b);
    ops.mac(-F::TWO, a, b, sum)
}

fn partials<T: Copy>(
    ops: &mut impl Ops<T>,
    w: &(impl Index<usize, Output = T> + ?Sized),
    mode: usize,
    phase: usize,
) -> [T; 2] {
    let schedule = &SCHEDULES[mode][phase];
    let mut sums = [ops.sub(w[0], w[0]); 2];
    for (&bit, &indices) in schedule.bit[..schedule.len].iter().zip(&schedule.index) {
        let [p, q, r, a, b, c] = indices.map(|k| w[k]);
        let pq = xor(ops, p, q);
        let first = xor(ops, pq, r);
        let second = match mode {
            0 => {
                let ab = xor(ops, a, b);
                xor(ops, ab, c)
            }
            1 => {
                let bc = ops.sub(b, c);
                ops.mac(F::ONE, a, bc, c)
            }
            _ => {
                let ab = xor(ops, a, b);
                let both = ops.mul(a, b);
                ops.mac(F::ONE, ab, c, both)
            }
        };
        let total = ops.add(first, second);
        let limb = bit / 32;
        sums[limb] = ops.shift_add(bit % 32, total, sums[limb]);
    }
    sums
}

// Exactly 0, 1 or 2. Use all three values for both selectors.
fn ternary<T: Copy>(ops: &mut impl Ops<T>, x: T) -> T {
    let y = ops.boolean(x);
    let xy = ops.mul(x, y);
    let twice = ops.add(y, y);
    ops.sub(xy, twice)
}

// Twice the interpolation at x avoids division in both field implementations.
fn twice<T: Copy>(ops: &mut impl Ops<T>, x: T, [a, b, c]: [T; 3]) -> T {
    let first = ops.sub(b, a);
    let next = ops.sub(c, b);
    let second = ops.sub(next, first);
    let linear = ops.mac(F::ONE, x, first, a);
    let double = ops.add(linear, linear);
    let quadratic = ops.boolean(x);
    ops.mac(F::ONE, quadratic, second, double)
}

fn sigma<T: Copy>(
    ops: &mut impl Ops<T>,
    w: &(impl Index<usize, Output = T> + ?Sized),
    [mode, phase]: [T; 2],
) -> [T; 2] {
    // The two quadratic interpolations add four to the cubic bit degree.
    // The result is scaled by four, as are the two claimed outputs.
    let rows: [[T; 2]; 3] = std::array::from_fn(|m| {
        let p: [[T; 2]; 3] = std::array::from_fn(|j| partials(ops, w, m, j));
        std::array::from_fn(|limb| twice(ops, phase, p.map(|pair| pair[limb])))
    });
    std::array::from_fn(|limb| twice(ops, mode, rows.map(|pair| pair[limb])))
}

fn limb_sum<T: Copy>(
    ops: &mut impl Ops<T>,
    w: &(impl Index<usize, Output = T> + ?Sized),
    [addend, subtract]: [T; 2],
) -> T {
    // The six partials cover disjoint positions and total at most
    // 2*(RADIX−1). Adding three limbs, a constant and carry-in 7
    // gives at most 6*RADIX+1. Subtraction uses (RADIX−1) − w[8].
    let total = (0..LimbGate::START).fold(addend, |v, i| ops.add(v, w[i]));
    ops.mac(-F::TWO, subtract, w[8], total)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
enum Kind {
    Sigma,
    Limb,
}

impl Kind {
    fn inputs(self) -> usize {
        match self {
            Self::Sigma => INPUTS,
            Self::Limb => LimbGate::START,
        }
    }
    fn wires(self) -> usize {
        match self {
            Self::Sigma => 49,
            Self::Limb => LimbGate::WIRES,
        }
    }
    fn constraints(self) -> usize {
        match self {
            Self::Sigma => INPUTS + 4,
            // Word and carry bits, subtraction flag and three equalities.
            Self::Limb => LimbGate::BITS + 3 + 1 + 3,
        }
    }
    fn degree(self) -> usize {
        match self {
            Self::Sigma => 7,
            Self::Limb => 2,
        }
    }
    fn evaluate<T: Copy>(
        self,
        ops: &mut impl Ops<T>,
        w: &(impl Index<usize, Output = T> + ?Sized),
        constants: [T; 2],
        mut emit: impl FnMut(T),
    ) {
        let [a, b] = constants;
        match self {
            Self::Sigma => {
                for j in 0..INPUTS {
                    emit(ops.boolean(w[j]));
                }
                emit(ternary(ops, a));
                emit(ternary(ops, b));
                for (limb, value) in sigma(ops, w, constants).into_iter().enumerate() {
                    let claimed = w[SigmaGate::OUT + limb];
                    let twice = ops.add(claimed, claimed);
                    let four = ops.add(twice, twice);
                    emit(ops.sub(value, four));
                }
            }
            Self::Limb => {
                for j in
                    (LimbGate::START..LimbGate::WORD).chain(LimbGate::CARRY_BITS..LimbGate::WIRES)
                {
                    emit(ops.boolean(w[j]));
                }
                emit(ops.boolean(b));
                let word = (LimbGate::START..LimbGate::WORD - 1)
                    .rev()
                    .fold(w[LimbGate::WORD - 1], |v, i| ops.shift_add(1, v, w[i]));
                emit(ops.sub(word, w[LimbGate::WORD]));
                let k = LimbGate::CARRY_BITS;
                let carry = ops.shift_add(1, w[k + 2], w[k + 1]);
                let carry = ops.shift_add(1, carry, w[k]);
                emit(ops.sub(carry, w[LimbGate::CARRY]));
                let expected = limb_sum(ops, w, constants);
                let packed = ops.shift_add(LimbGate::BITS, w[LimbGate::CARRY], w[LimbGate::WORD]);
                emit(ops.sub(expected, packed));
            }
        }
    }
    fn fill(self, w: &mut [F; 49], constants: [F; 2]) -> anyhow::Result<()> {
        match self {
            Self::Sigma => {
                let [mode, phase] = constants.map(|x| x.to_canonical_u64());
                anyhow::ensure!(mode < 3 && phase < 3, "invalid SHA mode or phase");
                let pair = partials(&mut Native, w, mode as usize, phase as usize);
                w[SigmaGate::OUT..].copy_from_slice(&pair);
            }
            Self::Limb => {
                let value = limb_sum(&mut Native, w, constants).to_canonical_u64();
                anyhow::ensure!(value < 8 * RADIX, "SHA limb carry out of range");
                for i in 0..LimbGate::BITS {
                    w[LimbGate::START + i] = F::from_bool((value >> i) & 1 == 1);
                }
                w[LimbGate::WORD] = F::from_canonical_u64(value % RADIX);
                w[LimbGate::CARRY] = F::from_canonical_u64(value >> LimbGate::BITS);
                for i in 0..3 {
                    w[LimbGate::CARRY_BITS + i] =
                        F::from_bool((value >> (LimbGate::BITS + i)) & 1 == 1);
                }
            }
        }
        Ok(())
    }
}

#[derive(Debug)]
struct Fill {
    row: usize,
    kind: Kind,
    constants: [F; 2],
}

impl SimpleGenerator<F, 2> for Fill {
    fn id(&self) -> String {
        "RouteShaFill".to_owned()
    }
    fn dependencies(&self) -> Vec<Target> {
        (0..self.kind.inputs())
            .map(|i| Target::wire(self.row, i))
            .collect()
    }
    fn run_once(
        &self,
        pw: &PartitionWitness<F>,
        out: &mut GeneratedValues<F>,
    ) -> anyhow::Result<()> {
        let mut w = [F::ZERO; 49];
        let n = self.kind.inputs();
        for (i, x) in w.iter_mut().enumerate().take(n) {
            *x = pw.get_target(Target::wire(self.row, i));
        }
        self.kind.fill(&mut w, self.constants)?;
        for (i, &x) in w.iter().enumerate().take(self.kind.wires()).skip(n) {
            out.set_target(Target::wire(self.row, i), x)?;
        }
        Ok(())
    }
    fn serialize(&self, dst: &mut Vec<u8>, _: &CommonCircuitData<F, 2>) -> IoResult<()> {
        dst.write_usize(self.row)?;
        dst.write_u8(self.kind as u8)?;
        dst.write_field(self.constants[0])?;
        dst.write_field(self.constants[1])
    }
    fn deserialize(src: &mut Buffer<'_>, _: &CommonCircuitData<F, 2>) -> IoResult<Self> {
        let row = src.read_usize()?;
        let kind = match src.read_u8()? {
            0 => Kind::Sigma,
            1 => Kind::Limb,
            _ => return Err(IoError),
        };
        let constants = [src.read_field()?, src.read_field()?];
        Ok(Self {
            row,
            kind,
            constants,
        })
    }
}

macro_rules! impl_gate {
    ($gate:ident,$kind:ident) => {
        impl Gate<F, 2> for $gate {
            fn id(&self) -> String {
                concat!("RouteSha", stringify!($gate)).to_owned()
            }
            fn serialize(&self, _: &mut Vec<u8>, _: &CommonCircuitData<F, 2>) -> IoResult<()> {
                Ok(())
            }
            fn deserialize(_: &mut Buffer<'_>, _: &CommonCircuitData<F, 2>) -> IoResult<Self> {
                Ok(Self)
            }
            fn num_constants(&self) -> usize {
                2
            }
            fn num_wires(&self) -> usize {
                Kind::$kind.wires()
            }
            fn num_constraints(&self) -> usize {
                Kind::$kind.constraints()
            }
            fn degree(&self) -> usize {
                Kind::$kind.degree()
            }
            fn eval_unfiltered(&self, vars: EvaluationVars<F, 2>) -> Vec<E> {
                let mut v = Vec::with_capacity(self.num_constraints());
                let c = [vars.local_constants[0], vars.local_constants[1]];
                Kind::$kind.evaluate(&mut Native, vars.local_wires, c, |x| v.push(x));
                v
            }
            fn eval_unfiltered_base_one(
                &self,
                vars: EvaluationVarsBase<F>,
                mut out: StridedConstraintConsumer<F>,
            ) {
                let c = [vars.local_constants[0], vars.local_constants[1]];
                Kind::$kind.evaluate(&mut Native, &vars.local_wires, c, |x| out.one(x));
            }
            fn eval_unfiltered_circuit(
                &self,
                b: &mut CircuitBuilder<F, 2>,
                vars: EvaluationTargets<2>,
            ) -> Vec<X> {
                let mut v = Vec::with_capacity(self.num_constraints());
                let c = [vars.local_constants[0], vars.local_constants[1]];
                Kind::$kind.evaluate(b, vars.local_wires, c, |x| v.push(x));
                v
            }
            fn generators(&self, row: usize, c: &[F]) -> Vec<WitnessGeneratorRef<F, 2>> {
                let g = Fill {
                    row,
                    kind: Kind::$kind,
                    constants: [c[0], c[1]],
                };
                vec![WitnessGeneratorRef::new(g.adapter())]
            }
        }
    };
}
impl_gate!(SigmaGate, Sigma);
impl_gate!(LimbGate, Limb);

#[cfg(test)]
mod tests {
    use super::*;
    use plonky2::gates::gate_testing::test_low_degree;

    fn valid(kind: Kind, w: &[F; 49], c: [F; 2]) -> bool {
        let mut checks = Vec::new();
        kind.evaluate(&mut Native, w, c, |x| checks.push(x));
        assert_eq!(checks.len(), kind.constraints());
        checks.iter().all(|&x| x == F::ZERO)
    }

    #[test]
    fn sigma_truth_tables_for_every_packed_position() -> anyhow::Result<()> {
        for (mode, phases) in SCHEDULES.iter().enumerate() {
            for (phase, p) in phases.iter().enumerate() {
                let c = [mode, phase].map(F::from_canonical_usize);
                for slots in p.index.iter().take(p.len) {
                    for pattern in 0..64 {
                        let mut row = [F::ZERO; 49];
                        for (k, &slot) in slots.iter().enumerate() {
                            row[slot] = F::from_bool(pattern >> k & 1 == 1);
                        }
                        let mut expected = [0u64; 2];
                        for (&bit, &entry) in p.bit.iter().take(p.len).zip(&p.index) {
                            let [x, y, z, a, b, d] = entry.map(|slot| row[slot].to_canonical_u64());
                            let first = x ^ y ^ z;
                            let second = match mode {
                                0 => a ^ b ^ d,
                                1 => {
                                    if a == 1 {
                                        b
                                    } else {
                                        d
                                    }
                                }
                                _ => u64::from(a + b + d >= 2),
                            };
                            expected[bit / 32] += (first + second) << (bit % 32);
                        }
                        Kind::Sigma.fill(&mut row, c)?;
                        assert_eq!(row[47..], expected.map(F::from_canonical_u64));
                        assert!(valid(Kind::Sigma, &row, c));
                        for wire in 47..49 {
                            let mut wrong = row;
                            wrong[wire] += F::ONE;
                            assert!(!valid(Kind::Sigma, &wrong, c));
                        }
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn both_halves_match_word_operations_and_logical_shifts() -> anyhow::Result<()> {
        let mut cases = vec![
            [0; 3],
            [u64::MAX; 3],
            [0x0123456789abcdef, 0xfedcba9876543210, 0xaaaa5555ffff0000],
        ];
        for i in 0..192 {
            let mut single = [0u64; 3];
            single[i / 64] = 1 << (i % 64);
            cases.push(single);
            cases.push(single.map(|v| !v));
        }
        for [x, y, z] in cases {
            let words = [x, y, z];
            let functions = [
                [
                    x.rotate_right(1) ^ x.rotate_right(8) ^ (x >> 7),
                    y.rotate_right(19) ^ y.rotate_right(61) ^ (y >> 6),
                ],
                [
                    x.rotate_right(14) ^ x.rotate_right(18) ^ x.rotate_right(41),
                    (x & y) ^ (!x & z),
                ],
                [
                    x.rotate_right(28) ^ x.rotate_right(34) ^ x.rotate_right(39),
                    (x & y) ^ (x & z) ^ (y & z),
                ],
            ];
            for (mode, [a, b]) in functions.into_iter().enumerate() {
                let mut totals = [0u64; 2];
                let mut seen = 0u64;
                for (phase, p) in SCHEDULES[mode].iter().enumerate() {
                    let c = [mode, phase].map(F::from_canonical_usize);
                    for half in 0..2 {
                        for &bit in p.bit.iter().take(p.len) {
                            let mask = 1u64 << (bit ^ (32 * half));
                            assert_eq!(seen & mask, 0);
                            seen |= mask;
                        }
                        let mut row = [F::ZERO; 49];
                        for (wire, src) in SigmaGate::sources(mode, phase, half)
                            .into_iter()
                            .enumerate()
                        {
                            row[wire] =
                                F::from_bool(src != ZERO && words[src / 64] >> (src % 64) & 1 == 1);
                        }
                        Kind::Sigma.fill(&mut row, c)?;
                        assert!(valid(Kind::Sigma, &row, c));
                        for (side, sum) in totals.iter_mut().enumerate() {
                            *sum += row[47 + (side ^ half)].to_canonical_u64();
                        }
                    }
                }
                assert_eq!(seen, u64::MAX);
                assert_eq!(
                    totals,
                    [
                        ((a & (RADIX - 1)) + (b & (RADIX - 1))),
                        (a >> 32) + (b >> 32)
                    ]
                );
            }
        }
        Ok(())
    }

    #[test]
    fn non_boolean_inputs_and_invalid_ternary_controls_fail() -> anyhow::Result<()> {
        for i in 0..INPUTS {
            let mut row = [F::ZERO; 49];
            row[i] = F::TWO;
            Kind::Sigma.fill(&mut row, [F::ZERO; 2])?;
            assert!(!valid(Kind::Sigma, &row, [F::ZERO; 2]));
        }
        for bad in [F::from_canonical_u32(3), F::NEG_ONE] {
            for c in [[bad, F::ZERO], [F::TWO, bad], [bad, bad]] {
                assert!(!valid(Kind::Sigma, &[F::ZERO; 49], c));
                assert!(Kind::Sigma.fill(&mut [F::ZERO; 49], c).is_err());
            }
        }
        Ok(())
    }

    #[test]
    fn limb_arithmetic_and_independent_packs() -> anyhow::Result<()> {
        let max = RADIX - 1;
        for (chunks, words, addend, sub) in [
            ([0; 4], [0; 4], 0, false),
            ([510; 4], [max, max, max, 7], max, false),
            ([0, 0, 0, 255], [0x00ff_ffff, 0, 0, 0], 0, false),
            ([0, 0, 0, 256], [0; 4], 0, false),
            ([0, 0, 0, 510], [max, max, max, 7], max, true),
            ([0; 4], [0, 0, max, 0], max, true),
            ([0; 4], [0, 0, 0, 1], max, true),
            (
                [3, 75, 319, 0],
                [0xa3676b, 0x1d05, 0x2affad, 2],
                0x7affef,
                false,
            ),
            ([78, 17, 51, 0], [0x4a17, 0xff11, 0x5912, 1], 0xffff, true),
        ] {
            let c = [F::from_canonical_u64(addend), F::from_bool(sub)];
            let mut row = [F::ZERO; 49];
            // Repartition these independent byte examples into six partials.
            let sigma: u64 = chunks
                .into_iter()
                .enumerate()
                .map(|(i, v)| v << (8 * i))
                .sum();
            let parts = [
                chunks[0],
                chunks[1] << 8,
                chunks[2] << 16,
                (chunks[3] & 255) << 24,
                (chunks[3] & 256) << 23,
                (chunks[3] & 256) << 23,
            ];
            row[..6].copy_from_slice(&parts.map(F::from_canonical_u64));
            row[6..10].copy_from_slice(&words.map(F::from_canonical_u64));
            let sum = sigma + words[0] + words[1] + words[3] + addend;
            let expected = if sub { sum - words[2] } else { sum + words[2] };
            Kind::Limb.fill(&mut row, c)?;
            assert!(valid(Kind::Limb, &row, c));
            assert_eq!(row[LimbGate::WORD].to_canonical_u64(), expected & max);
            assert_eq!(row[LimbGate::CARRY].to_canonical_u64(), expected >> 32);
            for i in 0..32 {
                assert_eq!(
                    row[LimbGate::START + i],
                    F::from_bool((expected >> i) & 1 == 1)
                );
            }
            for i in 0..3 {
                assert_eq!(
                    row[LimbGate::CARRY_BITS + i],
                    F::from_bool((expected >> (32 + i)) & 1 == 1)
                );
            }
            for i in LimbGate::START..LimbGate::WIRES {
                let mut wrong = row;
                wrong[i] += F::ONE;
                assert!(!valid(Kind::Limb, &wrong, c), "output wire {i}");
            }
        }
        Ok(())
    }

    #[test]
    fn limb_rejects_non_boolean_decompositions_with_equal_sums() {
        // (2, -1) preserves the packed zero while violating Booleanity.
        for i in
            (LimbGate::START..LimbGate::WORD - 1).chain(LimbGate::CARRY_BITS..LimbGate::WIRES - 1)
        {
            let mut w = [F::ZERO; 49];
            w[i] = F::TWO;
            w[i + 1] = F::NEG_ONE;
            assert!(!valid(Kind::Limb, &w, [F::ZERO; 2]));
        }
        assert!(!valid(Kind::Limb, &[F::ZERO; 49], [F::ZERO, F::TWO]));
    }

    #[test]
    fn limb_carry_limits_and_subtraction_domain() -> anyhow::Result<()> {
        // Exercise the full packing bound separately from the tighter bound
        // on sums of upstream SHA words. Wire 4 supplies a synthetic total.
        let c = [F::ZERO; 2];
        for carry in 0..8 {
            let mut row = [F::ZERO; 49];
            row[4] = F::from_canonical_u64((carry + 1) * RADIX - 1);
            Kind::Limb.fill(&mut row, c)?;
            assert!(valid(Kind::Limb, &row, c));
            assert_eq!(row[LimbGate::WORD], F::from_canonical_u32(u32::MAX));
            assert_eq!(row[LimbGate::CARRY], F::from_canonical_u64(carry));
        }
        let mut overflow = [F::ZERO; 49];
        overflow[4] = F::from_canonical_u64(8 * RADIX);
        assert!(Kind::Limb.fill(&mut overflow, c).is_err());
        overflow[LimbGate::CARRY] = F::from_canonical_u64(8);
        assert!(!valid(Kind::Limb, &overflow, c));
        let mut negative = [F::ZERO; 49];
        negative[8] = F::ONE;
        assert!(Kind::Limb.fill(&mut negative, [F::ZERO, F::ONE]).is_err());
        Ok(())
    }

    #[test]
    fn base_extension_and_recursive_evaluators_match() -> anyhow::Result<()> {
        use crate::suite::Config;
        use plonky2::gates::gate_testing::test_eval_fns;
        test_eval_fns::<F, Config, _, 2>(SigmaGate)?;
        test_eval_fns::<F, Config, _, 2>(LimbGate)
    }

    #[test]
    fn declared_degrees_include_local_constants() {
        assert_eq!(
            (
                SigmaGate.num_wires(),
                SigmaGate.num_constraints(),
                SigmaGate.degree()
            ),
            (49, 51, 7)
        );
        assert_eq!(
            (
                LimbGate.num_wires(),
                LimbGate.num_constraints(),
                LimbGate.degree()
            ),
            (47, 39, 2)
        );
        test_low_degree::<F, _, 2>(SigmaGate);
        test_low_degree::<F, _, 2>(LimbGate);
    }
}
