//! SHA-384 bit operations and 24-bit addition for the recursive source check.
//! Sigma sums two eight-bit results without dropping the ninth bit.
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
const RADIX: u64 = 1 << 24;

/// Wires 6i..6i+6 are two triples at position i. Wire 48 is the sum.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct SigmaGate;

/// Wires 0..3 are sigma chunks, 3 is zero, 4..7 are words and 7 is carry-in.
/// Outputs are 24 low bits, packed low 24, carry, three carry bits and low 16.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct LimbGate;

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

fn sigma<T: Copy>(
    ops: &mut impl Ops<T>,
    w: &(impl Index<usize, Output = T> + ?Sized),
    [ch, maj]: [T; 2],
) -> T {
    // Interpolate between xor, choose and majority only once per chunk.
    // A + B + C = xor3(A,B,C) + 2 majority(A,B,C) for Boolean inputs.
    let mut chunk = |i: usize| {
        let j = 6 * i;
        let ab = xor(ops, w[j], w[j + 1]);
        let first = xor(ops, ab, w[j + 2]);
        let (a, b, c) = (w[j + 3], w[j + 4], w[j + 5]);
        let bc = ops.sub(b, c);
        let choose = ops.mac(F::ONE, a, bc, c);
        let sum = ops.add(a, b);
        let parity = ops.mac(-F::TWO, a, b, sum);
        let second = xor(ops, parity, c);
        let both = ops.mul(a, b);
        let majority = ops.mac(F::ONE, parity, c, both);
        [first, second, choose, majority]
    };
    let parts: [[T; 4]; 8] = std::array::from_fn(&mut chunk);
    let [first, second, choose, majority] = std::array::from_fn(|j| {
        (0..7)
            .rev()
            .fold(parts[7][j], |v, i| ops.shift_add(1, v, parts[i][j]))
    });
    let sum = ops.add(first, second);
    let d = ops.sub(choose, second);
    let sum = ops.mac(F::ONE, ch, d, sum);
    let d = ops.sub(majority, second);
    ops.mac(F::ONE, maj, d, sum)
}

