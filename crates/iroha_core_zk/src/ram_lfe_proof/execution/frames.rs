//! Canonical affine preimages. All offsets are obtained from the native encoder.
//! The tape length is private. Select its public header and padding in the
//! circuit, update the CRC through the last active row and select exactly one
//! squeeze from a fixed maximum number of permutations.

use std::{ops::Range, sync::OnceLock};

use iroha_crypto::RamLfeAffineFrameV1 as Frame;
use iroha_parliament_ballot_proof::keccak_relation::Scratch;
use iroha_zkp_vole::{field::Gf256, quicksilver::ConstraintSystem};
use zeroize::{Zeroize, Zeroizing};

use super::{
    Error, ROWS,
    circuit::{RATE, absorb_block, constants, sha3_384},
};

const CRC: usize = 31;
const HEADER: usize = CRC + 9;
const BLOCK: usize = 8 * RATE;
const SLOT: usize = 48 * 8;

/// Constant term of a framed hash and byte locations of its private strings.
pub(in crate::ram_lfe_proof) struct Layout {
    bytes: Vec<u8>,
    spans: Vec<Range<usize>>,
    checksum: usize,
}

impl Layout {
    pub(in crate::ram_lfe_proof) fn new(frame: Frame, lengths: &[usize]) -> Result<Self, Error> {
        let context = if matches!(frame, Frame::State(..)) {
            &[][..]
        } else {
            frame.context().as_bytes()
        };
        let zero = frame.probe(0)?;
        let ones = frame.probe(0xff)?;
        if zero.len() != ones.len()
            || zero.len() < HEADER
            || (matches!(frame, Frame::State(..)) && zero.len() > 1024)
        {
            return Err(Error::Layout);
        }
        let mut spans = Vec::new();
        let mut i = HEADER;
        while i < zero.len() {
            if zero[i] == ones[i] {
                i += 1;
                continue;
            }
            let start = i;
            while i < zero.len() && zero[i] == 0 && ones[i] == 0xff {
                i += 1;
            }
            if start == i {
                return Err(Error::Layout);
            }
            spans.push(start + context.len()..i + context.len());
        }
        if spans.iter().map(Range::len).ne(lengths.iter().copied())
            || i == HEADER
            || spans.last().map(|span| span.end) != Some(zero.len() + context.len())
        {
            return Err(Error::Layout);
        }
        Ok(Self {
            bytes: [context, &zero].concat(),
            spans,
            checksum: context.len() + CRC,
        })
    }

    pub(super) fn materialize<C: ConstraintSystem>(
        &self,
        cs: &C,
        fields: &[&[C::Value]],
    ) -> Zeroizing<Vec<C::Value>> {
        let mut bits = constants(cs, &self.bytes);
        for (span, values) in self.spans.iter().zip(fields) {
            bits[span.start * 8..span.end * 8].copy_from_slice(values);
        }
        let mut crc = Crc::new(cs);
        let mut pos = self.spans[0].start * 8;
        for span in &self.spans {
            for _ in pos..span.start * 8 {
                crc.push(cs, cs.bit(false));
            }
            for &value in &bits[span.start * 8..span.end * 8] {
                crc.push(cs, value);
            }
            pos = span.end * 8;
        }
        for (i, bit) in bits[self.checksum * 8..][..64].iter_mut().enumerate() {
            *bit = cs.add(*bit, crc.at(i));
        }
        bits
    }

    pub(in crate::ram_lfe_proof) fn digest<C: ConstraintSystem<Field = Gf256>>(
        &self,
        cs: &mut C,
        bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
        fields: &[&[C::Value]],
    ) -> Zeroizing<Vec<C::Value>> {
        sha3_384(cs, self.materialize(cs, fields), bind)
    }

    pub(in crate::ram_lfe_proof) fn frame_bits(&self) -> usize {
        self.bytes.len() * 8
    }
}

// CRC64-XZ differences are linear. Both the initial and final XOR cancel.
// The native zero probe already includes the contribution of all public bytes.
struct Crc<V: Copy + Zeroize> {
    state: Zeroizing<Vec<V>>,
    index: usize,
}

impl<V: Copy + Zeroize> Crc<V> {
    fn new<C: ConstraintSystem<Value = V>>(cs: &C) -> Self {
        Self {
            state: Zeroizing::new(vec![cs.bit(false); 64]),
            index: 0,
        }
    }

    fn push<C: ConstraintSystem<Value = V>>(&mut self, cs: &C, value: V) {
        let feedback = cs.add(value, self.state[self.index]);
        self.state[self.index] = cs.bit(false);
        self.index = (self.index + 1) & 63;
        let mut polynomial = 0xc96c_5795_d787_0f42u64;
        while polynomial != 0 {
            let i = (self.index + polynomial.trailing_zeros() as usize) & 63;
            self.state[i] = cs.add(self.state[i], feedback);
            polynomial &= polynomial - 1;
        }
    }

    fn at(&self, i: usize) -> V {
        self.state[(self.index + i) & 63]
    }
}

pub(super) struct Tape(Vec<Layout>);

