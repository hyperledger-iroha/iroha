//! Prepared field-5 destination, bound by the enclosing signed-block source owner.
//!
//! The original sequence spans, array, ledger, complete frame prefix and any
//! pending physical allocation charge stay live across refusal. Retrying still
//! performs canonical framing and logical work against the active decode limits.

use super::{AllocationBudget, AllocationCharge, Error, Evidence, NposEvidenceAdmissions, Storage};
use crate::block::consensus::{EvidenceFrameError, EvidenceWire};
use iroha_allocation::{ChargedBuffer, PendingBufferCharge, RetainedBufferError, RetainedPayload};
use norito::core::{
    self as ncore, CanonicalField, DecodeField, DecodeFromSlice, DecodeIntoError,
    DecodeRecordFields, FieldDestination, RetainedElementSequence, RetainedSequenceError,
    SequenceAdmissionError,
};

type Refusal = DecodeIntoError<Error>;

fn sequence_error(error: RetainedSequenceError) -> Refusal {
    match error {
        RetainedSequenceError::Admission(SequenceAdmissionError::Codec(error)) => {
            Refusal::Codec(error)
        }
        RetainedSequenceError::Admission(SequenceAdmissionError::Allocation(error)) => {
            Refusal::Destination(Error::Buffer(error))
        }
        RetainedSequenceError::SourceMismatch | RetainedSequenceError::Incomplete => {
            Refusal::Destination(Error::Invariant("sequence source or layout changed"))
        }
    }
}

fn buffer_error(error: RetainedBufferError) -> Refusal {
    Refusal::Destination(match error {
        RetainedBufferError::Allocation(error) => Error::Buffer(error),
        RetainedBufferError::Destination => Error::Invariant("backing layout changed"),
    })
}

struct OriginalFrame<'a> {
    retained: Option<&'a Evidence>,
    pending: &'a mut PendingBufferCharge,
    pool: &'a AllocationBudget,
}
impl FieldDestination for OriginalFrame<'_> {
    type Error = Error;
}
impl DecodeField<0, Vec<u8>> for OriginalFrame<'_> {
    type Value = Option<ChargedBuffer<u8>>;
    fn decode_field(&mut self, field: CanonicalField<'_, Vec<u8>>) -> Result<Self::Value, Refusal> {
        field.with_payload(|bytes| {
            let (frame, used) = <&[u8] as DecodeFromSlice>::decode_from_slice(bytes)?;
            if used != bytes.len() {
                return Err(norito::Error::LengthMismatch.into());
            }
            // Same logical allocation as the raw Vec<u8> specialization,
            // including for a retained physical leaf.
            ncore::reserve_decode_allocation(frame.len())?;
            // The canonical pair outputs are temporary. Replays charge both
            // exact layouts again and keep every retained transport leaf.
            // TODO(S8): fund the decoded native proof graph independently.
            Evidence::decode_native_frame_in(frame, self.pool).map_err(|error| match error {
                EvidenceFrameError::Codec(error) => Refusal::Codec(error.into()),
                EvidenceFrameError::Admission(error) => Refusal::Destination(Error::Buffer(
                    iroha_allocation::ChargedBufferError::Admission(error),
                )),
            })?;
            if let Some(original) = self.retained {
                if original.native_frame() != frame {
                    return Err(Refusal::Destination(Error::Invariant(
                        "original frame changed",
                    )));
                }
                return Ok(None);
            }
            let mut backing = self
                .pending
                .allocate(frame.len(), self.pool)
                .map_err(buffer_error)?;
            backing
                .append(frame)
                .map_err(|_| Refusal::Destination(Error::Invariant("frame backing too short")))?;
            Ok(Some(backing))
        })
    }
}

pub(crate) struct EvidenceAdmissionsDestination {
    spans: RetainedElementSequence,
    // Partial owners release their canonical allocations before leaf charges.
    values: Option<ChargedBuffer<Evidence>>,
    ledger: Option<ChargedBuffer<AllocationCharge>>,
    pending: PendingBufferCharge,
    control: Option<AllocationCharge>,
    completed: Option<NposEvidenceAdmissions>,
}
impl EvidenceAdmissionsDestination {
    pub(crate) fn new(pool: &AllocationBudget) -> Self {
        Self {
            spans: RetainedElementSequence::new(pool),
            values: None,
            ledger: None,
            pending: PendingBufferCharge::default(),
            control: None,
            completed: None,
        }
    }

