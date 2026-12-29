//! The lane record exactly as the original Taira release wrote it.
//!
//! One field differs from the current record: that release encoded the certificate's
//! aggregate as its 96 raw bytes, the current one as a byte sequence with a length. A height
//! at or below the lane cut tip selects this layout; it is never tried after the current one.

use iroha_sumeragi::{
    message::{BlockHeader, MAX_BITMAP_BYTES, Qc, VoteKind},
    types::{AggregateSignature, Bitmap, EpochId, Hash32, SIGNATURE_LEN},
};
use norito::core as ncore;

use super::{LaneRecord, Layout, split};
use crate::sumeragi::durable_record_codec::{BytesRef, FieldRef, field_range};

// Fixed scalar and hash fields, the bounded signer bitmap and one fixed aggregate.
const MAX_ORIGINAL_QC_BYTES: usize = 1024 + MAX_BITMAP_BYTES + SIGNATURE_LEN;

/// The original certificate: every field but the last has the current encoding.
#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_sumeragi::Qc")]
#[norito(decode_fields, decode_from_slice)]
struct OriginalQc {
    kind: VoteKind,
    instance: Hash32,
    epoch: EpochId,
    height: u64,
    view: u64,
    block_hash: Hash32,
    result: Hash32,
    signers: Bitmap,
    agg_sig: OriginalAggregate,
}

#[derive(norito::Encode, norito::Decode)]
#[norito(decode_fields)]
struct OriginalAggregate([u8; SIGNATURE_LEN]);

impl From<OriginalQc> for Qc {
    fn from(qc: OriginalQc) -> Self {
        Self {
            kind: qc.kind,
            instance: qc.instance,
            epoch: qc.epoch,
            height: qc.height,
            view: qc.view,
            block_hash: qc.block_hash,
            result: qc.result,
            signers: qc.signers,
            agg_sig: AggregateSignature(qc.agg_sig.0),
        }
    }
}

/// The original record over borrowed fields, used to require one exact encoding.
#[derive(norito::Encode)]
struct OriginalRecordRef<'a> {
    header: FieldRef<'a, BlockHeader>,
    availability: BytesRef<'a>,
    payload: BytesRef<'a>,
    commit_qc: FieldRef<'a, OriginalQc>,
}

impl norito::NoritoSchema for OriginalRecordRef<'_> {
    fn nominal_name() -> String {
        <LaneRecord as norito::NoritoSchema>::nominal_name()
    }
    fn static_frame_name() -> Option<&'static str> {
        Some("iroha_core::sumeragi::lanes::LaneRecord")
    }
}

/// Validate one complete original frame and lend the ranges of its bulk fields.
pub(super) fn parse(raw: &[u8]) -> Result<Layout, norito::Error> {
    let parts = split(raw, certificate)?;
    norito::verify_exact_canonical_frame(
        &OriginalRecordRef {
            header: FieldRef(&parts.header),
            availability: BytesRef(&raw[parts.availability.clone()]),
            payload: BytesRef(&raw[parts.payload.clone()]),
            commit_qc: FieldRef(&parts.qc),
        },
        raw,
    )?;
    Ok(parts.map(Qc::from))
}

fn certificate(bytes: &[u8]) -> Result<OriginalQc, norito::Error> {
    if bytes.len() > MAX_ORIGINAL_QC_BYTES {
        return Err(norito::Error::FieldLengthExceeded {
            length: bytes.len() as u64,
            limit: MAX_ORIGINAL_QC_BYTES as u64,
        });
    }
    let mut offset = 0;
    for _ in 0..9 {
        field_range(bytes, &mut offset)?;
    }
    if offset != bytes.len() {
        return Err(norito::Error::LengthMismatch);
    }
    let qc: OriginalQc = ncore::with_decode_limits(
        norito::DecodeLimits::new(
            MAX_ORIGINAL_QC_BYTES,
            MAX_ORIGINAL_QC_BYTES,
            MAX_ORIGINAL_QC_BYTES * 2,
            MAX_ORIGINAL_QC_BYTES * 8,
            ncore::MAX_VALUE_NESTING_DEPTH,
        ),
        || ncore::decode_field_canonical(bytes).map(|(qc, _)| qc),
    )?;
    if qc.signers.as_bytes().len() > MAX_BITMAP_BYTES {
        return Err(norito::Error::NonCanonicalEncoding);
    }
    Ok(qc)
}

/// Rebuild the original release's frame of a current one. Test material only: production
/// never writes this encoding.
#[cfg(test)]
pub(in crate::sumeragi) fn original_frame(current: &[u8]) -> Vec<u8> {
    let parts = super::current(current).expect("a current lane frame");
    let qc = parts.qc.finish();
    let original = OriginalQc {
        kind: qc.kind,
        instance: qc.instance,
        epoch: qc.epoch,
        height: qc.height,
        view: qc.view,
        block_hash: qc.block_hash,
        result: qc.result,
        signers: qc.signers,
        agg_sig: OriginalAggregate(*qc.agg_sig.bls().expect("a BLS lane certificate")),
    };
    norito::encode_canonical(&OriginalRecordRef {
        header: FieldRef(&parts.header),
        availability: BytesRef(&current[parts.availability.clone()]),
        payload: BytesRef(&current[parts.payload.clone()]),
        commit_qc: FieldRef(&original),
    })
    .expect("an original lane frame")
}
