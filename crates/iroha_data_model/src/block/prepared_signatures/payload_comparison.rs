//! Compare consecutive ranges of an already decoded transaction sequence.
//! The caller owns the canonical field walk, the sequence count and every
//! error. Only the original bytes of a successfully compared range can be
//! forwarded to its enclosing frame. No decoded graph is copied or cached.

use std::sync::{Arc, LazyLock};

use super::{
    AllocationBudget, BlockPayload, OutputFieldRef, SerializePayload, Wire, parent_result,
};
use crate::{
    account::address::{ChainDiscriminantGuard, chain_discriminant},
    asset::instructions::TransferAsset,
    block::{BlockExecutionContextBundle, BlockHeader, SignedBlock, SignedBlockOutputCandidate},
    consensus::{FinalizedGlobalThresholdBeaconPulseV1, NposConsensusEffects},
    da::{
        commitment::{DaCommitmentBundle, DaProofPolicyBundle},
        pin_intent::DaPinIntentBundle,
    },
    isi::{InstructionRegistry, installed_instruction_registry, transfer::TransferBox},
    transaction::{Executable, TransactionEntrypoint},
};
use norito::core::{self, DecodeBudgetContext, EncodeValueDepthGuard, Encoder};

/// Threads that may join one caller. Each holds one process-wide counter slot.
const HELPERS: usize = 7;

// Readers and append share these slots. A busy slot leaves its range to the
// caller. They cannot compete with either the original reader or the
// independent result decoder. A published parent has two decoders at once, so
// there are slots for the helpers of both. An append at the same moment can
// still take some; those ranges stay with their caller.
static WORKERS: LazyLock<AllocationBudget> = LazyLock::new(|| {
    AllocationBudget::new(2 * HELPERS * DecodeBudgetContext::allocation_layout().size())
});

const MIN_BYTES: usize = 128 * 1024;
const MIN_ENTRIES: usize = 256;

#[derive(norito::codec::Encode)]
struct Payload<'a> {
    header: OutputFieldRef<'a, BlockHeader>,
    external_entrypoints: Entries<'a>,
    da_commitments: OutputFieldRef<'a, Option<DaCommitmentBundle>>,
    da_proof_policies: OutputFieldRef<'a, Option<DaProofPolicyBundle>>,
    da_pin_intents: OutputFieldRef<'a, Option<DaPinIntentBundle>>,
    npos_consensus_effects: OutputFieldRef<'a, Option<NposConsensusEffects>>,
    global_beacon_pulse: OutputFieldRef<'a, Option<FinalizedGlobalThresholdBeaconPulseV1>>,
    execution_context: OutputFieldRef<'a, Option<BlockExecutionContextBundle>>,
}

pub(super) fn with_entries<R>(
    source: &BlockPayload,
    original: Option<&[u8]>,
    write: impl FnOnce(&dyn SerializePayload) -> R,
) -> R {
    let Some(bytes) = original.filter(|_| {
        core::at_encode_value_root()
            && !core::encode_work_accounting_active()
            && core::effective_decode_flags() == Some(core::header_flags::COMPACT_LEN)
    }) else {
        return write(source);
    };
    match projected(source, bytes) {
        Some(payload) => write(&payload),
        None => write(source),
    }
}

// A scheduling hint only. Both the SignedBlock and the BlockPayload generated
// writers still compare their own field lengths, contents and trailing fields.
fn split_field(input: &[u8]) -> Option<(&[u8], &[u8])> {
    let flags = core::header_flags::COMPACT_LEN;
    let (len, prefix) = core::inspect_raw_len_from_slice_with_flags(input, flags).ok()?;
    input.get(prefix..)?.split_at_checked(len)
}

fn second_field(input: &[u8]) -> Option<&[u8]> {
    let (_, rest) = split_field(input)?;
    Some(split_field(rest)?.0)
}

// Both comparisons use the same generated four-field writer. Ordinary
// verification also needs the frame identity of the original SignedBlock.
impl norito::NoritoSchema for Wire<'_> {
    fn nominal_name() -> String {
        <SignedBlock as norito::NoritoSchema>::nominal_name()
    }

    fn frame_name() -> String {
        <SignedBlock as norito::NoritoSchema>::frame_name()
    }
}

// A probe borrows only the supplied frame and immutable payload. Neither
// the field boundaries nor any candidate bytes establish a match.
fn frame_probe<'a>(payload: &'a BlockPayload, frame: &'a [u8]) -> Option<(Payload<'a>, &'a [u8])> {
    if payload.external_entrypoints.len() < MIN_ENTRIES
        || frame.len() < MIN_BYTES
        || !core::unmetered_encode_root()
        || core::effective_decode_flags().is_some()
        || core::default_encode_flags() != core::header_flags::COMPACT_LEN
        || frame.get(core::Header::SIZE - 1) != Some(&core::header_flags::COMPACT_LEN)
    {
        return None;
    }
    let (_, rest) = split_field(frame.get(core::Header::SIZE..)?)?;
    let (body, tail) = split_field(rest)?;
    Some((projected(payload, second_field(body)?)?, tail))
}

