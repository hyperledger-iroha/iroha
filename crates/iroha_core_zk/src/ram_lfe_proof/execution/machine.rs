//! Fixed 256-row execution on one symbolic affine column. Column zero carries
//! constants and initialized lanes. The other 64 columns carry the coefficients
//! of the corresponding encrypted input slots. No party provides a clear input.

use super::{ROWS, TAPE};
use iroha_zkp_vole::{field::Gf256, quicksilver::ConstraintSystem};
use zeroize::{Zeroize, Zeroizing};

const WIDTH: usize = 9;
pub(super) const ROW: usize = 1 + 4 + 5 + 9 + 9;

// Per step: opcode indicators, first source, negation, operand, 19 modular
// additions, selected value, 36 conditional writes, and the output cursor.
pub(super) const BINDINGS: usize = ROWS * (9 + 9 + 9 + 9 + 19 * 28 + 9 + 36 * 10 + 65) + 64 * 16;
// Active-prefix and opcode rules, field widths, scalar ranges and cursor.
pub(super) const CONSTRAINTS: usize = ROWS * (1 + 27 + 1 + 3 + 9 + 9 + 16 + 1) + 2;

fn equal<C: ConstraintSystem>(cs: &C, bits: &[C::Value], value: usize) -> C::Value {
    bits.iter().enumerate().fold(cs.bit(true), |acc, (i, &v)| {
        cs.mul(acc, cs.add_bit(v, (value >> i) & 1 == 0))
    })
}

fn read<C: ConstraintSystem>(
    cs: &C,
    words: &[C::Value],
    address: &[C::Value],
) -> Zeroizing<Vec<C::Value>> {
    let mut result = Zeroizing::new(vec![cs.bit(false); WIDTH]);
    for (index, word) in words.chunks_exact(WIDTH).enumerate() {
        let hit = equal(cs, address, index);
        for (out, &bit) in result.iter_mut().zip(word) {
            *out = cs.mul_add(hit, bit, *out);
        }
    }
    result
}

fn write<C: ConstraintSystem>(
    cs: &mut C,
    bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
    words: &mut [C::Value],
    address: &[C::Value],
    enable: C::Value,
    value: &[C::Value],
) {
    for (index, word) in words.chunks_exact_mut(WIDTH).enumerate() {
        let hit = bind(cs, cs.mul(enable, equal(cs, address, index)));
        for (dst, &new) in word.iter_mut().zip(value) {
            *dst = bind(cs, cs.mul_add(hit, cs.add(*dst, new), *dst));
        }
    }
}

// Little-endian ripple addition. Each carry is a fresh constrained wire.
pub(in crate::ram_lfe_proof) fn add<C: ConstraintSystem>(
    cs: &mut C,
    bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
    a: &[C::Value],
    b: &[C::Value],
    initial: bool,
) -> Zeroizing<Vec<C::Value>> {
    let mut carry = cs.bit(initial);
    let mut out = Zeroizing::new(Vec::with_capacity(a.len() + 1));
    for (&x, &y) in a.iter().zip(b) {
        out.push(cs.add(cs.add(x, y), carry));
        carry = bind(cs, cs.mul_add(cs.add(x, carry), cs.add(y, carry), carry));
    }
    out.push(carry);
    carry.zeroize();
    out
}

pub(in crate::ram_lfe_proof) fn residue_sum<C: ConstraintSystem>(
    cs: &mut C,
    bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
    a: &[C::Value],
    b: &[C::Value],
) -> Zeroizing<Vec<C::Value>> {
    // The largest unreduced sum is 513, for 256 - 0 represented as
    // 256 + (257 - 0). A single conditional subtraction suffices.
    let sum = add(cs, bind, a, b, false);
    let minus: [C::Value; 10] = std::array::from_fn(|i| cs.bit((1024 - 257) & (1 << i) != 0));
    let reduced = add(cs, bind, &sum, &minus, false);
    let take = reduced[10];
    let mut result = Zeroizing::new(Vec::with_capacity(WIDTH));
    for i in 0..WIDTH {
        result.push(bind(
            cs,
            cs.mul_add(take, cs.add(sum[i], reduced[i]), sum[i]),
        ));
    }
    result
}

