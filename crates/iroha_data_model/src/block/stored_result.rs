//! Single-write projection of the attached result for durable publication.
//! Keep one ordinary Norito map value on the stack. Its framing is reusable
//! only for another single transfer of exactly the checked shape.

use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

use super::{
    BlockResult, OutputFieldRef, SignedBlock, SignedBlockOutputProjection,
    execution_output::ExecutionOutputV1,
};
use crate::{
    fastpq::{TransferDeltaTranscript, TransferTranscript},
    isi::read_aos_field,
    nexus::{AxtEnvelopeRecord, AxtPolicySnapshot},
};
use iroha_crypto::{Hash, MerkleTree};
use iroha_model_base::topology::DataSpaceId;
use iroha_primitives::numeric::Quantity;
use norito::{
    codec::{Encode, encode_adaptive_into_scratch},
    core::{self as ncore, Encoder, Error, SerializePayload},
};

/// Only the stored result projection can frame this borrowed replacement
/// with the ordinary SignedBlock identity.
impl norito::NoritoSchema for SignedBlockOutputProjection<'_, StoredResult<'_>> {
    fn nominal_name() -> String {
        <SignedBlock as norito::NoritoSchema>::nominal_name()
    }

    fn frame_name() -> String {
        <SignedBlock as norito::NoritoSchema>::frame_name()
    }
}

const _: () = assert!(ncore::Header::SIZE.is_multiple_of(align_of::<
    SignedBlockOutputProjection<'static, StoredResult<'static>>,
>()));

/// The seven encoded fields of BlockResult in declaration order.
#[derive(Encode)]
pub(super) struct StoredResult<'a> {
    /// Original order, including all receipts and completions.
    outputs: OutputFieldRef<'a, Vec<ExecutionOutputV1>>,
    /// Retain the ordinary tree encoder and its cache validation.
    output_merkle: OutputFieldRef<'a, MerkleTree<ExecutionOutputV1>>,
    /// Actual committed count, independent of the row count.
    committed_fragment_count: u64,
    /// Original ordered call map, with local framing reuse.
    fastpq_transcripts: Transcripts<'a>,
    /// Original completed envelopes.
    axt_envelopes: OutputFieldRef<'a, Vec<AxtEnvelopeRecord>>,
    /// Original policy snapshot.
    axt_policy_snapshot: OutputFieldRef<'a, AxtPolicySnapshot>,
    /// All transient policy changes.
    axt_transitioned_dataspaces: OutputFieldRef<'a, BTreeSet<DataSpaceId>>,
}

impl<'a> StoredResult<'a> {
    /// Select the optimization only at the root, before entering the stored frame.
    pub(super) fn new(result: &'a BlockResult) -> Self {
        let BlockResult {
            outputs,
            output_merkle,
            committed_fragment_count,
            fastpq_transcripts,
            axt_envelopes,
            axt_policy_snapshot,
            axt_transitioned_dataspaces,
            lifecycle_custody: _,
        } = result;
        Self {
            outputs: OutputFieldRef(outputs),
            output_merkle: OutputFieldRef(output_merkle),
            committed_fragment_count: *committed_fragment_count,
            fastpq_transcripts: Transcripts {
                map: fastpq_transcripts,
                reuse: fastpq_transcripts.len() > 1
                    && ncore::unmetered_encode_root()
                    && ncore::effective_decode_flags().is_none()
                    && !ncore::prepaid_validation_active()
                    && ncore::default_encode_flags() == FLAGS,
            },
            axt_envelopes: OutputFieldRef(axt_envelopes),
            axt_policy_snapshot: OutputFieldRef(axt_policy_snapshot),
            axt_transitioned_dataspaces: OutputFieldRef(axt_transitioned_dataspaces),
        }
    }
}

/// Only minor-zero compact field prefixes and fixed u64 sequence counts.
const FLAGS: u8 = ncore::header_flags::COMPACT_LEN;

/// The map itself establishes unique ascending keys and the exact count.
struct Transcripts<'a> {
    /// Original immutable map.
    map: &'a BTreeMap<Hash, Vec<TransferTranscript>>,
    /// Selected at the outer codec boundary.
    reuse: bool,
}