impl SignedBlock {
    /// Compare an unexecuted proposal while helpers share its long transfer
    /// sequence. The caller already checked that result and certificate are
    /// absent. `None` leaves the ordinary traversal to the caller.
    pub(in crate::block) fn split_resultless_match(
        &self,
        wire: &[u8],
    ) -> Option<Result<bool, norito::Error>> {
        let frame = wire.strip_prefix(&[Self::WIRE_VERSION])?;
        let (payload, _) = frame_probe(&self.payload, frame)?;
        let proposal = SignedBlockOutputCandidate {
            signatures: OutputFieldRef(&self.signatures),
            payload: OutputFieldRef(&payload),
            result: None,
            commit_certificate: None,
        };
        Some(Self::matches_proposal_wire(&proposal, wire, || {
            self.checked_raw_resultless_payload_len()
        }))
    }

    /// Compare the original proposal at append. Without a lane merge its
    /// entire payload is unchanged. Write both absent options explicitly,
    /// even though the execution now has a result and a certificate.
    pub(crate) fn matches_publication_proposal_wire(
        &self,
        wire: &[u8],
    ) -> Result<bool, norito::Error> {
        if self.lane_merge().is_none()
            && let Some(frame) = wire.strip_prefix(&[Self::WIRE_VERSION])
            && let Some((payload, _)) = frame_probe(&self.payload, frame)
        {
            let proposal = SignedBlockOutputCandidate {
                signatures: OutputFieldRef(&self.signatures),
                payload: OutputFieldRef(&payload),
                result: None,
                commit_certificate: None,
            };
            // Keep the complete frame comparison and its original size/error
            // preflight. On a mismatch the supplied frame has no size authority.
            return Self::matches_proposal_wire(&proposal, wire, || {
                crate::block::proposal::Proposal::new(self)?.checked_payload_len()
            });
        }
        self.matches_original_proposal_wire(wire)
    }
}

/// Compare a complete ordinary frame with a decoded or independently held block.
/// The proposal at output attachment still has absent result and certificate
/// fields. Finality measurements must match those fields on the actual block.
/// No caller lends decode credit. Keep the original full-frame comparator and
/// its error precedence even when the entry sequence can split.
pub(crate) fn verify_ordinary_frame(
    block: &SignedBlock,
    frame: &[u8],
) -> Result<(), norito::Error> {
    let SignedBlock {
        signatures,
        payload,
        result,
        commit_certificate,
    } = block;
    let Some((probe, tail)) = frame_probe(payload, frame) else {
        return norito::verify_exact_canonical_frame(block, frame);
    };
    let result_bytes = split_field(tail).map(|(bytes, _)| bytes);
    parent_result::compare_with_payload(result_bytes, result, |result| {
        let stored = Wire {
            signatures: OutputFieldRef(signatures),
            payload: OutputFieldRef(&probe),
            result: OutputFieldRef(result),
            commit_certificate: OutputFieldRef(commit_certificate),
        };
        norito::verify_exact_canonical_frame(&stored, frame)
    })
}

fn projected<'a>(source: &'a BlockPayload, bytes: &'a [u8]) -> Option<Payload<'a>> {
    if bytes.len() < MIN_BYTES
        || source.external_entrypoints.len() < MIN_ENTRIES
        || !source.external_entrypoints.iter().all(closed_transfer)
    {
        return None;
    }
    let BlockPayload {
        header,
        external_entrypoints,
        da_commitments,
        da_proof_policies,
        da_pin_intents,
        npos_consensus_effects,
        global_beacon_pulse,
        execution_context,
    } = source;
    Some(Payload {
        header: OutputFieldRef(header),
        external_entrypoints: Entries {
            values: external_entrypoints,
            bytes,
        },
        da_commitments: OutputFieldRef(da_commitments),
        da_proof_policies: OutputFieldRef(da_proof_policies),
        da_pin_intents: OutputFieldRef(da_pin_intents),
        npos_consensus_effects: OutputFieldRef(npos_consensus_effects),
        global_beacon_pulse: OutputFieldRef(global_beacon_pulse),
        execution_context: OutputFieldRef(execution_context),
    })
}

struct Entries<'a> {
    values: &'a Vec<TransactionEntrypoint>,
    bytes: &'a [u8],
}

// Vec<TransactionEntrypoint> writes the sequence count followed by exactly
// these framed elements. Every range uses the same typed child writers.
struct Elements<'a>(&'a [TransactionEntrypoint]);

impl SerializePayload for Elements<'_> {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), norito::Error> {
        for entry in self.0 {
            core::write_len_prefixed(writer, entry)?;
        }
        Ok(())
    }
}

pub(in crate::block) fn closed_transfer(entry: &TransactionEntrypoint) -> bool {
    let TransactionEntrypoint::External(tx) = entry else {
        return false;
    };
    let Executable::Instructions(instructions) = tx.instructions() else {
        return false;
    };
    let [instruction] = instructions.as_ref() else {
        return false;
    };
    let value = instruction.as_any();
    tx.attachments().is_none()
        && tx.metadata().is_empty()
        && (value.is::<TransferAsset>()
            || matches!(
                value.downcast_ref::<TransferBox>(),
                Some(TransferBox::Asset(_))
            ))
}

pub(super) fn same_registry(original: &Option<Arc<InstructionRegistry>>) -> bool {
    match (original, installed_instruction_registry()) {
        (None, None) => true,
        (Some(original), Some(current)) => Arc::ptr_eq(original, &current),
        _ => false,
    }
}

