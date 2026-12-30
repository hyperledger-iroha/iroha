//! Exact backing for the immutable block reader's entrypoint and output tables.
//! Each actual table and its span scratch are admitted before decoding any
//! element. A mutable SignedBlock can replace its vectors, so only the sealed
//! shared destination may retain detached vector charges.

use std::collections::{BTreeMap, BTreeSet};

use super::*;
use crate::transaction::signed::TransactionEntrypoint;
use crate::{
    block::{ReservedSharedSignedBlock, SharedSignedBlock, execution_output::ExecutionOutputV1},
    fastpq::TransferTranscript,
    nexus::{AxtEnvelopeRecord, AxtPolicySnapshot},
};
use iroha_allocation::AllocationCharge;
use iroha_crypto::{ChargedMerkleTree, MerkleTree};
use iroha_model_base::topology::DataSpaceId;
use norito::core::{ChargedElementSequence, DeserializePayload, SequenceAdmissionError};

pub(super) struct Tables {
    budget: AllocationBudget,
    shell: ReservedSharedSignedBlock,
    entries: Option<ChargedBuffer<TransactionEntrypoint>>,
    outputs: Option<ChargedBuffer<ExecutionOutputV1>>,
    tree: Option<ChargedMerkleTree<ExecutionOutputV1>>,
    envelopes: Option<ChargedBuffer<AxtEnvelopeRecord>>,
    charges: ChargedBuffer<AllocationCharge>,
}

impl PreparedSignedBlockSignaturesDecode {
    /// Decode one complete charged SignedBlockWire into the caller's immutable shell.
    /// The original input, control, table spans, table backing and prepared leaves all
    /// draw on the same pool. Transaction contents and nested output/map allocations
    /// still have their own decoder obligations.
    ///
    /// # Errors
    /// A foreign owner, any canonical decoding failure or original allocation refusal.
    pub fn decode_shared_wire(
        &mut self,
        input: &ChargedBuffer<u8>,
        shell: ReservedSharedSignedBlock,
    ) -> Result<SharedSignedBlock, PreparedSignatureBlockError> {
        if !input.belongs_to(&self.budget) || !shell.belongs_to(&self.budget) {
            return Err(PreparedSignatureBlockError::Source);
        }
        let wire = input.as_slice();
        let span = SequenceSpan {
            start: 0,
            end: wire.len(),
        };
        crate::block::prepared_source::with_borrow(wire, || {
            match self.decode_borrowed(
                input,
                span,
                norito::canonical_decode_limits(wire.len()),
                ResultOverlap::Serial,
                Some(shell),
            )? {
                Decoded::Shared(block) => Ok(block),
                Decoded::Owned(_) => Err(PreparedSignatureBlockError::Source),
            }
        })
    }
}

fn storage(error: ChargedBufferError) -> DecodeIntoError<FieldFailure> {
    DecodeIntoError::Destination(FieldFailure::Table(error))
}

impl Tables {
    pub(super) fn new(
        budget: &AllocationBudget,
        shell: ReservedSharedSignedBlock,
    ) -> Result<Self, ChargedBufferError> {
        Ok(Self {
            budget: budget.clone(),
            shell,
            entries: None,
            outputs: None,
            tree: None,
            envelopes: None,
            charges: ChargedBuffer::new(4, budget)?,
        })
    }

    pub(super) fn seal(self, block: SignedBlock) -> SharedSignedBlock {
        self.shell.initialize_with_tables(block, self.charges)
    }

    fn sequence<T>(
        &self,
        field: CanonicalField<'_, Vec<T>>,
    ) -> Result<ChargedBuffer<T>, DecodeIntoError<FieldFailure>>
    where
        T: for<'de> DeserializePayload<'de> + SerializePayload,
    {
        field.with_payload(|bytes| {
            let source =
                ChargedElementSequence::try_from_payload(bytes, &self.budget).map_err(|error| {
                    match error {
                        SequenceAdmissionError::Codec(error) => DecodeIntoError::Codec(error),
                        SequenceAdmissionError::Allocation(error) => storage(error),
                    }
                })?;
            let entries = source.as_prepared();
            if entries.used() != bytes.len() {
                return Err(norito::Error::LengthMismatch.into());
            }
            let mut values: Option<ChargedBuffer<T>> = None;
            entries.decode_elements::<T, FieldFailure>(|_, child| {
                // decode_elements charges logical sequence storage before visiting
                // its first child. Admit the physical backing before decoding it.
                let target = match &mut values {
                    Some(target) => target,
                    None => values
                        .insert(ChargedBuffer::new(entries.len(), &self.budget).map_err(storage)?),
                };
                target.push_reserved(child.decode_owned()?);
                Ok(())
            })?;
            match values {
                Some(buffer) => Ok(buffer),
                None => ChargedBuffer::new(0, &self.budget).map_err(storage),
            }
        })
    }

    // Keep the complete owner while later fields can still refuse. Only the
    // enclosing Fields may install into these empty slots, before comparison.
    pub(super) fn entries(
        &mut self,
        field: CanonicalField<'_, Vec<TransactionEntrypoint>>,
    ) -> Result<Vec<TransactionEntrypoint>, DecodeIntoError<FieldFailure>> {
        self.entries = Some(self.sequence(field)?);
        Ok(Vec::new())
    }

    fn outputs(
        &mut self,
        field: CanonicalField<'_, Vec<ExecutionOutputV1>>,
    ) -> Result<Vec<ExecutionOutputV1>, DecodeIntoError<FieldFailure>> {
        self.outputs = Some(self.sequence(field)?);
        Ok(Vec::new())
    }

