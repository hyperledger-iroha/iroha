//! The verifier work that a signed frame asks for, counted in the frame's bytes.
//!
//! Gas is priced before a block reserves anything for a frame, so the frame must not be built to
//! price it: a few bytes on the wire can become much larger values in memory. These readers walk
//! the frame in place and allocate nothing.
//!
//! For a frame that decodes, the result equals the `work` of the decoded value. A frame whose
//! counts cannot be found asks for no check, because no verifier gets past decoding it.

use iroha_data_model::sccp::{
    inbound::SccpSourceProofBytesV1,
    light_client::{SccpLcAdvanceBytesV1, SccpLcEvidenceBytesV1},
};

use super::{
    SccpVerifierWorkV1,
    proof::{SccpLcAdvanceV1, SccpLcEvidenceV1, SccpSourceProofV1},
    shape::{Cursor, frame_payload},
};

type Work = Option<SccpVerifierWorkV1>;

/// The work of verifying the advance in `frame`.
#[must_use]
pub fn advance(frame: &SccpLcAdvanceBytesV1) -> SccpVerifierWorkV1 {
    count::<SccpLcAdvanceV1>(frame.as_bytes(), |tag, body| match tag {
        0 => {
            let [updates] = fields(body)?;
            Some(SccpVerifierWorkV1 {
                ethereum_light_client_updates: each(updates, |_| Some(()))?,
                ..SccpVerifierWorkV1::default()
            })
        }
        1 => {
            let [steps] = fields(body)?;
            sum(steps, |step| {
                let [step_headers, _finality] = fields(step)?;
                Some(bsc_attested(headers(step_headers)?))
            })
        }
        2 | 4 => {
            let [hops] = fields(body)?;
            sum(hops, |hop| {
                let [block, _config_proof] = fields(hop)?;
                ton_block(block)
            })
        }
        5 => {
            let [_seconds, _attestation] = fields(body)?;
            Some(super::solana::advance_work())
        }
        3 => match variant(body)? {
            (0 | 1, segment) => header_segment(segment),
            _ => None,
        },
        _ => None,
    })
}

/// The work of verifying the source event proof in `frame`.
#[must_use]
pub fn source_proof(frame: &SccpSourceProofBytesV1) -> SccpVerifierWorkV1 {
    count::<SccpSourceProofV1>(frame.as_bytes(), |tag, body| {
        let hashed = match tag {
            0 => {
                let [anchor, ancestry, event_header, _index, _receipt, _event] = fields(body)?;
                SccpVerifierWorkV1 {
                    ethereum_light_client_updates: u32::from(variant(anchor)?.0 == 0),
                    ..ethereum_ancestry(ancestry, event_header)?
                }
            }
            1 => {
                let [anchor, chain, _index, _receipt, _event] = fields(body)?;
                SccpVerifierWorkV1 {
                    bls_vote_attestations: u32::from(variant(anchor)?.0 == 0),
                    ..headers(chain)?
                }
            }
            2 | 3 => {
                let [masterchain, shard_blocks, _, _, _, _, _] = fields(body)?;
                let anchor = match variant(masterchain)? {
                    (0, block) => ton_block(block)?,
                    (1, link) => {
                        let [fresh, _state_proof, _block_id, _header_proof] = fields(link)?;
                        ton_block(fresh)?
                    }
                    _ => return None,
                };
                SccpVerifierWorkV1 {
                    native_headers: anchor
                        .native_headers
                        .saturating_add(each(shard_blocks, |_| Some(()))?),
                    ..anchor
                }
            }
            4 => {
                let [_program, _record, _attestation] = fields(body)?;
                super::solana::proof_work()
            }
            _ => return None,
        };
        Some(SccpVerifierWorkV1 {
            proofs: 1,
            ..hashed
        })
    })
}

/// The work of verifying the equivocation record in `frame`.
#[must_use]
pub fn evidence(frame: &SccpLcEvidenceBytesV1) -> SccpVerifierWorkV1 {
    count::<SccpLcEvidenceV1>(frame.as_bytes(), |tag, body| match tag {
        0 => {
            let hashed = match variant(body)? {
                (0, _update) => SccpVerifierWorkV1::default(),
                (1, boxed) => {
                    // A `Box` frames its value once more.
                    let [record] = fields(boxed)?;
                    let [_update, ancestry, header] = fields(record)?;
                    ethereum_ancestry(ancestry, header)?
                }
                _ => return None,
            };
            Some(SccpVerifierWorkV1 {
                ethereum_light_client_updates: 1,
                ..hashed
            })
        }
        1 => {
            let [_finality, chain] = fields(body)?;
            Some(bsc_attested(headers(chain)?))
        }
        2 | 3 => {
            let [block] = fields(body)?;
            ton_block(block)
        }
        _ => None,
    })
}