impl SerializePayload for Entries<'_> {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), norito::Error> {
        #[cfg(test)]
        if let Some(pool) = FRAME_WORKER.take() {
            return self.compare(writer, &pool);
        }
        self.compare(writer, &WORKERS)
    }
}

/// Consecutive elements and the source bytes that should spell them.
type Part<'a> = (&'a [TransactionEntrypoint], &'a [u8]);

impl<'a> Entries<'a> {
    // Inspect only for scheduling. DecodeField already admitted and decoded
    // the complete vector. The caller compares these same prefixes anew.
    fn ranges(&self) -> Option<Vec<Part<'a>>> {
        let (count, width) = core::inspect_raw_seq_len_slice(self.bytes).ok()?;
        if count != self.values.len() {
            return None;
        }
        let mut rest = self.bytes.get(width..)?;
        let share = count.div_ceil(HELPERS + 1).max(1);
        let mut ranges = Vec::with_capacity(HELPERS + 1);
        for values in self.values.chunks(share) {
            let mut after = rest;
            for _ in values {
                let (len, prefix) = core::inspect_raw_len_from_slice_with_flags(
                    after,
                    core::header_flags::COMPACT_LEN,
                )
                .ok()?;
                after = after.get(prefix.checked_add(len)?..)?;
            }
            ranges.push((values, &rest[..rest.len() - after.len()]));
            rest = after;
        }
        Some(ranges)
    }

    fn compare(
        &self,
        writer: &mut Encoder<'_>,
        pool: &AllocationBudget,
    ) -> Result<(), norito::Error> {
        if core::encode_work_accounting_active()
            || core::effective_decode_flags() != Some(core::header_flags::COMPACT_LEN)
        {
            return self.values.serialize(writer);
        }
        let Some(ranges) = self.ranges() else {
            return self.values.serialize(writer);
        };
        let Some(((first, _), later)) = ranges.split_first() else {
            return self.values.serialize(writer);
        };
        // The prepared comparator has private counters to debit. Ordinary
        // frame comparison has no decode scope and must not create one. Keep
        // exactly the same worker slots occupied through the join in both modes.
        let limits = core::active_decode_limits_remaining();
        let jobs: Vec<_> = later
            .iter()
            .map(|(values, bytes)| {
                let credit = match limits {
                    Some(limits) => DecodeBudgetContext::try_new_owned(limits, pool)
                        .ok()
                        .map(|charges| (Some(charges), None)),
                    None => pool
                        .try_reserve(DecodeBudgetContext::allocation_layout())
                        .ok()
                        .map(|slot| (None, Some(slot))),
                };
                (*values, *bytes, credit)
            })
            .collect();
        if jobs.iter().all(|(_, _, credit)| credit.is_none()) {
            return self.values.serialize(writer);
        }
        let chain = chain_discriminant();
        let registry = &installed_instruction_registry();
        std::thread::scope(|scope| {
            let mut running = Vec::with_capacity(jobs.len());
            for (values, bytes, credit) in &jobs {
                let job = credit.as_ref().and_then(|(charges, _)| {
                    std::thread::Builder::new()
                        .stack_size(16 * 1024 * 1024)
                        .spawn_scoped(scope, move || {
                            let _chain = ChainDiscriminantGuard::enter(chain);
                            let compare = || {
                                // Recreate the enclosing derived Wire and Payload levels.
                                let _wire = EncodeValueDepthGuard::enter()?;
                                let _payload = EncodeValueDepthGuard::enter()?;
                                norito::codec::verify_exact_payload(&Elements(values), bytes)
                            };
                            same_registry(registry)
                                && match charges {
                                    Some(charges) => charges.with(compare),
                                    None => compare(),
                                }
                                .is_ok()
                                && same_registry(registry)
                        })
                        .ok()
                });
                running.push(job);
            }
            let prefix = (|| {
                core::write_seq_len(
                    writer,
                    u64::try_from(self.values.len()).map_err(|_| norito::Error::LengthMismatch)?,
                )?;
                Elements(first).serialize(writer)
            })();
            // Join every helper before the first error can return.
            let matched: Vec<_> = running
                .into_iter()
                // A helper panic is a miss: the caller retries that range at its serial position, which keeps
                // every earlier error first and repeats any panic that depends on the data.
                .map(|job| job.is_some_and(|job| job.join().unwrap_or(false)))
                .collect();
            prefix?;
            for ((values, bytes, credit), matched) in jobs.iter().zip(matched) {
                // The original private counters advance only at this position.
                // A miss retries only its original range under those counters.
                if matched
                    && same_registry(registry)
                    && credit
                        .as_ref()
                        .and_then(|(charges, _)| charges.as_ref())
                        .is_none_or(|charges| charges.charge_to_active().is_ok())
                {
                    #[cfg(test)]
                    EXACT_RANGES.set(EXACT_RANGES.get() + 1);
                    writer.write_all(bytes)?;
                } else {
                    Elements(values).serialize(writer)?;
                }
            }
            Ok(())
        })
    }
}

