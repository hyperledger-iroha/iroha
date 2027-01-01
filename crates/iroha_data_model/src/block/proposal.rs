//! Borrowed projection of executed lane merges to their original signed proposal.

use super::{execution_context::ExternalRows, *};
use crate::{
    consensus::{FinalizedGlobalThresholdBeaconPulseV1, NposConsensusEffects},
    da::pin_intent::DaPinIntentBundle,
    sumeragi_lanes::{SumeragiLaneMerge, SumeragiLaneMergeSection},
};

pub(super) mod ranges;

impl SignedBlock {
    /// Try to write the original proposal into an exact, already admitted destination.
    ///
    /// Only `true` makes the entire slice valid. On a miss discard all scratch
    /// bytes and use [`Self::write_resultless_proposal_wire`] for the ordinary
    /// checks and errors. This is an encoding operation, never a verification.
    #[must_use]
    pub fn try_write_resultless_proposal_wire_into(&self, bytes: &mut [u8]) -> bool {
        let Some((version, frame)) = bytes.split_first_mut() else {
            return false;
        };
        let Some(payload_len) = frame.len().checked_sub(norito::core::Header::SIZE) else {
            return false;
        };
        // A certified range is part of the original proposal. Only appended
        // execution inputs require dropping rows and recomputing header roots.
        // Inspect the raw count, even when it exceeds the available rows.
        if self.lane_merge().is_some_and(|section| {
            section.merged_count != 0 || !norito::core::unmetered_encode_root()
        }) || norito::core::decode_limits_active()
            || norito::core::encode_work_accounting_active()
            || enforce_payload_len_limit(payload_len).is_err()
        {
            return false;
        }
        // Without a merged suffix the complete stored payload is the proposal
        // payload. Keep its ordinary row encoders. Only result and certificate
        // are absent. Norito patches child lengths and the frame checksum in
        // the caller's backing, with no streaming measurement pass.
        let proposal = SignedBlockOutputCandidate {
            signatures: OutputFieldRef(&self.signatures),
            payload: OutputFieldRef(&self.payload),
            result: None,
            commit_certificate: None,
        };
        if !matches!(
            norito::core::try_canonical_frame_into_scratch(&proposal, frame),
            Ok(Some(used)) if used == frame.len()
        ) {
            return false;
        }
        *version = Self::WIRE_VERSION;
        true
    }
}

/// The sole `SignedBlock` payload layout, with only execution-derived fields projected.
#[derive(Encode)]
pub(super) struct Proposal<'a> {
    signatures: OutputFieldRef<'a, BlockSignatures>,
    payload: Payload<'a>,
    result: Option<OutputFieldRef<'a, BlockResult>>,
    commit_certificate: Option<OutputFieldRef<'a, CommitCertificate>>,
}
impl norito::NoritoSchema for Proposal<'_> {
    fn nominal_name() -> String {
        <SignedBlock as norito::NoritoSchema>::nominal_name()
    }
    fn frame_name() -> String {
        <SignedBlock as norito::NoritoSchema>::frame_name()
    }
}
impl<'a> Proposal<'a> {
    pub(super) fn new(block: &'a SignedBlock) -> Result<Self, NoritoFrameError> {
        Ok(Self {
            signatures: OutputFieldRef(&block.signatures),
            payload: Payload::new(&block.payload)?,
            result: None,
            commit_certificate: None,
        })
    }
    pub(super) fn materialize(self) -> SignedBlock {
        SignedBlock {
            signatures: self.signatures.0.clone(),
            payload: BlockPayload {
                header: self.payload.header,
                external_entrypoints: self.payload.external_entrypoints.0.to_vec(),
                da_commitments: self.payload.da_commitments.0.clone(),
                da_proof_policies: self.payload.da_proof_policies.0.clone(),
                da_pin_intents: self.payload.da_pin_intents.0.clone(),
                npos_consensus_effects: self.payload.npos_consensus_effects.0.clone(),
                global_beacon_pulse: *self.payload.global_beacon_pulse.0,
                execution_context: self.payload.execution_context.map(|context| {
                    BlockExecutionContextBundle {
                        version: context.version,
                        external: context.external.0.to_vec(),
                        lane_merge: context.lane_merge.map(|merge| SumeragiLaneMergeSection {
                            merges: merge.merges.0.to_vec(),
                            time_floor_ms: merge.time_floor_ms,
                            merged_count: merge.merged_count,
                        }),
                    }
                }),
            },
            result: None,
            commit_certificate: None,
        }
    }
    pub(super) fn shape(&self) -> (BlockHeader, usize, Option<usize>) {
        (
            self.payload.header,
            self.payload.external_entrypoints.0.len(),
            self.payload
                .execution_context
                .as_ref()
                .map(|context| context.external.0.len()),
        )
    }
    pub(super) fn same_content(&self, other: &Self) -> bool {
        self.signatures.0 == other.signatures.0 && self.payload == other.payload
    }
    pub(super) fn checked_payload_len(&self) -> Result<usize, NoritoFrameError> {
        let _flags = norito::core::DecodeFlagsGuard::enter(default_encode_flags());
        let len = norito::core::encoded_payload_len(self)?;
        u64::try_from(len).map_err(|_| NoritoFrameError::LengthMismatch)?;
        enforce_payload_len_limit(len)?;
        Ok(len)
    }
}