fn arithmetic<C: ConstraintSystem>(
    cs: &mut C,
    bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
    source: &[C::Value],
    rhs: &[C::Value],
    scalar: &[C::Value],
    tags: &[C::Value],
    constant: bool,
) -> Zeroizing<Vec<C::Value>> {
    // A scalar offset contributes only to the constant column. A scale
    // factor multiplies every column, including the input coefficients.
    let modulus: [C::Value; 9] = std::array::from_fn(|i| cs.bit(i == 0 || i == 8));
    let inverted = Zeroizing::new(
        scalar
            .iter()
            .map(|&v| cs.add_bit(v, true))
            .collect::<Vec<_>>(),
    );
    let negative = add(cs, bind, &modulus, &inverted, true);
    let mut operand = Zeroizing::new(vec![cs.bit(false); WIDTH]);
    for i in 0..WIDTH {
        let offset = cs.add(cs.mul(tags[5], scalar[i]), cs.mul(tags[6], negative[i]));
        operand[i] = bind(
            cs,
            cs.add(cs.mul(tags[4], rhs[i]), cs.mul(cs.bit(constant), offset)),
        );
    }
    let sum = residue_sum(cs, bind, source, &operand);
    let mut product = Zeroizing::new(vec![cs.bit(false); WIDTH]);
    for &bit in scalar.iter().rev() {
        let doubled = residue_sum(cs, bind, &product, &product);
        for (dst, &v) in operand.iter_mut().zip(source) {
            *dst = cs.mul(bit, v);
        }
        product = residue_sum(cs, bind, &doubled, &operand);
    }
    let mut out = Zeroizing::new(vec![cs.bit(false); WIDTH]);
    let add_tag = cs.add(tags[4], cs.add(tags[5], tags[6]));
    for i in 0..WIDTH {
        out[i] = cs.add(cs.mul(tags[7], product[i]), cs.mul(add_tag, sum[i]));
    }
    out
}

pub(super) struct Execution<V: Zeroize> {
    pub(super) tape: Zeroizing<Vec<V>>,
    pub(super) last: Zeroizing<Vec<V>>,
    pub(super) output: Zeroizing<Vec<V>>,
}

pub(super) fn execute<C: ConstraintSystem<Field = Gf256>>(
    cs: &mut C,
    bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
    initial: &[C::Value],
    column: u8,
) -> Execution<C::Value> {
    let zero = cs.bit(false);
    let one = cs.bit(true);
    let constant = column == 0;
    let mut registers = Zeroizing::new(vec![zero; 4 * WIDTH]);
    let mut memory = Zeroizing::new(
        initial
            .iter()
            .map(|&v| cs.mul(cs.bit(constant), v))
            .collect::<Vec<_>>(),
    );
    let mut output = Zeroizing::new(vec![zero; 64 * 16]);
    let mut position = Zeroizing::new(vec![zero; 65]);
    position[0] = one;
    let mut tape = Zeroizing::new(vec![zero; ROWS * 384]);
    let mut last = Zeroizing::new(vec![zero; ROWS]);
    cs.constrain(cs.add(one, cs.witness(TAPE)));
    for row in 0..ROWS {
        let off = TAPE + row * ROW;
        let active = cs.witness(off);
        let next = if row + 1 < ROWS {
            cs.witness(off + ROW)
        } else {
            zero
        };
        cs.constrain(cs.mul(next, cs.add(one, active)));
        last[row] = cs.add(active, next);
        // Compact witness, expanded to the exact six little-endian u64s
        // before hashing. All words of an inactive row must be zero.
        let words = &mut tape[row * 384..(row + 1) * 384];
        let mut index = off + 1;
        for (word, len) in words.chunks_exact_mut(64).zip([4, 5, 9, 9]) {
            for bit in &mut word[..len] {
                *bit = cs.witness(index);
                cs.constrain(cs.mul(cs.add(one, active), *bit));
                index += 1;
            }
        }
        let a = &words[64..69];
        let b = &words[128..137];
        let c = &words[192..201];
        let mut tags = Zeroizing::new(vec![zero; 11]);
        let mut valid = zero;
        for op in [0, 1, 2, 3, 4, 5, 6, 7, 10] {
            tags[op] = bind(cs, cs.mul(active, equal(cs, &words[..4], op)));
            valid = cs.add(valid, tags[op]);
        }
        cs.constrain(cs.add(valid, active));
        valid.zeroize();
        // A is a register except for StoreState, which addresses any lane.
        for &bit in &a[2..] {
            cs.constrain(cs.mul(bit, cs.add(one, tags[2])));
        }
        // B is an input slot, lane, register or scalar. Output has no B.
        for (i, &bit) in b.iter().enumerate() {
            let mut allowed = tags[3];
            if i < 6 {
                allowed = cs.add(allowed, tags[0]);
            }
            if i < 5 {
                allowed = cs.add(allowed, tags[1]);
            }
            if i < 2 {
                for op in [2, 4, 5, 6, 7] {
                    allowed = cs.add(allowed, tags[op]);
                }
            }
            cs.constrain(cs.mul(bit, cs.add(one, allowed)));
            allowed.zeroize();
        }
        // C is the second source of Add or a plain immediate.
        for (i, &bit) in c.iter().enumerate() {
            let mut allowed = cs.add(tags[5], cs.add(tags[6], tags[7]));
            if i < 2 {
                allowed = cs.add(allowed, tags[4]);
            }
            cs.constrain(cs.mul(bit, cs.add(one, allowed)));
            allowed.zeroize();
        }
        for value in [b, c] {
            for &low in &value[..8] {
                cs.constrain(cs.mul(value[8], low));
            }
        }
        let mut source = read(cs, &registers, &b[..2]);
        for v in source.iter_mut() {
            *v = bind(cs, *v);
        }
        let rhs = read(cs, &registers, &c[..2]);
        let lane = read(cs, &memory, &b[..5]);
        let emit = read(cs, &registers, &a[..2]);
        let mut value = arithmetic(cs, bind, &source, &rhs, c, &tags, constant);
        let slot = equal(cs, &b[..6], usize::from(column.saturating_sub(1)));
        let load = cs.mul(cs.mul(tags[0], slot), cs.bit(!constant));
        value[0] = cs.add(value[0], load);
        for i in 0..WIDTH {
            let immediate = cs.mul(cs.bit(constant), cs.mul(tags[3], b[i]));
            value[i] = bind(
                cs,
                cs.add(value[i], cs.mul_add(tags[1], lane[i], immediate)),
            );
        }
        // Read all sources before writing the destination, including aliases.
        write(cs, bind, &mut memory, a, tags[2], &source);
        let writes = cs.add(active, cs.add(tags[2], tags[10]));
        write(cs, bind, &mut registers, &a[..2], writes, &value);

        // One-hot append cursor, with an explicit full (64) state.
        cs.constrain(cs.mul(position[64], tags[10]));
        for i in (0..=64).rev() {
            let take = cs.mul(position[i], tags[10]);
            if i < 64 {
                for j in 0..WIDTH {
                    let dst = &mut output[16 * i + j];
                    *dst = cs.mul_add(take, emit[j], *dst);
                }
            }
            let previous = if i == 0 { zero } else { position[i - 1] };
            position[i] = bind(
                cs,
                cs.mul_add(tags[10], cs.add(position[i], previous), position[i]),
            );
        }
    }
    cs.constrain(position[0]);
    for v in output.iter_mut() {
        *v = bind(cs, *v);
    }
    Execution { tape, last, output }
}