#[cfg(test)]
thread_local! {
    static EXACT_RANGES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    // Give one full-frame comparison its own slot so another test cannot
    // consume the process-wide reservation. Admission and matching are unchanged.
    static FRAME_WORKER: std::cell::Cell<Option<AllocationBudget>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::{
        AccountId, AssetId, NetworkId,
        asset::AssetDefinitionId,
        isi::Transfer,
        transaction::{FeePaymentIntent, TransactionBuilder},
    };
    use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
    use iroha_model_base::domain::DomainId;
    use norito::{codec::Encode, core::DecodeFlagsGuard};

    pub(in crate::block::prepared_signatures) fn transfer(quantity: u32) -> TransactionEntrypoint {
        let key = KeyPair::from_seed(vec![13; 32], Algorithm::Ed25519);
        let authority = AccountId::new(key.public_key().clone());
        let recipient = KeyPair::from_seed(vec![14; 32], Algorithm::Ed25519);
        let network = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
            b"payload comparison",
        )));
        let asset = AssetDefinitionId::derive_from_components(
            DomainId::try_new("payment", "universal").unwrap(),
            "rose".parse().unwrap(),
        );
        let instruction = Transfer::asset_quantity(
            AssetId::of(asset, authority.clone()),
            quantity,
            AccountId::new(recipient.public_key().clone()),
        );
        let mut builder = TransactionBuilder::new(
            network,
            authority,
            FeePaymentIntent::authority(Vec::new(), None),
        );
        builder.set_creation_time(std::time::Duration::from_millis(500));
        TransactionEntrypoint::External(
            builder
                .with_instructions([instruction])
                .sign(key.private_key()),
        )
    }

    // Use the same installed registry as the comparison thread even when
    // the test runner reuses a thread with a local registry override.
    pub(in crate::block::prepared_signatures) fn with_shared_registry(check: fn()) {
        std::thread::Builder::new()
            .stack_size(16 * 1024 * 1024)
            .spawn(move || {
                let _chain = ChainDiscriminantGuard::enter(chain_discriminant());
                check();
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn transaction_ranges_match_original_vector_and_preserve_first_error_and_quota() {
        with_shared_registry(check_transaction_ranges);
    }

    fn check_transaction_ranges() {
        struct Probe<'a>(Entries<'a>, &'a AllocationBudget);
        impl SerializePayload for Probe<'_> {
            fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), norito::Error> {
                self.0.compare(writer, self.1)
            }
        }
        let mut rows = vec![transfer(1); 9];
        rows[4] = transfer(2);
        let bytes = rows.encode();
        // Production has just decoded these instructions. Initialize the
        // shared registry before observing a comparison hit in this test too.
        let (decoded, used) =
            core::decode_field_canonical::<Vec<TransactionEntrypoint>>(&bytes).unwrap();
        assert_eq!(used, bytes.len());
        assert_eq!(decoded, rows);
        let slot = DecodeBudgetContext::allocation_layout().size();
        let available = AllocationBudget::new(HELPERS * slot);
        let single = AllocationBudget::new(slot);
        let busy = AllocationBudget::new(0);
        let run = |source: &[u8], expected: &[u8], pool: &AllocationBudget| {
            EXACT_RANGES.set(0);
            let _layout = DecodeFlagsGuard::enter(core::default_encode_flags());
            let _wire = EncodeValueDepthGuard::enter().unwrap();
            let _payload = EncodeValueDepthGuard::enter().unwrap();
            DecodeBudgetContext::new(norito::canonical_decode_limits(bytes.len())).with(|| {
                let entries = Entries {
                    values: &rows,
                    bytes: source,
                };
                let result = norito::codec::verify_exact_payload(&Probe(entries, pool), expected);
                assert_eq!(pool.reserved_bytes(), 0);
                (
                    result.map_err(|err| err.to_string()),
                    core::active_decode_limits_remaining(),
                )
            })
        };
        let serial = run(&bytes, &bytes, &busy);
        assert!(serial.0.is_ok());
        assert_eq!(EXACT_RANGES.get(), 0);
        // Nine rows make five ranges, so four helpers have work.
        assert_eq!(run(&bytes, &bytes, &available), serial);
        assert_eq!(EXACT_RANGES.get(), 4);
        assert_eq!(run(&bytes, &bytes, &single), serial);
        assert_eq!(EXACT_RANGES.get(), 1);
        // A damaged last byte leaves the three ranges before it intact.
        for (position, hits) in [(0, 0), (8, 0), (bytes.len() - 1, 3)] {
            let mut changed = bytes.clone();
            changed[position] ^= 1;
            let refused = run(&changed, &changed, &busy);
            assert!(refused.0.is_err());
            assert_eq!(run(&changed, &changed, &available), refused);
            assert_eq!(EXACT_RANGES.get(), hits);
        }
        // Damage in any row, alone or before another, keeps the serial result.
        let plan = {
            let _flags = DecodeFlagsGuard::enter(core::header_flags::COMPACT_LEN);
            core::plan_binary_sequence(&bytes, core::header_flags::COMPACT_LEN).unwrap()
        };
        for first in 0..rows.len() {
            for second in first..rows.len() {
                let mut changed = bytes.clone();
                changed[plan.spans[first].start + 40] ^= 1;
                changed[plan.spans[second].end - 1] ^= 1;
                let refused = run(&changed, &changed, &busy);
                assert!(refused.0.is_err());
                assert_eq!(run(&changed, &changed, &available), refused);
                assert_eq!(run(&changed, &changed, &single), refused);
            }
        }
        // A malformed first length stops the prefix before the suffix is due.
        let mut wrong = bytes.clone();
        wrong[8..18].fill(0x80);
        let first_error = run(&bytes, &wrong, &busy);
        assert!(first_error.0.is_err());
        assert_eq!(run(&bytes, &wrong, &available), first_error);
        assert_eq!(EXACT_RANGES.get(), 0);
        // A raw byte difference is sticky even while the writer continues.
        wrong.clone_from(&bytes);
        wrong[16] ^= 1;
        let sticky = run(&bytes, &wrong, &busy);
        assert!(sticky.0.is_err());
        assert_eq!(run(&bytes, &wrong, &available), sticky);
        assert_eq!(run(&bytes[..bytes.len() - 1], &bytes, &available), serial);
        assert_eq!(EXACT_RANGES.get(), 0);
        assert!(!same_registry(&Some(Arc::new(InstructionRegistry::new()))));
    }

    #[cfg(feature = "transparent_api")]
    #[test]
    fn prepared_payload_comparison_roundtrips_original_span_and_keeps_enclosing_limits() {
        with_shared_registry(check_prepared_payload);
    }

    #[cfg(feature = "transparent_api")]
    fn check_prepared_payload() {
        use super::super::{PreparedSignedBlockSignaturesDecode, SequenceSpan};
        use iroha_allocation::ChargedBuffer;

        let worker = AllocationBudget::new(DecodeBudgetContext::allocation_layout().size());
        let mut block = crate::block::output_test_support::proposal(1);
        let log = block.payload.external_entrypoints.pop().unwrap();
        assert!(!closed_transfer(&log));
        block.payload.external_entrypoints = vec![transfer(7); 513];
        block.payload.external_entrypoints[256] = transfer(17);
        for mixed in [false, true] {
            if mixed {
                block.payload.external_entrypoints[512] = log.clone();
            }
            let wire = block.encode_wire().unwrap();
            assert!(wire.len() > 128 * 1024);
            let pool = AllocationBudget::new(wire.len() + 1024 * 1024);
            let mut original = ChargedBuffer::new(wire.len() + 9, &pool).unwrap();
            original.append(&[42; 7]).unwrap();
            original.append(&wire).unwrap();
            original.append(&[43; 2]).unwrap();
            let span = SequenceSpan {
                start: 7,
                end: 7 + wire.len(),
            };
            let limits = norito::canonical_decode_limits(wire.len());
            let mut decoder = PreparedSignedBlockSignaturesDecode::new(&pool).unwrap();
            EXACT_RANGES.set(0);
            FRAME_WORKER.set(Some(worker.clone()));
            let decoded = decoder.decode(&original, span, limits).unwrap();
            assert!(installed_instruction_registry().is_some());
            assert_eq!(FRAME_WORKER.take().is_none(), !mixed);
            assert_eq!(worker.reserved_bytes(), 0);
            assert_eq!(EXACT_RANGES.get(), usize::from(!mixed));
            assert_eq!(decoded.encode_wire().unwrap(), wire);
            EXACT_RANGES.set(0);
            let retried =
                core::with_decode_limits_scope(limits, || decoder.decode(&original, span, limits))
                    .unwrap();
            assert_eq!(EXACT_RANGES.get(), 0);
            assert!(decoded.same_signature_custody(&retried));
            assert_eq!(retried.encode_wire().unwrap(), wire);
        }
    }

    #[cfg(feature = "transparent_api")]
    #[test]
    fn ordinary_parent_compares_cold_and_resident_frames_and_preserves_scoped_work() {
        with_shared_registry(check_ordinary_parent);
    }

    #[cfg(feature = "transparent_api")]
    fn signed_parent() -> SignedBlock {
        use crate::block::{
            CommitCertificate, builder::BlockBuilder, output_test_support as fixture,
        };

        let mut builder = BlockBuilder::new(fixture::proposal(0).header());
        let key = KeyPair::from_seed(vec![13; 32], Algorithm::Ed25519);
        // A cold test process must initialize the real registry before cache
        // observation, since a changed registry intentionally loses its witness.
        // Each result needs its own execution call. Distinct amounts also
        // exercise different framed lengths on both sides of the split.
        for units in 1..=513 {
            let (entry, _) =
                core::decode_field_canonical::<TransactionEntrypoint>(&transfer(units).encode())
                    .unwrap();
            let TransactionEntrypoint::External(tx) = entry else {
                unreachable!();
            };
            builder.push_transaction(tx);
        }
        let mut block = builder.build_with_signature(0, key.private_key());
        fixture::install_network(&mut block, vec![Ok(Vec::new()); 513]).unwrap();
        block.set_commit_certificate(Some(CommitCertificate::from_untrusted_parts(
            vec![1],
            vec![2],
            vec![3],
            vec![4],
        )));
        block
    }

    #[cfg(feature = "transparent_api")]
    #[test]
    fn output_attachment_compares_the_whole_proposal_before_lending_its_payload() {
        with_shared_registry(|| {
            use crate::block::{SetExecutionOutputsError, output_test_support as fixture};

            let original = signed_parent();
            let proposal = original.canonical_resultless_proposal().unwrap();
            let wire = proposal.encode_wire().unwrap();
            let worker = AllocationBudget::new(DecodeBudgetContext::allocation_layout().size());
            let install =
                |block: &mut SignedBlock,
                 limits: &crate::block::output_budget::ExecutionOutputLimits| {
                    block.set_execution_outputs_measured(
                        original.execution_outputs().to_vec(),
                        0,
                        Default::default(),
                        vec![],
                        Default::default(),
                        Default::default(),
                        limits,
                        Some(&wire),
                    )
                };
            let expected = original.executed_block_wire_identity().unwrap();
            for (slot, hits) in [(worker.clone(), 1), (AllocationBudget::new(0), 0)] {
                let mut block = proposal.clone();
                FRAME_WORKER.set(Some(slot));
                EXACT_RANGES.set(0);
                assert_eq!(
                    install(&mut block, &fixture::limits()).unwrap(),
                    Some(expected)
                );
                assert!(FRAME_WORKER.take().is_none());
                assert_eq!(EXACT_RANGES.get(), hits);
                assert_eq!(worker.reserved_bytes(), 0);
                assert_eq!(block.executed_block_wire_identity().unwrap(), expected);
            }

            // Even a correctly framed alternative is ineligible on either
            // side of the split. Keep the original graph and its real rows.
            for index in [0, 512] {
                let mut changed = proposal.clone();
                changed.payload.external_entrypoints[index] = transfer(999);
                let other = changed.encode_wire().unwrap();
                FRAME_WORKER.set(Some(worker.clone()));
                assert!(proposal.compared_proposal_payload(&other).is_none());
                assert!(FRAME_WORKER.take().is_none());
                assert_eq!(worker.reserved_bytes(), 0);
            }
            let mut limits = fixture::limits();
            limits.max_executed_wire_bytes = expected.0 - 1;
            limits.max_total_output_bytes = expected.0 - 1;
            limits.max_output_bytes = expected.0 - 1;
            let mut refused = proposal;
            FRAME_WORKER.set(Some(worker.clone()));
            assert_eq!(
                install(&mut refused, &limits),
                Err(SetExecutionOutputsError::ExecutedWireTooLarge {
                    actual: expected.0,
                    limit: expected.0 - 1,
                })
            );
            assert!(FRAME_WORKER.take().is_none());
            assert_eq!(worker.reserved_bytes(), 0);
            assert_eq!(refused.encode_wire().unwrap(), wire);
        });
    }

    #[cfg(feature = "transparent_api")]
    #[test]
    fn unexecuted_proposal_shares_its_complete_comparison() {
        with_shared_registry(|| {
            let executed = signed_parent();
            let proposal = executed.canonical_resultless_proposal().unwrap();
            let wire = proposal.encode_wire().unwrap();
            let slot = DecodeBudgetContext::allocation_layout().size();
            let workers = AllocationBudget::new(HELPERS * slot);
            let check = |bytes: &[u8]| {
                // A caller with its own limits always takes the serial traversal.
                let serial = core::with_decode_limits_scope(
                    core::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 256),
                    || proposal.matches_resultless_proposal_wire(bytes),
                );
                FRAME_WORKER.set(Some(workers.clone()));
                EXACT_RANGES.set(0);
                let shared = proposal.matches_resultless_proposal_wire(bytes);
                drop(FRAME_WORKER.take());
                assert_eq!(workers.reserved_bytes(), 0);
                assert_eq!(
                    shared.as_ref().map_err(ToString::to_string),
                    serial.as_ref().map_err(ToString::to_string)
                );
                (shared.unwrap(), EXACT_RANGES.get())
            };
            assert_eq!(check(&wire), (true, HELPERS));
            for index in [0, 128, 256, 512] {
                let mut other = proposal.clone();
                other.payload.external_entrypoints[index] = transfer(999);
                assert!(!check(&other.encode_wire().unwrap()).0);
            }
            for at in [0, 1, 20, wire.len() / 2, wire.len() - 1] {
                let mut changed = wire.clone();
                changed[at] ^= 1;
                assert!(!check(&changed).0);
            }
            assert!(!check(&wire[..wire.len() - 1]).0);
            let mut trailing = wire.clone();
            trailing.push(0);
            assert!(!check(&trailing).0);
            // Results stay outside a proposal, whatever its payload matches.
            assert!(!executed.matches_resultless_proposal_wire(&wire).unwrap());
        });
    }

    #[cfg(feature = "transparent_api")]
    #[test]
    fn durable_comparison_matches_the_original_signed_proposal_and_preserves_limits() {
        with_shared_registry(|| {
            use crate::{
                block::ExternalExecutionContext, sumeragi_finality::ComparedProposal,
                sumeragi_lanes::SumeragiLaneMergeSection,
            };
            use iroha_model_base::topology::{DataSpaceId, LaneId};

            let mut block = signed_parent();
            let routes = block
                .payload
                .external_entrypoints
                .iter()
                .map(|entry| {
                    ExternalExecutionContext::new(
                        entry.hash(),
                        LaneId::new(7),
                        DataSpaceId::new(99),
                    )
                })
                .collect();
            block.payload.execution_context = Some(BlockExecutionContextBundle::new(routes));
            let original = block.canonical_resultless_proposal().unwrap();
            let wire = original.encode_wire().unwrap();
            let expected = block.encode_wire().unwrap();
            let worker = AllocationBudget::new(DecodeBudgetContext::allocation_layout().size());
            for (slot, hits) in [(worker.clone(), 1), (AllocationBudget::new(0), 0)] {
                FRAME_WORKER.set(Some(slot));
                EXACT_RANGES.set(0);
                let compared = ComparedProposal::compare(&block, &wire).unwrap().unwrap();
                assert_eq!(EXACT_RANGES.get(), hits);
                assert!(FRAME_WORKER.take().is_none());
                assert_eq!(worker.reserved_bytes(), 0);
                assert!(compared.covers_stored_wire(&block));
                let stored = block.canonical_wire_with_proposal(Some(&compared)).unwrap();
                assert_eq!(stored.as_framed(), expected);
            }
            let check = |candidate: &SignedBlock, bytes: &[u8]| {
                let ordinary = candidate.matches_original_proposal_wire(bytes);
                let publication =
                    ComparedProposal::compare(candidate, bytes).map(|value| value.is_some());
                assert_eq!(
                    publication.map_err(|e| e.to_string()),
                    ordinary.map_err(|e| e.to_string())
                );
            };
            // Recompute each alternative frame, including its valid checksum.
            // A matching range can never vouch for the prefix or later fields.
            for index in [0, 512] {
                let mut other = original.clone();
                other.payload.external_entrypoints[index] = transfer(999);
                check(&block, &other.encode_wire().unwrap());
            }
            let mut other = original;
            let context = other.payload.execution_context.as_mut().unwrap();
            context.external[512].routing_plan_digest = Hash::new(b"another route");
            check(&block, &other.encode_wire().unwrap());
            check(&block, &expected);
            check(&block, &wire[..wire.len() - 1]);
            FRAME_WORKER.set(Some(worker));
            core::with_decode_limits_scope(norito::canonical_decode_limits(wire.len()), || {
                check(&block, &wire);
            });
            let refused = core::with_bounded_encode_work(
                core::EncodeWorkLimits {
                    max_frame_bytes: 1,
                    max_byte_visits: 1,
                    max_operations: 1,
                    max_depth: 1,
                },
                || ComparedProposal::compare(&block, &wire),
            );
            assert!(refused.is_err());
            let context = block.payload.execution_context.as_mut().unwrap();
            context.lane_merge = Some(SumeragiLaneMergeSection {
                merges: Vec::new(),
                time_floor_ms: 0,
                merged_count: u32::MAX,
            });
            assert!(block.matches_original_proposal_wire(&wire).is_err());
            check(&block, &wire);
            assert!(FRAME_WORKER.take().is_some());
        });
    }

    #[cfg(feature = "transparent_api")]
    #[test]
    fn ordinary_result_comparison_requires_the_complete_result_and_frame() {
        with_shared_registry(|| {
            use parent_result::{COMPARISON_WORKER, EXACT_COMPARISONS};

            // Exercise the wire comparator alone. Repeating the row lets
            // this test reach the threshold without thousands of signatures.
            let mut block = signed_parent();
            let result = block.result.as_mut().unwrap();
            let row = result.outputs[0].clone();
            result.outputs = vec![row.clone(); 1 + (512 * 1024) / row.encode().len()];
            let wire = block.encode_wire().unwrap();
            let frame = &wire[1..];
            let worker = AllocationBudget::new(DecodeBudgetContext::allocation_layout().size());
            let check = |source: &[u8], slot: &AllocationBudget, hits| {
                let serial = norito::verify_exact_canonical_frame(&block, source);
                COMPARISON_WORKER.set(Some(slot.clone()));
                EXACT_COMPARISONS.set(0);
                let actual = verify_ordinary_frame(&block, source);
                assert_eq!(
                    actual.map_err(|e| e.to_string()),
                    serial.map_err(|e| e.to_string())
                );
                assert!(COMPARISON_WORKER.take().is_none());
                assert_eq!(EXACT_COMPARISONS.get(), hits);
                assert_eq!(slot.reserved_bytes(), 0);
            };
            check(frame, &worker, 1);
            check(frame, &AllocationBudget::new(0), 0);
            let mut changed = block.clone();
            changed.result.as_mut().unwrap().committed_fragment_count ^= 1;
            let other = changed.encode_wire().unwrap();
            assert_eq!(wire.len(), other.len());
            assert!(norito::verify_exact_canonical_frame(&block, &other[1..]).is_err());
            check(&other[1..], &worker, 0);
            // A result match never substitutes for the certificate or checksum.
            let mut damaged = frame.to_vec();
            *damaged.last_mut().unwrap() ^= 1;
            check(&damaged, &worker, 1);
            COMPARISON_WORKER.set(Some(worker));
            core::with_decode_limits_scope(norito::canonical_decode_limits(wire.len()), || {
                verify_ordinary_frame(&block, frame).unwrap();
            });
            assert!(COMPARISON_WORKER.take().is_some());
        });
    }

    #[cfg(feature = "transparent_api")]
    #[test]
    fn separate_wire_measurement_requires_the_original_certificate_and_encoding_scope() {
        with_shared_registry(|| {
            use crate::{block::SharedSignedBlock, sumeragi_finality::MeasuredBlockWire};

            let pool = AllocationBudget::new(8 << 20);
            let block = SharedSignedBlock::reserve(&pool)
                .unwrap()
                .initialize(signed_parent());
            let wire = block.encode_wire().unwrap();
            let expected = block.executed_block_wire_identity().unwrap();
            let worker = AllocationBudget::new(DecodeBudgetContext::allocation_layout().size());
            for (slot, hits) in [(worker.clone(), 1), (AllocationBudget::new(0), 0)] {
                FRAME_WORKER.set(Some(slot));
                EXACT_RANGES.set(0);
                let measured = MeasuredBlockWire::measure(block.clone(), &wire);
                assert!(measured.proposal_identity().is_some());
                assert_eq!(measured.executed_identity().unwrap(), expected);
                assert!(SharedSignedBlock::ptr_eq(measured.block(), &block));
                assert!(FRAME_WORKER.take().is_none());
                assert_eq!(EXACT_RANGES.get(), hits);
                assert_eq!(worker.reserved_bytes(), 0);
            }
            // Changing the certificate preserves both projected identities.
            // Nevertheless no measurement may be taken from this other frame.
            let other = block.as_ref().clone().with_commit_certificate(None);
            assert_eq!(other.executed_block_wire_identity().unwrap(), expected);
            let other_wire = other.encode_wire().unwrap();
            FRAME_WORKER.set(Some(worker.clone()));
            let mismatch = MeasuredBlockWire::measure(block.clone(), &other_wire);
            assert!(mismatch.proposal_identity().is_none());
            assert!(FRAME_WORKER.take().is_none());
            assert_eq!(worker.reserved_bytes(), 0);
            FRAME_WORKER.set(Some(worker));
            let nested =
                core::with_decode_limits_scope(norito::canonical_decode_limits(wire.len()), || {
                    MeasuredBlockWire::measure(block, &wire)
                });
            assert!(nested.proposal_identity().is_none());
            assert!(FRAME_WORKER.take().is_some());
        });
    }

    #[cfg(feature = "transparent_api")]
    fn check_ordinary_parent() {
        use crate::{
            block::{SharedSignedBlock, decode_framed_signed_block},
            sumeragi_finality::ParentWireCache,
        };
        let block = signed_parent();
        let wire = block.encode_wire().unwrap();
        let frame = &wire[1..];
        let pool = AllocationBudget::new(8 << 20);
        let worker = AllocationBudget::new(DecodeBudgetContext::allocation_layout().size());
        let cache = ParentWireCache::default();
        let read = |resident| {
            FRAME_WORKER.set(Some(worker.clone()));
            EXACT_RANGES.set(0);
            let measured = cache
                .decode(
                    SharedSignedBlock::reserve(&pool).unwrap(),
                    &wire,
                    &pool,
                    resident,
                )
                .unwrap();
            assert!(FRAME_WORKER.take().is_none());
            assert_eq!(EXACT_RANGES.get(), 1);
            assert_eq!(worker.reserved_bytes(), 0);
            assert_eq!(measured.block().encode_wire().unwrap(), wire);
            measured.into_block()
        };
        let cold = read(None);
        let reused = read(Some(cold.clone()));
        assert!(SharedSignedBlock::ptr_eq(&cold, &reused));

        // The scheduling ranges supply no authority over the header, skipped
        // fields, transaction vector, result, certificate or the end of frame.
        let outer = &frame[core::Header::SIZE..];
        let entries = second_field(second_field(outer).unwrap()).unwrap();
        let start = entries.as_ptr().addr() - frame.as_ptr().addr();
        for offset in [
            0,
            core::Header::SIZE,
            start,
            start + entries.len() - 1,
            start + entries.len(),
            frame.len() - 1,
        ] {
            let mut changed = frame.to_vec();
            changed[offset] ^= 1;
            let expected = norito::verify_exact_canonical_frame(&block, &changed).unwrap_err();
            let actual = verify_ordinary_frame(&block, &changed).unwrap_err();
            assert_eq!(actual.to_string(), expected.to_string());
        }
        let mut bad_prefix = frame.to_vec();
        bad_prefix[core::Header::SIZE..][..10].fill(0x80);
        assert!(second_field(&bad_prefix[core::Header::SIZE..]).is_none());
        assert!(verify_ordinary_frame(&block, &bad_prefix).is_err());

        EXACT_RANGES.set(0);
        FRAME_WORKER.set(Some(AllocationBudget::new(0)));
        verify_ordinary_frame(&block, frame).unwrap();
        assert!(FRAME_WORKER.take().is_none());
        assert_eq!(EXACT_RANGES.get(), 0);

        FRAME_WORKER.set(Some(worker));
        core::with_decode_limits_scope(norito::canonical_decode_limits(wire.len()), || {
            decode_framed_signed_block(&wire)
        })
        .unwrap();
        core::with_bounded_encode_work(
            core::EncodeWorkLimits {
                max_frame_bytes: 8 << 20,
                max_byte_visits: 128 << 20,
                max_operations: 128 << 20,
                max_depth: 512,
            },
            || verify_ordinary_frame(&block, frame),
        )
        .unwrap();
        let _layout = DecodeFlagsGuard::enter(0);
        verify_ordinary_frame(&block, frame).unwrap();
        assert!(FRAME_WORKER.take().is_some());
        assert_eq!(EXACT_RANGES.get(), 0);
    }
}
