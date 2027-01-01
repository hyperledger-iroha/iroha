//! Closed canonical Advance shape validation for allocation-free fee eligibility.
//!
//! These static descriptors name only the existing Advance DTO fields. They authenticate
//! no source-chain claims; the originally admitted native verifier owns those checks.

use super::proof::SccpLcAdvanceV1;
use iroha_data_model::bridge::SccpNetworkV1;

enum Shape {
    Scalar(usize),
    ByteArray(usize),
    Bytes,
    Sequence(&'static Shape),
    Fields(&'static [Shape]),
    Option(&'static Shape),
    Enum(&'static [Option<Shape>]),
}
use Shape::{ByteArray, Bytes, Enum, Fields, Option as Optional, Scalar, Sequence};

const BYTE_VECTORS: Shape = Sequence(&Bytes);
const BEACON: Shape = Fields(&[
    Scalar(8),
    Scalar(8),
    ByteArray(32),
    ByteArray(32),
    ByteArray(32),
]);
const CAPELLA: Shape = Fields(&[
    ByteArray(32),
    Bytes,
    ByteArray(32),
    ByteArray(32),
    Bytes,
    ByteArray(32),
    Scalar(8),
    Scalar(8),
    Scalar(8),
    Scalar(8),
    Bytes,
    ByteArray(32),
    ByteArray(32),
    ByteArray(32),
    ByteArray(32),
]);
const EXECUTION: Shape = Enum(&[
    Some(CAPELLA),
    Some(Fields(&[CAPELLA, Scalar(8), Scalar(8)])),
]);
const HEADER: Shape = Fields(&[
    Enum(&[None, None, None, None, None, None]),
    BEACON,
    Optional(&EXECUTION),
    BYTE_VECTORS,
]);
const COMMITTEE: Shape = Fields(&[BYTE_VECTORS, Bytes]);
const NEXT_COMMITTEE: Shape = Fields(&[COMMITTEE, BYTE_VECTORS]);
const ETHEREUM: Shape = Fields(&[Sequence(&Fields(&[
    HEADER,
    Optional(&NEXT_COMMITTEE),
    HEADER,
    BYTE_VECTORS,
    Bytes,
    Bytes,
    Scalar(8),
]))]);
const BSC: Shape = Fields(&[Sequence(&Fields(&[
    BYTE_VECTORS,
    Fields(&[Scalar(8), Optional(&Scalar(8)), Bytes]),
]))]);
const TON_ID: Shape = Fields(&[
    Scalar(4),
    Scalar(8),
    Scalar(4),
    ByteArray(32),
    ByteArray(32),
]);
const SIGNATURES: Shape = Sequence(&Fields(&[ByteArray(32), Bytes]));
const TON_SIGNATURES: Shape = Enum(&[
    Some(Fields(&[Scalar(4), Scalar(4), SIGNATURES])),
    Some(Fields(&[
        Scalar(4),
        Scalar(4),
        ByteArray(32),
        Scalar(4),
        Bytes,
        SIGNATURES,
    ])),
]);
const TON: Shape = Fields(&[Sequence(&Fields(&[
    Fields(&[TON_ID, Bytes, TON_SIGNATURES]),
    Bytes,
]))]);

// The derive writes a field declared as `[u8; N]` in one piece. Only an alias such as `H256`
// goes through the array codec, which gives every byte a prefix (`ByteArray`).
const SOLANA: Shape = Fields(&[Scalar(8), Fields(&[Scalar(8), Scalar(4), Scalar(96)])]);

/// A cursor cannot allocate, recurse on wire-selected types, or read outside its source slice.
pub(super) struct Cursor<'a> {
    rest: &'a [u8],
}
impl<'a> Cursor<'a> {
    pub(super) const fn new(bytes: &'a [u8]) -> Self {
        Self { rest: bytes }
    }
    pub(super) fn take(&mut self, length: usize) -> Option<&'a [u8]> {
        let bytes = self.rest.get(..length)?;
        self.rest = self.rest.get(length..)?;
        Some(bytes)
    }
    pub(super) fn count(&mut self) -> Option<usize> {
        usize::try_from(u64::from_le_bytes(self.take(8)?.try_into().ok()?)).ok()
    }
    /// The number of elements that follow. Each has at least one prefix byte, even when its
    /// payload is empty, so a count beyond the remaining bytes is refused before any loop.
    pub(super) fn elements(&mut self) -> Option<usize> {
        self.count().filter(|count| *count <= self.rest.len())
    }
    pub(super) fn tag(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    pub(super) fn field(&mut self) -> Option<&'a [u8]> {
        let mut length = 0_u64;
        for index in 0..10 {
            let byte = self.take(1)?[0];
            if index == 9 && byte > 1 {
                return None;
            }
            length |= u64::from(byte & 0x7f) << (index * 7);
            if byte & 0x80 == 0 {
                if index != 0 && byte == 0 {
                    return None;
                }
                return self.take(usize::try_from(length).ok()?);
            }
        }
        None
    }
    pub(super) fn done(&self) -> Option<()> {
        self.rest.is_empty().then_some(())
    }
}

fn validate(shape: &Shape, bytes: &[u8]) -> Option<()> {
    let mut cursor = Cursor::new(bytes);
    match shape {
        Scalar(width) => {
            cursor.take(*width)?;
        }
        ByteArray(count) => {
            for _ in 0..*count {
                if cursor.field()?.len() != 1 {
                    return None;
                }
            }
        }
        Bytes => {
            let count = cursor.count()?;
            cursor.take(count)?;
        }
        Sequence(element) => {
            for _ in 0..cursor.elements()? {
                validate(element, cursor.field()?)?;
            }
        }
        Fields(fields) => {
            for field in *fields {
                validate(field, cursor.field()?)?;
            }
        }
        Optional(value) => match cursor.take(1)?[0] {
            0 => {}
            1 => validate(value, cursor.field()?)?,
            _ => return None,
        },
        Enum(variants) => {
            let tag = usize::try_from(cursor.tag()?).ok()?;
            if let Some(value) = variants.get(tag)? {
                validate(value, cursor.field()?)?;
            }
        }
    }
    cursor.done()
}

/// The payload of the canonical frame of a `T`. The archive limit of this node's configuration
/// does not apply: fees and gas depend on the answer, so every node must give the same one.
pub(super) fn frame_payload<T: norito::NoritoSerialize>(frame: &[u8]) -> Option<&[u8]> {
    norito::canonical_frame_payload_with_archive_limit::<T>(
        frame,
        norito::core::default_encode_flags(),
        u64::try_from(frame.len()).ok()?,
    )
    .ok()
}

pub(super) fn keeper_network(bytes: &[u8]) -> Option<SccpNetworkV1> {
    let mut cursor = Cursor::new(frame_payload::<SccpLcAdvanceV1>(bytes)?);
    let (shape, network) = match cursor.tag()? {
        0 => (&ETHEREUM, SccpNetworkV1::EthereumMainnet),
        1 => (&BSC, SccpNetworkV1::BscMainnet),
        2 => (&TON, SccpNetworkV1::TonMainnet),
        4 => (&TON, SccpNetworkV1::TonTestnet),
        5 => (&SOLANA, SccpNetworkV1::SolanaMainnet),
        // Backfill can never be an exempt keeper advance, whether or not its body is valid.
        _ => return None,
    };
    validate(shape, cursor.field()?)?;
    cursor.done()?;
    Some(network)
}

#[cfg(test)]
pub(super) mod tests;