    fn output_tree(
        &mut self,
        field: CanonicalField<'_, MerkleTree<ExecutionOutputV1>>,
    ) -> Result<MerkleTree<ExecutionOutputV1>, DecodeIntoError<FieldFailure>> {
        self.tree = Some(field.with_payload(|bytes| {
            ChargedMerkleTree::decode_payload(bytes, &self.budget).map_err(|error| match error {
                DecodeIntoError::Codec(error) => DecodeIntoError::Codec(error),
                DecodeIntoError::Destination(error) => storage(error),
            })
        })?);
        Ok(MerkleTree::default())
    }

    fn envelopes(
        &mut self,
        field: CanonicalField<'_, Vec<AxtEnvelopeRecord>>,
    ) -> Result<Vec<AxtEnvelopeRecord>, DecodeIntoError<FieldFailure>> {
        self.envelopes = Some(self.sequence(field)?);
        Ok(Vec::new())
    }

    pub(super) fn result(
        &mut self,
        field: CanonicalField<'_, BlockResult>,
    ) -> Result<BlockResult, DecodeIntoError<FieldFailure>> {
        field.with_payload(|bytes| {
            let (
                (
                    outputs,
                    output_merkle,
                    committed_fragment_count,
                    fastpq_transcripts,
                    axt_envelopes,
                    axt_policy_snapshot,
                    axt_transitioned_dataspaces,
                ),
                used,
            ) = BlockResult::decode_fields(bytes, self)?;
            if used != bytes.len() {
                return Err(norito::Error::LengthMismatch.into());
            }
            Ok(BlockResult {
                outputs,
                output_merkle,
                committed_fragment_count,
                fastpq_transcripts,
                axt_envelopes,
                axt_policy_snapshot,
                axt_transitioned_dataspaces,
                lifecycle_custody: Default::default(),
            })
        })
    }
}

impl FieldDestination for Tables {
    type Error = FieldFailure;
}

macro_rules! result_field {
    ($index:literal, $ty:ty, $read:expr) => {
        impl DecodeField<$index, $ty> for Tables {
            type Value = $ty;
            fn decode_field(
                &mut self,
                field: CanonicalField<'_, $ty>,
            ) -> Result<Self::Value, DecodeIntoError<Self::Error>> {
                ($read)(self, field)
            }
        }
    };
}

fn owned<T>(
    _: &mut Tables,
    field: CanonicalField<'_, T>,
) -> Result<T, DecodeIntoError<FieldFailure>> {
    Ok(field.decode_owned()?)
}

result_field!(0, Vec<ExecutionOutputV1>, Tables::outputs);
result_field!(1, MerkleTree<ExecutionOutputV1>, Tables::output_tree);
result_field!(2, u64, owned);
result_field!(3, BTreeMap<Hash, Vec<TransferTranscript>>, owned);
result_field!(4, Vec<AxtEnvelopeRecord>, Tables::envelopes);
result_field!(5, AxtPolicySnapshot, owned);
result_field!(6, BTreeSet<DataSpaceId>, owned);

// Only Fields owns both the target fields and this ledger. After transfer they
// stay together through reset, canonical comparison, refusal and final sealing.
#[allow(
    unsafe_code,
    reason = "install exact backing directly into a single move-only owner"
)]
impl Fields<'_> {
    pub(super) fn install_entries(&mut self) -> Result<(), DecodeIntoError<FieldFailure>> {
        let Some(tables) = &mut self.tables else {
            return Ok(());
        };
        let DecodedField::Decoded(payload) = &mut self.payload else {
            return Err(norito::Error::LengthMismatch.into());
        };
        if !tables.charges.as_slice().is_empty() {
            return Err(norito::Error::LengthMismatch.into());
        }
        let entries = tables.entries.take().ok_or(norito::Error::LengthMismatch)?;
        // SAFETY: both parts move immediately into self, before any fallible
        // operation. Charges have four prepaid slots. No mutable vector
        // escapes, and the payload drops before the table ledger.
        let (values, charge) = unsafe { entries.into_allocation_parts() };
        payload.external_entrypoints = values;
        tables.charges.push_reserved(charge);
        Ok(())
    }

    pub(super) fn install_results(&mut self) -> Result<(), DecodeIntoError<FieldFailure>> {
        let DecodedField::Decoded(Some(result)) = &mut self.result else {
            return Ok(());
        };
        let tables = self.tables.as_mut().ok_or(norito::Error::LengthMismatch)?;
        if tables.charges.as_slice().len() != 1 {
            return Err(norito::Error::LengthMismatch.into());
        }
        let outputs = tables.outputs.take().ok_or(norito::Error::LengthMismatch)?;
        let tree = tables.tree.take().ok_or(norito::Error::LengthMismatch)?;
        let envelopes = tables
            .envelopes
            .take()
            .ok_or(norito::Error::LengthMismatch)?;
        // SAFETY: as for entries, the remaining three prepaid slots and all
        // empty result slots belong exclusively to self and never resize.
        let (values, charge) = unsafe { outputs.into_allocation_parts() };
        result.outputs = values;
        tables.charges.push_reserved(charge);
        // SAFETY: the complete cache is moved under the same immutable owner.
        let (values, charge) = unsafe { tree.into_allocation_parts() };
        result.output_merkle = values;
        tables.charges.push_reserved(charge);
        // SAFETY: last slot, same move-only original owner and drop order.
        let (values, charge) = unsafe { envelopes.into_allocation_parts() };
        result.axt_envelopes = values;
        tables.charges.push_reserved(charge);
        Ok(())
    }
}
