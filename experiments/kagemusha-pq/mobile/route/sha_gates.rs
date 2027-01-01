//! SHA-384 bit operations and 32-bit addition for the recursive source check.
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
const RADIX: u64 = 1 << LimbGate::BITS;

/// Wires 6i..6i+6 are two triples at position i. Wire 48 is the sum.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct SigmaGate;

/// Wires 0..4 carry byte sums, 4..7 carry 32-bit words and 7 is carry-in.
/// Outputs are bits 8..40, packed word 40, carry 41 and carry bits 42..45.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct LimbGate;

impl LimbGate {
    pub(super) const BITS: usize = 32;
    pub(super) const WORD: usize = 8 + Self::BITS;
    pub(super) const CARRY: usize = Self::WORD + 1;
    const CARRY_BITS: usize = Self::CARRY + 1;
    const WIRES: usize = Self::CARRY_BITS + 3;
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
    // Each byte sum is at most 510. All four together represent at most
    // 2*(RADIX-1). Even adding three limbs, a constant and carry-in 7
    // gives at most 6*RADIX+1. Subtraction uses (RADIX-1) - w[6].
    let sigma = (0..3).rev().fold(w[3], |v, i| ops.shift_add(8, v, w[i]));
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
            Self::Limb => LimbGate::WIRES,
        }
    }
    fn constraints(self) -> usize {
        match self {
            Self::Sigma => 52,
            // Word and carry bits, subtraction flag and three equalities.
            Self::Limb => LimbGate::BITS + 3 + 1 + 3,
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
                for j in (8..LimbGate::WORD).chain(LimbGate::CARRY_BITS..LimbGate::WIRES) {
                    emit(ops.boolean(w[j]));
                }
                emit(ops.boolean(b));
                let word = (8..LimbGate::WORD - 1)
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
                w[48] = sigma(&mut Native, w, constants);
            }
            Self::Limb => {
                let value = limb_sum(&mut Native, w, constants).to_canonical_u64();
                anyhow::ensure!(value < 8 * RADIX, "SHA limb carry out of range");
                for i in 0..LimbGate::BITS {
                    w[8 + i] = F::from_bool((value >> i) & 1 == 1);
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
            assert_eq!(row[40].to_canonical_u64(), expected & max);
            assert_eq!(row[41].to_canonical_u64(), expected >> 32);
            for i in 0..32 {
                assert_eq!(row[8 + i], F::from_bool((expected >> i) & 1 == 1));
            }
            for i in 0..3 {
                assert_eq!(row[42 + i], F::from_bool((expected >> (32 + i)) & 1 == 1));
            }
            for i in 8..45 {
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
        for i in (8..39).chain(42..44) {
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
            assert_eq!(row[40], F::from_canonical_u32(u32::MAX));
            assert_eq!(row[41], F::from_canonical_u64(carry));
        }
        let mut overflow = [F::ZERO; 49];
        overflow[4] = F::from_canonical_u64(8 * RADIX);
        assert!(Kind::Limb.fill(&mut overflow, c).is_err());
        overflow[41] = F::from_canonical_u64(8);
        assert!(!valid(Kind::Limb, &overflow, c));
        let mut negative = [F::ZERO; 49];
        negative[6] = F::ONE;
        assert!(Kind::Limb.fill(&mut negative, [F::ZERO, F::ONE]).is_err());
        Ok(())
    }

    #[test]
    fn declared_degrees_include_local_constants() {
        test_low_degree::<F, _, 2>(SigmaGate);
        test_low_degree::<F, _, 2>(LimbGate);
    }
}