/// Borrow only the original prefix; the codec owns all sequence framing.
#[derive(PartialEq, Eq)]
struct Elements<'a, T>(&'a [T]);
impl<T: norito::core::SerializePayload> norito::core::SerializePayload for Elements<'_, T> {
    fn serialize(&self, writer: &mut norito::core::Encoder<'_>) -> Result<(), NoritoFrameError> {
        norito::core::write_element_sequence::<T, _>(writer, self.0.iter())
    }
}

#[derive(Encode, PartialEq, Eq)]
struct Merge<'a> {
    merges: Elements<'a, SumeragiLaneMerge>,
    time_floor_ms: u64,
    merged_count: u32,
}
impl<'a> From<&'a SumeragiLaneMergeSection> for Merge<'a> {
    fn from(section: &'a SumeragiLaneMergeSection) -> Self {
        Self {
            merges: Elements(&section.merges),
            time_floor_ms: section.time_floor_ms,
            merged_count: 0,
        }
    }
}

#[derive(Encode, PartialEq, Eq)]
struct Context<'a> {
    version: u8,
    external: ExternalRows<'a>,
    lane_merge: Option<Merge<'a>>,
}

#[derive(Encode, PartialEq, Eq)]
struct Payload<'a> {
    header: BlockHeader,
    external_entrypoints: ranges::Entrypoints<'a>,
    da_commitments: OutputFieldRef<'a, Option<DaCommitmentBundle>>,
    da_proof_policies: OutputFieldRef<'a, Option<DaProofPolicyBundle>>,
    da_pin_intents: OutputFieldRef<'a, Option<DaPinIntentBundle>>,
    npos_consensus_effects: OutputFieldRef<'a, Option<NposConsensusEffects>>,
    global_beacon_pulse: OutputFieldRef<'a, Option<FinalizedGlobalThresholdBeaconPulseV1>>,
    execution_context: Option<Context<'a>>,
}
impl<'a> Payload<'a> {
    fn new(source: &'a BlockPayload) -> Result<Self, NoritoFrameError> {
        let count = source
            .execution_context
            .as_ref()
            .and_then(|context| context.lane_merge.as_ref())
            .map_or(0, |section| section.merged_count);
        let count = usize::try_from(count).map_err(|_| NoritoFrameError::LengthMismatch)?;
        let keep = source
            .external_entrypoints
            .len()
            .checked_sub(count)
            .ok_or_else(|| {
                NoritoFrameError::Message("merged suffix exceeds block entrypoints".into())
            })?;
        if count > 0
            && source
                .execution_context
                .as_ref()
                .is_none_or(|context| context.external.len() != source.external_entrypoints.len())
        {
            return Err(NoritoFrameError::Message(
                "merged entrypoints and contexts differ in length".into(),
            ));
        }
        let external = &source.external_entrypoints[..keep];
        let execution_context = source.execution_context.as_ref().map(|context| Context {
            version: context.version,
            external: ExternalRows(if count == 0 {
                &context.external
            } else {
                &context.external[..keep]
            }),
            lane_merge: context.lane_merge.as_ref().map(Merge::from),
        });
        let mut header = source.header;
        if count > 0 {
            header.merkle_root = MerkleTree::<TransactionEntrypoint>::root_from_typed_leaves(
                external.iter().map(TransactionEntrypoint::hash),
            );
            let context = execution_context
                .as_ref()
                .expect("nonzero merge has a context");
            let mut codec_error = None;
            let hash = Hash::new_from_writer(|mut writer| {
                norito::codec::encode_adaptive_into(context, &mut writer)
                    .map(|_| ())
                    .map_err(|error| {
                        codec_error = Some(error);
                        std::io::Error::other("proposal context encoding failed")
                    })
            });
            if let Some(error) = codec_error {
                return Err(error);
            }
            header.set_execution_context_hash(Some(HashOf::from_untyped_unchecked(
                hash.map_err(NoritoFrameError::from)?,
            )));
        }
        Ok(Self {
            header,
            external_entrypoints: ranges::Entrypoints(external, None),
            da_commitments: OutputFieldRef(&source.da_commitments),
            da_proof_policies: OutputFieldRef(&source.da_proof_policies),
            da_pin_intents: OutputFieldRef(&source.da_pin_intents),
            npos_consensus_effects: OutputFieldRef(&source.npos_consensus_effects),
            global_beacon_pulse: OutputFieldRef(&source.global_beacon_pulse),
            execution_context,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_model_base::topology::{DataSpaceId, LaneId};
    use norito::core as ncore;

    /// Independent control using the same element sequence as the other proposal fields.
    #[derive(Encode)]
    struct OrdinaryContext<'a> {
        version: u8,
        external: Elements<'a, ExternalExecutionContext>,
        lane_merge: Option<Merge<'a>>,
    }

    fn repeated_rows(count: usize) -> Vec<ExternalExecutionContext> {
        (0..count)
            .map(|index| {
                ExternalExecutionContext::new(
                    HashOf::from_untyped_unchecked(Hash::new(index.to_le_bytes())),
                    LaneId::new(7),
                    DataSpaceId::new(99),
                )
            })
            .collect()
    }

    fn contexts(rows: &[ExternalExecutionContext]) -> (Context<'_>, OrdinaryContext<'_>) {
        let version = BlockExecutionContextBundle::VERSION;
        (
            Context {
                version,
                external: ExternalRows(rows),
                lane_merge: None,
            },
            OrdinaryContext {
                version,
                external: Elements(rows),
                lane_merge: None,
            },
        )
    }

    #[test]
    fn borrowed_proposal_context_reuses_only_the_common_prefix_route() {
        #[derive(Default)]
        struct Trace {
            bytes: Vec<u8>,
            writes: usize,
        }
        impl std::io::Write for Trace {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.writes += 1;
                self.bytes.extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let stream = |value: &dyn ncore::SerializePayload| {
            let mut trace = Trace::default();
            value
                .serialize(&mut ncore::Encoder::new(&mut trace))
                .unwrap();
            trace
        };
        let mut rows = repeated_rows(130);
        rows[129].routing_plan_digest = Hash::new(b"merged suffix");
        let _nested = ncore::EncodeValueDepthGuard::enter().unwrap();
        for keep in [0, 1, 129, 130] {
            let (projected, ordinary) = contexts(&rows[..keep]);
            let actual = stream(&projected);
            let expected = stream(&ordinary);
            assert_eq!(actual.bytes, expected.bytes);
            assert_eq!(
                ncore::encoded_payload_len(&projected).unwrap(),
                expected.bytes.len()
            );
            if keep == 129 {
                // Stream whole encoded rows, including each distinct entrypoint hash.
                assert!(actual.writes < expected.writes);
            } else {
                assert_eq!(actual.writes, expected.writes);
            }
        }
    }

    #[test]
    fn borrowed_proposal_context_preserves_count_and_depth_refusals() {
        let rows = repeated_rows(8);
        let (projected, ordinary) = contexts(&rows);
        let len = ncore::encoded_payload_len(&ordinary).unwrap();
        for limit in [len, len - 1] {
            let count = |value: &dyn ncore::SerializePayload| {
                ncore::encoded_payload_len_bounded(value, limit)
                    .map_err(|error| format!("{error:?}"))
            };
            let expected = count(&ordinary);
            assert_eq!(expected.is_ok(), limit == len);
            assert_eq!(count(&projected), expected);
        }
        // Leave room for the context, but not a nested row. A scratch miss
        // must retain the original depth error.
        let mut guards: Vec<_> = (1..ncore::MAX_VALUE_NESTING_DEPTH)
            .map(|_| ncore::EncodeValueDepthGuard::enter().unwrap())
            .collect();
        let values: [&dyn ncore::SerializePayload; 2] = [&projected, &ordinary];
        for value in values {
            assert!(matches!(
                ncore::encoded_payload_len(value),
                Err(ncore::Error::NestingDepthExceeded { .. })
            ));
        }
        while guards.pop().is_some() {}
    }

    #[test]
    #[ignore = "local timing diagnostic for the proposal context counting pass"]
    fn benchmark_borrowed_proposal_context_20k() {
        use std::{hint::black_box, time::Instant};

        let rows = repeated_rows(20_000);
        let (projected, ordinary) = contexts(&rows);
        let expected = ordinary.encode();
        assert_eq!(projected.encode(), expected);
        let values: [&dyn ncore::SerializePayload; 2] = [&ordinary, &projected];
        let mut timings = [[Duration::ZERO; 9]; 2];
        for round in 0..9 {
            for index in [round % 2, 1 - round % 2] {
                let start = Instant::now();
                let len = ncore::encoded_payload_len(black_box(values[index])).unwrap();
                timings[index][round] = start.elapsed();
                assert_eq!(len, expected.len());
            }
        }
        let [generic, shared] = timings.map(|mut samples| {
            samples.sort_unstable();
            samples[samples.len() / 2]
        });
        eprintln!(
            "proposal context count, 20000 rows, {} bytes, median of 9: generic {generic:?}, shared {shared:?}",
            expected.len()
        );
    }
}
