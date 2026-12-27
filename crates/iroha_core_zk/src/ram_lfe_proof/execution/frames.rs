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

    pub(super) fn digest<C: ConstraintSystem<Field = Gf256>>(
        &self,
        cs: &mut C,
        bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
        key: &[C::Value],
        tape: &[C::Value],
        last: &[C::Value],
    ) -> Zeroizing<Vec<C::Value>> {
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

        // Compact length prefixes can move either string. Each distinct pair
        // of offsets gets a separate linear CRC stream and private selector.
        let mut first = 0;
        while first < ROWS {
            let layout = &self.0[first];
            let start = layout.spans[0].start * 8;
            let body = layout.spans[1].start * 8;
            let mut end = first + 1;
            while end < ROWS
                && self.0[end].spans[0] == layout.spans[0]
                && self.0[end].spans[1].start == layout.spans[1].start
            {
                end += 1;
            }
            let selected = last[first..end]
                .iter()
                .fold(cs.bit(false), |a, &b| cs.add(a, b));
            let mut crc = Crc::new(cs);
            for (i, &v) in key.iter().enumerate() {
                message[start + i] = cs.mul_add(selected, v, message[start + i]);
                crc.push(cs, v);
            }
            for _ in start + key.len()..body {
                crc.push(cs, cs.bit(false));
            }
            for (index, row) in tape.chunks_exact(SLOT).take(end).enumerate() {
                for (i, &v) in row.iter().enumerate() {
                    let at = body + index * SLOT + i;
                    message[at] = cs.mul_add(selected, v, message[at]);
                    crc.push(cs, v);
                }
                if index >= first {
                    for i in 0..64 {
                        let at = layout.checksum * 8 + i;
                        message[at] = cs.mul_add(last[index], crc.at(i), message[at]);
                    }
                }
            }
            first = end;
        }
        // Reset degree before the first round pair of each block.
        for bit in message.iter_mut() {
            *bit = bind(cs, *bit);
        }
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