impl SerializePayload for Transcripts<'_> {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        if !self.reuse
            || ncore::effective_decode_flags().unwrap_or_else(ncore::default_encode_flags) != FLAGS
            || ncore::prepaid_validation_active()
        {
            return self.map.serialize(writer);
        }
        let mut bytes = [0; 1024];
        let Some((_, first)) = self.map.first_key_value() else {
            return self.map.serialize(writer);
        };
        let Some(mut template) = Template::new(first, &mut bytes) else {
            return self.map.serialize(writer);
        };
        let count = u64::try_from(self.map.len()).map_err(|_| Error::LengthMismatch)?;
        ncore::write_seq_len(writer, count)?;
        let mut previous: Option<&Hash> = None;
        for (key, value) in self.map {
            if previous.is_some_and(|last| last >= key) {
                return Err(Error::LengthMismatch);
            }
            previous = Some(key);
            ncore::write_len_prefixed(writer, key)?;
            if let Some(row) = Row::new(value).filter(|row| template.matches(row)) {
                template.write(writer, row)?;
            } else {
                ncore::write_len_prefixed(writer, value)?;
            }
        }
        Ok(())
    }

    fn encoded_len_hint(&self) -> Option<usize> {
        self.map.encoded_len_hint()
    }

    fn encoded_len_exact(&self) -> Option<usize> {
        self.map.encoded_len_exact()
    }
}