#[cfg(test)]
mod tests {
    use super::super::circuit::Trace;
    use super::*;

    fn bits(value: u32) -> [bool; 9] {
        std::array::from_fn(|i| (value >> i) & 1 == 1)
    }

    #[test]
    fn affine_arithmetic_checks_both_roles_and_the_257_boundary() {
        let mut cs = Trace::empty(0);
        for x in [0u32, 1, 2, 127, 128, 255, 256] {
            for y in [0u32, 1, 2, 127, 128, 255, 256] {
                for offset in [false, true] {
                    for (tag, expected) in [
                        (4, (x + y) % 257),
                        (5, (x + y * u32::from(offset)) % 257),
                        (6, (x + 257 - y * u32::from(offset)) % 257),
                        (7, x * y % 257),
                    ] {
                        let mut tags = [false; 11];
                        tags[tag] = true;
                        let mut wires = 0;
                        let actual = arithmetic(
                            &mut cs,
                            &mut |_, v| {
                                wires += 1;
                                v
                            },
                            &bits(x),
                            &bits(y),
                            &bits(y),
                            &tags,
                            offset,
                        );
                        assert_eq!(&actual[..], bits(expected));
                        assert_eq!(wires, 9 + 9 + 19 * 28);
                    }
                }
            }
        }
    }

    #[test]
    fn invalid_opcodes_ranges_gaps_and_output_counts_are_constrained() {
        // Replay the private selector constraints directly, without any hash,
        // normalizer or validate-before-prove shortcut.
        let accepted = |rows: &[(usize, u32, u32, u32, u32)]| {
            let mut trace = Trace::empty((TAPE + ROWS * ROW) / 8);
            for &(row, tag, a, b, c) in rows {
                let packed = 1 | (tag << 1) | (a << 5) | (b << 10) | (c << 19);
                for j in 0..ROW {
                    let at = TAPE + row * ROW + j;
                    trace.bytes[at / 8] |= (((packed >> j) & 1) as u8) << (at % 8);
                }
            }
            let mut wires = 0;
            let run = execute(
                &mut trace,
                &mut |_, v| {
                    wires += 1;
                    v
                },
                &[false; 32 * 9],
                0,
            );
            assert_eq!(wires, BINDINGS);
            assert_eq!(trace.constraints, CONSTRAINTS);
            assert_eq!(run.output.len(), 64 * 16);
            !trace.invalid
        };
        let output = (1, 10, 0, 0, 0);
        assert!(accepted(&[(0, 3, 0, 256, 0), output]));
        for bad in [
            (0, 8, 0, 0, 0),
            (0, 9, 0, 0, 0),
            (0, 15, 0, 0, 0),
            (0, 4, 0, 4, 0),
            (0, 0, 0, 64, 0),
            (0, 1, 0, 32, 0),
            (0, 2, 0, 4, 0),
            (0, 3, 4, 0, 0),
            (0, 3, 0, 257, 0),
            (0, 7, 0, 0, 257),
            (0, 10, 0, 1, 0),
        ] {
            assert!(!accepted(&[bad, output]));
        }
        assert!(!accepted(&[(0, 3, 0, 1, 0)]));
        assert!(!accepted(&[(0, 3, 0, 1, 0), (2, 10, 0, 0, 0)]));
        let all = (0..65).map(|i| (i, 10, 0, 0, 0)).collect::<Vec<_>>();
        assert!(accepted(&all[..64]));
        assert!(!accepted(&all));
    }
}
