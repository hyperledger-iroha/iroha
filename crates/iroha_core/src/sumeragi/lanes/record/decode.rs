//! Original-funded lane decoding: raw record and all partial destinations survive refusal.

use std::ops::Range;

use iroha_sumeragi::availability::{MAX_AVAILABILITY_FRAME_BYTES, MAX_DA_PAYLOAD_SIZE_BYTES};
use norito::core as ncore;

use super::*;
use crate::sumeragi::durable_qc_codec::{self as qc, QcMetadata};
use crate::sumeragi::durable_record_codec::{byte_range, decode_header, field_range};
use crate::sumeragi::lanes::original::LaneFrameFormat;

#[path = "original.rs"]
pub(in crate::sumeragi) mod original;

/// The four record fields; both bulk ranges are absolute positions in the raw frame.
struct Parts<Q> {
    header: BlockHeader,
    availability: Range<usize>,
    payload: Range<usize>,
    qc: Q,
}
impl<Q> Parts<Q> {
    fn map<T>(self, certificate: impl FnOnce(Q) -> T) -> Parts<T> {
        Parts {
            header: self.header,
            availability: self.availability,
            payload: self.payload,
            qc: certificate(self.qc),
        }
    }
}
type Layout = Parts<Qc>;

/// A retained original-pool raw frame plus actual destination backings and shared controls.
/// No decoded bulk Vec exists; successful output remains untrusted storage material.
pub(in crate::sumeragi) struct LaneRecordDecode {
    raw: ChargedBuffer<u8>,
    format: LaneFrameFormat,
    layout: Option<Layout>,
    table_backing: Option<ChargedBuffer<u8>>,
    payload_backing: Option<ChargedBuffer<u8>>,
    table: Option<AvailabilityFrame>,
    payload: Option<PayloadBytes>,
}
impl LaneRecordDecode {
    /// Retain the exact file backing; no metadata or bulk allocation occurs here.
    /// The frame must have the current encoding.
    #[cfg(test)]
    pub(in crate::sumeragi) fn new(raw: ChargedBuffer<u8>) -> Self {
        Self::with_format(raw, LaneFrameFormat::Current)
    }

    /// Retain a frame whose height selected `format`; no other encoding is ever tried.
    pub(in crate::sumeragi) fn with_format(
        raw: ChargedBuffer<u8>,
        format: LaneFrameFormat,
    ) -> Self {
        Self {
            raw,
            format,
            layout: None,
            table_backing: None,
            payload_backing: None,
            table: None,
            payload: None,
        }
    }

    /// Complete using the raw buffer's original pool, or return this unchanged ownership chain.
    #[allow(
        clippy::result_large_err,
        reason = "refusal returns every original owner without allocating"
    )]
    pub(in crate::sumeragi) fn complete(
        mut self,
        budget: &AllocationBudget,
    ) -> Result<LaneRecord, (Self, LaneRecordError)> {
        if let Err(error) = self.prepare(budget) {
            return Err((self, error));
        }
        let layout = self.layout.take().expect("validated canonical layout");
        let record = LaneRecord {
            header: layout.header,
            availability: self.table.take().expect("funded original table"),
            payload: self.payload.take().expect("funded original payload"),
            commit_qc: layout.qc,
        };
        // The source is released only after all actual destination owners exist.
        Ok(record)
    }

    fn prepare(&mut self, budget: &AllocationBudget) -> Result<(), LaneRecordError> {
        if !self.raw.belongs_to(budget) {
            return Err(LaneRecordError::ForeignBudget);
        }
        if self.layout.is_none() {
            let raw = self.raw.as_slice();
            let layout = match self.format {
                LaneFrameFormat::Original => original::parse(raw),
                LaneFrameFormat::Current => parse(raw),
            };
            self.layout = Some(layout.map_err(LaneRecordError::Codec)?);
        }
        let layout = self.layout.as_ref().expect("validated ranges");
        if self.table.is_none() {
            fill(
                &mut self.table_backing,
                &self.raw.as_slice()[layout.availability.clone()],
                budget,
            )?;
            let bytes = self.table_backing.take().expect("table backing retained");
            match AvailabilityFrame::from_charged(bytes, budget) {
                Ok(table) => self.table = Some(table),
                Err((bytes, error)) => {
                    self.table_backing = Some(bytes);
                    return Err(LaneRecordError::Bytes(error));
                }
            }
        }
        if self.payload.is_none() {
            fill(
                &mut self.payload_backing,
                &self.raw.as_slice()[layout.payload.clone()],
                budget,
            )?;
            let bytes = self
                .payload_backing
                .take()
                .expect("payload backing retained");
            match PayloadBytes::from_charged(bytes, budget) {
                Ok(payload) => self.payload = Some(payload),
                Err((bytes, error)) => {
                    self.payload_backing = Some(bytes);
                    return Err(LaneRecordError::Bytes(error));
                }
            }
        }
        Ok(())
    }
}