/// Every varying field of a single occurrence. No equality on a transaction,
/// account or other identity-bearing model is used to infer its bytes.
struct Row<'a> {
    /// The three independent hash fields in wire order.
    hashes: [&'a Hash; 3],
    /// The committed account bytes, excluding the sequence counts.
    accounts: [&'a [u8]; 2],
    /// The five adjacent quantity fields, always written by their typed encoder.
    quantities: [&'a Quantity; 5],
    /// Bytes in the five length-prefixed fields combined.
    width: usize,
    /// Supplies the unchanged asset and both complete sparse witnesses.
    delta: &'a TransferDeltaTranscript,
}

impl<'a> Row<'a> {
    /// In compact V1 a single-limb quantity has ten fixed bytes plus its signed
    /// magnitude. Its outer prefix always takes one byte. Only the sum matters
    /// because the entire group, including all five prefixes, is rewritten.
    fn new(value: &'a [TransferTranscript]) -> Option<Self> {
        let [
            TransferTranscript {
                batch_hash,
                deltas,
                authority_digest,
                poseidon_preimage_digest: Some(digest),
            },
        ] = value
        else {
            return None;
        };
        let [delta] = deltas.as_slice() else {
            return None;
        };
        let TransferDeltaTranscript {
            from_account,
            to_account,
            asset_definition: _,
            amount,
            from_balance_before,
            from_balance_after,
            to_balance_before,
            to_balance_after,
            from_smt_witness,
            to_smt_witness,
        } = delta;
        for witness in [from_smt_witness, to_smt_witness] {
            if !witness.path_bits.is_empty() || !witness.siblings.is_empty() {
                return None;
            }
        }
        let quantities = [
            amount,
            from_balance_before,
            from_balance_after,
            to_balance_before,
            to_balance_after,
        ];
        let mut width = 0;
        for quantity in quantities {
            let mantissa = quantity.mantissa();
            mantissa.try_to_u64()?;
            width += 11 + mantissa.twos_byte_len();
        }
        Some(Self {
            hashes: [batch_hash, authority_digest, digest],
            accounts: [
                from_account.id_bytes().as_ref(),
                to_account.id_bytes().as_ref(),
            ],
            quantities,
            width,
            delta,
        })
    }
}

/// Offsets inside the original encoded map value, never the enclosing frame.
struct Template<'a, 'b> {
    /// Immutable fields that must agree on every hit.
    first: &'a TransferDeltaTranscript,
    /// One complete scratch value including its vector count.
    bytes: &'b mut [u8],
    /// Batch, authority and Poseidon digests.
    hashes: [Range<usize>; 3],
    /// Source and destination without their counts.
    accounts: [Range<usize>; 2],
    /// The replaced sequence of five framed quantities.
    quantities: Range<usize>,
}

/// Read an actual compact field, retaining its bare extent in the original buffer.
fn field(bytes: &[u8], at: &mut usize) -> Option<Range<usize>> {
    let len = read_aos_field(bytes, at, FLAGS).ok()?.len();
    Some(*at - len..*at)
}

impl<'a, 'b> Template<'a, 'b> {
    /// Locate each replacement in the generated encoding. Reject an unsupported
    /// layout or oversized sample before emitting the map count. All offsets
    /// refer to bytes produced here, never to supplied proposal bytes.
    fn new(first: &'a Vec<TransferTranscript>, scratch: &'b mut [u8]) -> Option<Self> {
        let row = Row::new(first)?;
        let used = encode_adaptive_into_scratch(first, scratch).ok()??;
        let bytes = scratch.get_mut(..used)?;
        let mut at = size_of::<u64>();
        let entry = field(bytes, &mut at)?;
        if at != used {
            return None;
        }
        let mut at = entry.start;
        let batch = field(bytes, &mut at)?;
        let deltas = field(bytes, &mut at)?;
        let authority = field(bytes, &mut at)?;
        let poseidon = field(bytes, &mut at)?;
        if at != entry.end || bytes.get(poseidon.start) != Some(&1) {
            return None;
        }
        let mut at = poseidon.start + 1;
        let digest = field(bytes, &mut at)?;
        if at != poseidon.end {
            return None;
        }
        let hashes = [batch, authority, digest];
        for (range, hash) in hashes.iter().zip(row.hashes) {
            if bytes.get(range.clone())? != hash.as_ref().as_slice() {
                return None;
            }
        }
        let mut at = deltas.start + size_of::<u64>();
        let delta = field(bytes, &mut at)?;
        if at != deltas.end {
            return None;
        }
        let mut at = delta.start;
        let mut accounts = [field(bytes, &mut at)?, field(bytes, &mut at)?];
        for (range, account) in accounts.iter_mut().zip(row.accounts) {
            range.start += size_of::<u64>();
            if bytes.get(range.clone())? != account {
                return None;
            }
        }
        field(bytes, &mut at)?; // Asset definition.
        let start = at;
        for _ in row.quantities {
            field(bytes, &mut at)?;
        }
        if at - start != row.width {
            return None;
        }
        Some(Self {
            first: row.delta,
            bytes,
            hashes,
            accounts,
            quantities: start..at,
        })
    }

    /// AssetDefinitionId encodes only the UUID. TransferSmtWitness derives
    /// structural equality over both roots, path bits and every sibling.
    fn matches(&self, row: &Row<'_>) -> bool {
        row.width == self.quantities.len()
            && row.delta.asset_definition.aid_bytes() == self.first.asset_definition.aid_bytes()
            && row.delta.from_smt_witness == self.first.from_smt_witness
            && row.delta.to_smt_witness == self.first.to_smt_witness
    }

    /// Write the full value in order. Even the batch hash comes from the
    /// transcript itself, independently of the map key.
    fn write(&mut self, writer: &mut Encoder<'_>, row: Row<'_>) -> Result<(), Error> {
        for (range, hash) in self.hashes.iter().zip(row.hashes) {
            self.bytes[range.clone()].copy_from_slice(hash.as_ref());
        }
        for (range, account) in self.accounts.iter().zip(row.accounts) {
            self.bytes[range.clone()].copy_from_slice(account);
        }
        ncore::write_len(writer, self.bytes.len() as u64)?;
        writer.write_all(&self.bytes[..self.quantities.start])?;
        for quantity in row.quantities {
            ncore::write_len_prefixed(writer, quantity)?;
        }
        writer.write_all(&self.bytes[self.quantities.end..])?;
        #[cfg(test)]
        tests::TEMPLATE_WRITES.set(tests::TEMPLATE_WRITES.get() + 1);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