    pub(crate) fn belongs_to(&self, pool: &AllocationBudget) -> bool {
        self.spans.belongs_to(pool)
            && self
                .values
                .as_ref()
                .is_none_or(|values| values.belongs_to(pool))
            && self.ledger.as_ref().is_none_or(|ledger| {
                ledger.belongs_to(pool)
                    && ledger
                        .as_slice()
                        .iter()
                        .all(|charge| charge.belongs_to(pool))
            })
            && self.pending.belongs_to(pool)
            && self
                .control
                .as_ref()
                .is_none_or(|charge| charge.belongs_to(pool))
            && self
                .completed
                .as_ref()
                .is_none_or(|values| values.is_empty() || values.admitted_to(pool))
    }

    pub(crate) fn retains(&self, offered: &NposEvidenceAdmissions) -> bool {
        self.completed.as_ref().is_some_and(|original| {
            (original.is_empty() && offered.values().capacity() == 0)
                || NposEvidenceAdmissions::ptr_eq(original, offered)
        })
    }

    pub(crate) fn decode(
        &mut self,
        bytes: &[u8],
        pool: &AllocationBudget,
    ) -> Result<NposEvidenceAdmissions, Error> {
        ncore::classify_decode_attempt(|| match self.decode_inner(bytes, pool) {
            Ok(values) => Ok(Ok(values)),
            Err(Refusal::Codec(error)) => Err(error),
            Err(Refusal::Destination(error)) => Ok(Err(error)),
        })?
    }

    #[allow(unsafe_code)]
    fn decode_inner(
        &mut self,
        bytes: &[u8],
        pool: &AllocationBudget,
    ) -> Result<NposEvidenceAdmissions, Refusal> {
        if !self.belongs_to(pool) {
            return Err(Refusal::Destination(Error::ForeignPool));
        }
        self.spans.prepare(bytes).map_err(sequence_error)?;
        let sequence = self.spans.as_prepared(bytes).map_err(sequence_error)?;
        if sequence.used() != bytes.len() {
            return Err(norito::Error::LengthMismatch.into());
        }
        if sequence.is_empty() {
            self.completed = Some(NposEvidenceAdmissions::default());
            return Ok(NposEvidenceAdmissions::default());
        }
        if self.completed.is_none() {
            if self.values.is_none() {
                self.values = Some(
                    self.pending
                        .allocate(sequence.len(), pool)
                        .map_err(buffer_error)?,
                );
            }
            if self.ledger.is_none() {
                let capacity = sequence
                    .len()
                    .checked_add(1)
                    .ok_or(norito::Error::LengthMismatch)?;
                self.ledger = Some(
                    self.pending
                        .allocate(capacity, pool)
                        .map_err(buffer_error)?,
                );
            }
        }
        sequence.decode_elements::<Evidence, Error>(|index, field| {
            let initialized = self.completed.as_deref().unwrap_or_else(|| {
                self.values
                    .as_ref()
                    .expect("admitted evidence array")
                    .as_slice()
            });
            if index > initialized.len() {
                return Err(Refusal::Destination(Error::Invariant(
                    "skipped evidence slot",
                )));
            }
            let mut destination = OriginalFrame {
                retained: initialized.get(index),
                pending: &mut self.pending,
                pool,
            };
            let frame = field.with_payload(|record| {
                let ((value,), used) = EvidenceWire::decode_fields(record, &mut destination)?;
                if used != record.len() {
                    return Err(norito::Error::LengthMismatch.into());
                }
                Ok(value)
            })?;
            if let Some(frame) = frame {
                let values = self.values.as_mut().expect("original array");
                let ledger = self.ledger.as_mut().expect("original ledger");
                // SAFETY: both slots have fixed admitted capacity. The immutable frame
                // is moved once, with its original charge, before any fallible work.
                let (native, charge) = unsafe { frame.into_allocation_parts() };
                ledger.push_reserved(charge);
                values.push_reserved(Evidence { native });
            }
            Ok(())
        })?;
        if let Some(original) = self.completed.as_ref() {
            return Ok(original.clone());
        }
        let shell = NposEvidenceAdmissions::reserve_control(pool, &mut self.control)
            .map_err(Refusal::Destination)?;
        let mut ledger = self.ledger.take().expect("complete original ledger");
        let values = self.values.take().expect("complete original array");
        // SAFETY: each frame owns its unchanged physical backing above. The
        // ledger has one final slot reserved for the exact original array.
        // The shared result offers no safe mutation or allocation extraction.
        let (values, backing) = unsafe { values.into_allocation_parts() };
        ledger.push_reserved(backing);
        let payload = unsafe { RetainedPayload::try_new(values, ledger, pool) }.map_err(
            |(values, ledger, _)| {
                drop(values);
                drop(ledger);
                Refusal::Destination(Error::ForeignPool)
            },
        )?;
        let value = NposEvidenceAdmissions(Storage::Funded(shell.initialize(payload)));
        self.completed = Some(value.clone());
        Ok(value)
    }
}