fn limb_sum<T: Copy>(
    ops: &mut impl Ops<T>,
    w: &(impl Index<usize, Output = T> + ?Sized),
    [addend, subtract]: [T; 2],
) -> T {
    let sigma = (0..2).rev().fold(w[2], |v, i| ops.shift_add(8, v, w[i]));
    let total = (4..8).fold(sigma, |v, i| ops.add(v, w[i]));
    let total = ops.add(total, addend);
    ops.mac(-F::TWO, subtract, w[6], total)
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
            Self::Sigma => 48,
            Self::Limb => 8,
        }
    }
    fn wires(self) -> usize {
        match self {
            Self::Sigma => 49,
            Self::Limb => 38,
        }
    }
    fn constraints(self) -> usize {
        match self {
            Self::Sigma => 52,
            Self::Limb => 33,
        }
    }
    fn degree(self) -> usize {
        match self {
            Self::Sigma => 4,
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
                for j in 0..48 {
                    emit(ops.boolean(w[j]));
                }
                emit(ops.boolean(a));
                emit(ops.boolean(b));
                emit(ops.mul(a, b));
                let value = sigma(ops, w, constants);
                emit(ops.sub(value, w[48]));
            }
            Self::Limb => {
                emit(w[3]);
                for j in (8..32).chain(34..37) {
                    emit(ops.boolean(w[j]));
                }
                emit(ops.boolean(b));
                // The lower 16 are also exposed for the high chunk of a u64.
                let low = (8..23).rev().fold(w[23], |v, i| ops.shift_add(1, v, w[i]));
                emit(ops.sub(low, w[37]));
                let high = (24..31).rev().fold(w[31], |v, i| ops.shift_add(1, v, w[i]));
                let word = ops.shift_add(16, high, low);
                emit(ops.sub(word, w[32]));
                let carry = ops.shift_add(1, w[36], w[35]);
                let carry = ops.shift_add(1, carry, w[34]);
                emit(ops.sub(carry, w[33]));
                let expected = limb_sum(ops, w, constants);
                let packed = ops.shift_add(24, w[33], w[32]);
                emit(ops.sub(expected, packed));
            }
        }
    }
    fn fill(self, w: &mut [F; 49], constants: [F; 2]) -> anyhow::Result<()> {
        match self {
            Self::Sigma => {
                w[48] = sigma(&mut Native, w, constants);
            }
            Self::Limb => {
                let value = limb_sum(&mut Native, w, constants).to_canonical_u64();
                anyhow::ensure!(value < 8 * RADIX, "SHA limb carry out of range");
                for i in 0..24 {
                    w[8 + i] = F::from_bool((value >> i) & 1 == 1);
                }
                w[32] = F::from_canonical_u64(value % RADIX);
                w[33] = F::from_canonical_u64(value >> 24);
                for i in 0..3 {
                    w[34 + i] = F::from_bool((value >> (24 + i)) & 1 == 1);
                }
                w[37] = F::from_canonical_u64(value & 0xffff);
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
    fn sigma_all_truth_tables_and_eight_positions() -> anyhow::Result<()> {
        for mode in 0..3 {
            let c = [F::from_bool(mode == 1), F::from_bool(mode == 2)];
            for pattern in 0..64usize {
                let mut row = [F::ZERO; 49];
                let mut expected = 0;
                for i in 0..8 {
                    let word = (pattern + 13 * i) & 63;
                    for j in 0..6 {
                        row[6 * i + j] = F::from_bool((word >> j) & 1 != 0);
                    }
                    let first = (word & 7).count_ones() & 1;
                    let a = (word >> 3) & 1;
                    let b = (word >> 4) & 1;
                    let d = (word >> 5) & 1;
                    let second = match mode {
                        0 => (word >> 3).count_ones() & 1,
                        1 => {
                            if a == 1 {
                                b as u32
                            } else {
                                d as u32
                            }
                        }
                        _ => u32::from(a + b + d >= 2),
                    };
                    expected += (first + second) << i;
                }
                Kind::Sigma.fill(&mut row, c)?;
                assert_eq!(row[48], F::from_canonical_u32(expected));
                assert!(valid(Kind::Sigma, &row, c));
                row[48] += F::ONE;
                assert!(!valid(Kind::Sigma, &row, c));
            }
        }
        Ok(())
    }

    #[test]
    fn non_boolean_inputs_and_conflicting_flags_fail() -> anyhow::Result<()> {
        for i in 0..48 {
            let mut row = [F::ZERO; 49];
            row[i] = F::TWO;
            Kind::Sigma.fill(&mut row, [F::ZERO; 2])?;
            assert!(!valid(Kind::Sigma, &row, [F::ZERO; 2]));
        }
        for c in [[F::ONE; 2], [F::ZERO, F::TWO], [F::TWO, F::ZERO]] {
            assert!(!valid(Kind::Sigma, &[F::ZERO; 49], c));
        }
        Ok(())
    }

    #[test]
    fn limb_arithmetic_and_independent_packs() -> anyhow::Result<()> {
        let max = RADIX - 1;
        for (chunks, words, addend, sub) in [
            ([0; 4], [0; 4], 0, false),
            ([510, 510, 510, 0], [max, max, max, 7], max, false),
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
            for j in 0..4 {
                row[j] = F::from_canonical_u64(chunks[j]);
                row[j + 4] = F::from_canonical_u64(words[j]);
            }
            let sigma: u64 = chunks
                .into_iter()
                .enumerate()
                .map(|(i, v)| v << (8 * i))
                .sum();
            let sum = sigma + words[0] + words[1] + words[3] + addend;
            let expected = if sub { sum - words[2] } else { sum + words[2] };
            Kind::Limb.fill(&mut row, c)?;
            assert!(valid(Kind::Limb, &row, c));
            assert_eq!(row[32].to_canonical_u64(), expected & max);
            assert_eq!(row[33].to_canonical_u64(), expected >> 24);
            assert_eq!(row[37].to_canonical_u64(), expected & 0xffff);
            for i in (8..38).chain([3]) {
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
        for i in [8, 24, 34] {
            let mut w = [F::ZERO; 49];
            w[i] = F::TWO;
            w[i + 1] = F::NEG_ONE;
            assert!(!valid(Kind::Limb, &w, [F::ZERO; 2]));
        }
        assert!(!valid(Kind::Limb, &[F::ZERO; 49], [F::ZERO, F::TWO]));
    }

    #[test]
    fn declared_degrees_include_local_constants() {
        test_low_degree::<F, _, 2>(SigmaGate);
        test_low_degree::<F, _, 2>(LimbGate);
    }
}