fn fill(
    destination: &mut Option<ChargedBuffer<u8>>,
    bytes: &[u8],
    budget: &AllocationBudget,
) -> Result<(), LaneRecordError> {
    if destination.is_none() {
        *destination =
            Some(ChargedBuffer::new(bytes.len(), budget).map_err(LaneRecordError::Allocation)?);
    }
    let buffer = destination.as_mut().expect("retained destination backing");
    if buffer.as_slice().is_empty() {
        buffer
            .append(bytes)
            .map_err(|e| LaneRecordError::Codec(e.into()))?;
    }
    Ok(())
}

/// The current record. [`original::parse`] is the only other layout.
fn parse(raw: &[u8]) -> Result<Layout, norito::Error> {
    current(raw).map(|parts| parts.map(QcMetadata::finish))
}

fn current(raw: &[u8]) -> Result<Parts<QcMetadata>, norito::Error> {
    let parts = split(raw, qc::parse)?;
    norito::verify_exact_canonical_frame(
        &LaneRecordRef {
            header: FieldRef(&parts.header),
            availability: BytesRef(&raw[parts.availability.clone()]),
            payload: BytesRef(&raw[parts.payload.clone()]),
            commit_qc: parts.qc.borrowed(),
        },
        raw,
    )?;
    Ok(parts)
}

/// Split one lane frame into its four fields. The caller still has to require that the parts
/// encode to exactly `raw` in its own layout.
fn split<Q>(
    raw: &[u8],
    certificate: impl FnOnce(&[u8]) -> Result<Q, norito::Error>,
) -> Result<Parts<Q>, norito::Error> {
    let view = ncore::from_bytes_view(raw)?;
    if view.schema() != norito::schema::identity::frame_hash::<LaneRecord>() {
        return Err(norito::Error::SchemaMismatch);
    }
    let bytes = view.as_bytes();
    let base = raw
        .len()
        .checked_sub(bytes.len())
        .ok_or(norito::Error::LengthMismatch)?;
    ncore::with_decode_limits(norito::canonical_decode_limits(raw.len()), || {
        ncore::with_payload_ctx_schema_and_flags(
            bytes,
            view.schema(),
            view.flags(),
            || -> Result<_, norito::Error> {
                let mut offset = 0;
                let header = decode_header(&bytes[field_range(bytes, &mut offset)?])?;
                let table_field = field_range(bytes, &mut offset)?;
                let payload_field = field_range(bytes, &mut offset)?;
                let qc_field = field_range(bytes, &mut offset)?;
                if offset != bytes.len() {
                    return Err(norito::Error::LengthMismatch);
                }
                // Lanes never persist the separately authenticated result-only global genesis form.
                let availability = byte_range(bytes, table_field, 1, MAX_AVAILABILITY_FRAME_BYTES)?;
                let payload = byte_range(
                    bytes,
                    payload_field,
                    1,
                    usize::try_from(MAX_DA_PAYLOAD_SIZE_BYTES)
                        .map_err(|_| norito::Error::LengthMismatch)?,
                )?;
                let qc = certificate(&bytes[qc_field])?;
                Ok(Parts {
                    header,
                    availability: (base + availability.start)..(base + availability.end),
                    payload: (base + payload.start)..(base + payload.end),
                    qc,
                })
            },
        )
    })
}

#[cfg(test)]
#[path = "decode_tests.rs"]
mod tests;