impl Tape {
    // Each group covers consecutive zero-based last-row indices with the
    // same private field offsets. Its longest layout has range.end rows.
    fn groups(&self) -> impl Iterator<Item = (Range<usize>, &Layout)> {
        self.0
            .chunk_by(|a, b| a.spans[0] == b.spans[0] && a.spans[1].start == b.spans[1].start)
            .scan(0, |first, group| {
                let start = *first;
                *first += group.len();
                Some((start..*first, &group[group.len() - 1]))
            })
    }

    // Only displaced fields and the selected checksum need a degree reset.
    pub(super) fn bindings(&self) -> usize {
        let base = &self.0[ROWS - 1];
        64 + self
            .groups()
            .flat_map(|(_, layout)| layout.spans.iter().zip(&base.spans))
            .filter(|(span, original)| span.start != original.start)
            .map(|(span, _)| span.len() * 8)
            .sum::<usize>()
    }

    pub(super) fn blocks(&self) -> usize {
        self.0
            .iter()
            .map(|layout| layout.bytes.len() / RATE + 1)
            .max()
            .expect("nonempty tape layouts")
    }
    pub(super) fn get() -> Result<&'static Self, Error> {
        static INSTANCE: OnceLock<Option<Tape>> = OnceLock::new();
        INSTANCE
            .get_or_init(|| {
                let mut layouts = Vec::with_capacity(ROWS);
                for count in 1..=ROWS {
                    let layout =
                        Layout::new(Frame::Function(count as u16), &[32, count * 48]).ok()?;
                    layouts.push(layout);
                }
                Some(Self(layouts))
            })
            .as_ref()
            .ok_or(Error::Layout)
    }

    fn padded<C: ConstraintSystem<Field = Gf256>>(
        &self,
        cs: &mut C,
        bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
        key: &[C::Value],
        tape: &[C::Value],
        last: &[C::Value],
    ) -> (Zeroizing<Vec<C::Value>>, Zeroizing<Vec<C::Value>>) {
        let max_blocks = self.blocks();
        let mut message = Zeroizing::new(vec![cs.bit(false); max_blocks * BLOCK]);
        let mut squeeze = Zeroizing::new(vec![cs.bit(false); max_blocks]);
        // Exactly one last-row flag selects the frame, including its SHA3 suffix.
        for (layout, &select) in self.0.iter().zip(last) {
            for (index, &byte) in layout.bytes.iter().enumerate() {
                let mut byte = byte;
                while byte != 0 {
                    let at = index * 8 + byte.trailing_zeros() as usize;
                    message[at] = cs.add(message[at], select);
                    byte &= byte - 1;
                }
            }
            let end = layout.frame_bits();
            let block = end / BLOCK;
            for at in [end + 1, end + 2, (block + 1) * BLOCK - 1] {
                message[at] = cs.add(message[at], select);
            }
            squeeze[block] = cs.add(squeeze[block], select);
        }

        // Start at the longest frame's offsets. The machine constrains every
        // inactive row to zero. For shorter prefixes, XOR the same selected
        // bit at both offsets to remove its old copy and add its new one.
        let base = &self.0[ROWS - 1];
        for (span, values) in base.spans.iter().zip([key, tape]) {
            for (dst, &v) in message[span.start * 8..span.end * 8].iter_mut().zip(values) {
                *dst = cs.add(*dst, v);
            }
        }
        for (indices, layout) in self.groups() {
            let start = layout.spans[0].start * 8;
            let body = layout.spans[1].start * 8;
            let selected = last[indices.clone()]
                .iter()
                .fold(cs.bit(false), |a, &b| cs.add(a, b));
            for ((span, original), values) in layout.spans.iter().zip(&base.spans).zip([key, tape])
            {
                if span.start != original.start {
                    for (i, &v) in values[..span.len() * 8].iter().enumerate() {
                        let moved = bind(cs, cs.mul(selected, v));
                        for at in [original.start * 8 + i, span.start * 8 + i] {
                            message[at] = cs.add(message[at], moved);
                        }
                    }
                }
            }
            // The CRC stream includes the gap between the key and tape.
            // Each row in this group supplies one possible final checksum.
            let mut crc = Crc::new(cs);
            for &v in key {
                crc.push(cs, v);
            }
            for _ in start + key.len()..body {
                crc.push(cs, cs.bit(false));
            }
            for (index, row) in tape.chunks_exact(SLOT).take(indices.end).enumerate() {
                for &v in row {
                    crc.push(cs, v);
                }
                if index >= indices.start {
                    for i in 0..64 {
                        let at = layout.checksum * 8 + i;
                        message[at] = cs.mul_add(last[index], crc.at(i), message[at]);
                    }
                }
            }
        }
        // All frame lengths share the same header checksum position.
        for bit in &mut message[base.checksum * 8..][..64] {
            *bit = bind(cs, *bit);
        }
        (message, squeeze)
    }

    pub(super) fn digest<C: ConstraintSystem<Field = Gf256>>(
        &self,
        cs: &mut C,
        bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
        key: &[C::Value],
        tape: &[C::Value],
        last: &[C::Value],
    ) -> Zeroizing<Vec<C::Value>> {
        let (message, squeeze) = self.padded(cs, bind, key, tape, last);
        let mut scratch = Scratch::new(cs.bit(false));
        let mut result = Zeroizing::new(vec![cs.bit(false); 384]);
        for (block, &select) in message.chunks_exact(BLOCK).zip(squeeze.iter()) {
            absorb_block(cs, &mut scratch, block, bind);
            for (acc, &bit) in result.iter_mut().zip(scratch.state()) {
                *acc = cs.mul_add(select, bit, *acc);
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ram_lfe_proof::circuit::Trace;

    #[test]
    fn tape_prefix_boundaries_match_native_frames_and_sha3_padding() {
        let tape = Tape::get().unwrap();
        let groups: Vec<_> = tape.groups().map(|(indices, _)| indices).collect();
        assert_eq!(groups, [0..2, 2..ROWS]);
        assert_eq!(tape.bindings(), 2 * SLOT + 64);
        let marker = 0xa6;
        let key: [bool; 256] = std::array::from_fn(|i| marker & (1 << (i % 8)) != 0);
        let mut words = vec![false; ROWS * SLOT];
        for count in [1, 2, 3, 4, 127, 128, 129, ROWS - 1, ROWS] {
            for (i, bit) in words.iter_mut().enumerate() {
                *bit = i < count * SLOT && key[i % 8];
            }
            let mut last = [false; ROWS];
            last[count - 1] = true;
            let frame = Frame::Function(count as u16);
            let mut expected = frame.context().as_bytes().to_vec();
            expected.extend(frame.probe(marker).unwrap());
            let block = expected.len() / RATE;
            expected.push(0x06);
            expected.resize(tape.blocks() * RATE, 0);
            expected[(block + 1) * RATE - 1] |= 0x80;

            let mut bindings = 0;
            let (message, squeeze) = tape.padded(
                &mut Trace::empty(0),
                &mut |_, bit| {
                    bindings += 1;
                    bit
                },
                &key,
                &words,
                &last,
            );
            assert_eq!(bindings, tape.bindings());
            assert_eq!(message.len(), 8 * expected.len());
            for (i, &bit) in message.iter().enumerate() {
                assert_eq!(
                    bit,
                    expected[i / 8] & (1 << (i % 8)) != 0,
                    "{count} rows, bit {i}"
                );
            }
            for (i, &bit) in squeeze.iter().enumerate() {
                assert_eq!(bit, i == block, "{count} rows, squeeze {i}");
            }
        }
    }

    #[test]
    fn displaced_row_and_checksum_bindings_affect_the_selected_frame() {
        let tape = Tape::get().unwrap();
        let mut words = vec![false; ROWS * SLOT];
        words[..2 * SLOT].fill(true);
        let mut last = [false; ROWS];
        last[1] = true;
        let evaluate = |flip| {
            let mut index = 0;
            tape.padded(
                &mut Trace::empty(0),
                &mut |_, bit| {
                    let changed = bit ^ (index == flip);
                    index += 1;
                    changed
                },
                &[true; 256],
                &words,
                &last,
            )
            .0
        };
        let expected = evaluate(usize::MAX);
        for flip in [0, SLOT, 2 * SLOT - 1, 2 * SLOT, tape.bindings() - 1] {
            let altered = evaluate(flip);
            let changes = altered
                .iter()
                .zip(expected.iter())
                .filter(|(a, b)| a != b)
                .count();
            // The displacement toggles both offsets. Checksum bits occur once.
            assert_eq!(changes, if flip < 2 * SLOT { 2 } else { 1 });
        }
    }

    // Track polynomial degrees, treating every tape bit as a witness even
    // when the execution machine emits it as a public zero.
    struct Degrees;

    impl ConstraintSystem for Degrees {
        type Field = Gf256;
        type Value = u8;

        fn witness(&self, _: usize) -> u8 {
            1
        }
        fn constant(&self, _: Gf256) -> u8 {
            0
        }
        fn add(&self, a: u8, b: u8) -> u8 {
            a.max(b)
        }
        fn mul(&self, a: u8, b: u8) -> u8 {
            a + b
        }
        fn scale(&self, a: u8, _: Gf256) -> u8 {
            a
        }
        fn constrain(&mut self, _: u8) {
            unreachable!("all tape padding constraints pass through the binder")
        }
    }

    #[test]
    fn tape_absorption_and_squeeze_selectors_are_affine() {
        let tape = Tape::get().unwrap();
        let mut bindings = 0;
        let (message, squeeze) = tape.padded(
            &mut Degrees,
            &mut |_, degree| {
                assert!(degree <= 2);
                bindings += 1;
                1
            },
            &[1; 256],
            &vec![1; ROWS * SLOT],
            &[1; ROWS],
        );
        assert_eq!(bindings, tape.bindings());
        assert!(
            message
                .iter()
                .chain(squeeze.iter())
                .all(|&degree| degree <= 1)
        );
    }
}