/// Read the outer variant of a canonical frame of `T` and add the frame's own bytes.
fn count<T: norito::NoritoSerialize>(
    frame: &[u8],
    read: impl FnOnce(u32, &[u8]) -> Work,
) -> SccpVerifierWorkV1 {
    frame_payload::<T>(frame)
        .and_then(variant)
        .and_then(|(tag, body)| read(tag, body))
        .unwrap_or_default()
        .with_frame_bytes(frame.len())
}

/// The tag of an enum and its one field, which is empty for a variant without data.
fn variant(value: &[u8]) -> Option<(u32, &[u8])> {
    let mut cursor = Cursor::new(value);
    let tag = cursor.tag()?;
    if cursor.done().is_some() {
        return Some((tag, &[]));
    }
    let field = cursor.field()?;
    cursor.done()?;
    Some((tag, field))
}

/// The fields of a struct that has exactly `N`.
fn fields<const N: usize>(value: &[u8]) -> Option<[&[u8]; N]> {
    let mut cursor = Cursor::new(value);
    let mut fields: [&[u8]; N] = [&[]; N];
    for field in &mut fields {
        *field = cursor.field()?;
    }
    cursor.done()?;
    Some(fields)
}

/// Visit every element of a sequence and return how many there are.
fn each<'a>(sequence: &'a [u8], mut visit: impl FnMut(&'a [u8]) -> Option<()>) -> Option<u32> {
    let mut cursor = Cursor::new(sequence);
    let count = cursor.elements()?;
    for _ in 0..count {
        visit(cursor.field()?)?;
    }
    cursor.done()?;
    Some(u32::try_from(count).unwrap_or(u32::MAX))
}

/// The sum over a sequence, skipping what would overflow, like the decoded value's `work`.
fn sum<'a>(sequence: &'a [u8], mut work: impl FnMut(&'a [u8]) -> Work) -> Work {
    let mut total = SccpVerifierWorkV1::default();
    each(sequence, |element| {
        total = total.checked_add(&work(element)?).unwrap_or(total);
        Some(())
    })?;
    Some(total)
}

/// The length of a byte vector.
fn byte_len(vector: &[u8]) -> Option<u64> {
    let mut cursor = Cursor::new(vector);
    let length = cursor.count()?;
    cursor.take(length)?;
    cursor.done()?;
    u64::try_from(length).ok()
}

/// A sequence of headers, each a byte vector.
fn headers(sequence: &[u8]) -> Work {
    let mut native_header_bytes = 0_u64;
    let native_headers = each(sequence, |header| {
        native_header_bytes = native_header_bytes.saturating_add(byte_len(header)?);
        Some(())
    })?;
    Some(SccpVerifierWorkV1 {
        native_headers,
        native_header_bytes,
        ..SccpVerifierWorkV1::default()
    })
}

/// A header segment, whose only field is its headers.
fn header_segment(segment: &[u8]) -> Work {
    let [chain] = fields(segment)?;
    headers(chain)
}

/// `hashed` with the one attestation that finalizes it.
fn bsc_attested(hashed: SccpVerifierWorkV1) -> SccpVerifierWorkV1 {
    SccpVerifierWorkV1 {
        bls_vote_attestations: 1,
        ..hashed
    }
}

/// The headers of an `EthereumAncestryV1` and the `header` it starts from.
fn ethereum_ancestry(ancestry: &[u8], header: &[u8]) -> Work {
    let chain = match variant(ancestry)? {
        (0 | 2, _) => SccpVerifierWorkV1::default(),
        (1, segment) => header_segment(segment)?,
        _ => return None,
    };
    Some(SccpVerifierWorkV1 {
        native_headers: chain.native_headers.saturating_add(1),
        native_header_bytes: chain.native_header_bytes.saturating_add(byte_len(header)?),
        ..chain
    })
}

/// A signed TON block: its header proof and its signatures.
fn ton_block(block: &[u8]) -> Work {
    let [_block_id, header_proof, signatures] = fields(block)?;
    let signatures = match variant(signatures)? {
        (0, ordinary) => {
            let [_, _, signatures] = fields(ordinary)?;
            signatures
        }
        (1, simplex) => {
            let [_, _, _, _, _, signatures] = fields(simplex)?;
            signatures
        }
        _ => return None,
    };
    Some(SccpVerifierWorkV1 {
        native_headers: 1,
        native_header_bytes: byte_len(header_proof)?,
        ed25519_signature_checks: each(signatures, |_| Some(()))?,
        ..SccpVerifierWorkV1::default()
    })
}

#[cfg(test)]
mod tests;
