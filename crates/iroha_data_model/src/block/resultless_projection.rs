//! Encode-only borrowing of the sole proposal layout after native lane expansion.

use super::*;

/// Borrow the same element-sequence codec as `Vec<T>` without another backing owner.
#[derive(PartialEq)]
struct SequenceRef<'a, T>(&'a [T]);
impl<T: norito::core::SerializePayload> norito::core::SerializePayload for SequenceRef<'_, T> {
    fn serialize(&self, writer: &mut norito::core::Encoder<'_>) -> Result<(), NoritoFrameError> {
        norito::core::write_element_sequence::<T, _>(writer, self.0.iter())
    }
}

#[derive(Encode, PartialEq)]
struct MergeProjection<'a> {
    merges: OutputFieldRef<'a, Vec<crate::sumeragi_lanes::SumeragiLaneMerge>>,
    time_floor_ms: u64,
    merged_count: u32,
}

#[derive(Encode, PartialEq)]
struct ContextProjection<'a> {
    version: u8,
    external: SequenceRef<'a, ExternalExecutionContext>,
    #[norito(required)]
    lane_merge: Option<MergeProjection<'a>>,
}

#[derive(Encode, PartialEq)]
struct PayloadProjection<'a> {
    header: BlockHeader,
    external_entrypoints: SequenceRef<'a, TransactionEntrypoint>,
    #[norito(required)]
    da_commitments: Option<OutputFieldRef<'a, crate::da::commitment::DaCommitmentBundle>>,
    #[norito(required)]
    da_proof_policies: Option<OutputFieldRef<'a, crate::da::commitment::DaProofPolicyBundle>>,
    #[norito(required)]
    da_pin_intents: Option<OutputFieldRef<'a, crate::da::pin_intent::DaPinIntentBundle>>,
    #[norito(required)]
    npos_consensus_effects: Option<OutputFieldRef<'a, crate::consensus::NposConsensusEffects>>,
    #[norito(required)]
    global_beacon_pulse:
        Option<OutputFieldRef<'a, crate::consensus::FinalizedGlobalThresholdBeaconPulseV1>>,
    #[norito(required)]
    execution_context: Option<ContextProjection<'a>>,
}

/// This private encoder forwards the current `SignedBlock` schema; no decoder is added.
#[derive(Encode)]
pub(super) struct ResultlessProjection<'a> {
    signatures: OutputFieldRef<'a, BTreeSet<BlockSignature>>,
    payload: PayloadProjection<'a>,
    result: Option<OutputFieldRef<'a, BlockResult>>,
    commit_certificate: Option<OutputFieldRef<'a, CommitCertificate>>,
}
impl norito::NoritoSchema for ResultlessProjection<'_> {
    fn nominal_name() -> String {
        <SignedBlock as norito::NoritoSchema>::nominal_name()
    }
    fn frame_name() -> String {
        <SignedBlock as norito::NoritoSchema>::frame_name()
    }
}

impl<'a> ResultlessProjection<'a> {
    pub(super) fn same_proposal(&self, other: &Self) -> bool {
        self.signatures == other.signatures && self.payload == other.payload
    }

    pub(super) fn new(block: &'a SignedBlock) -> Result<Self, NoritoFrameError> {
        let payload = &block.payload;
        // Read the actual count, rather than the display helper's clamped count:
        // malformed suffix custody must be refused before the first encoded byte.
        let count = payload
            .execution_context
            .as_ref()
            .and_then(|context| context.lane_merge.as_ref())
            .map_or(Ok(0), |merge| {
                usize::try_from(merge.merged_count).map_err(|_| NoritoFrameError::LengthMismatch)
            })?;
        let keep = payload
            .external_entrypoints
            .len()
            .checked_sub(count)
            .ok_or(NoritoFrameError::LengthMismatch)?;
        let external = &payload.external_entrypoints[..keep];
        let context = payload
            .execution_context
            .as_ref()
            .map(|context| {
                let rows = if count == 0 {
                    context.external.as_slice()
                } else {
                    if context.external.len() != payload.external_entrypoints.len() {
                        return Err(NoritoFrameError::LengthMismatch);
                    }
                    &context.external[..keep]
                };
                Ok(ContextProjection {
                    version: context.version,
                    external: SequenceRef(rows),
                    lane_merge: context.lane_merge.as_ref().map(|merge| MergeProjection {
                        merges: OutputFieldRef(&merge.merges),
                        time_floor_ms: merge.time_floor_ms,
                        merged_count: 0,
                    }),
                })
            })
            .transpose()?;
        let mut header = payload.header;
        if count != 0 {
            // Existing root-only hashing uses a pointer-width stack frontier.
            // Canonical context hashing streams the borrowed prefix into Blake2b.
            header.merkle_root = MerkleTree::root_from_typed_leaves(
                external.iter().map(TransactionEntrypoint::hash),
            );
            header.set_execution_context_hash(
                context.as_ref().map(|context| {
                    HashOf::from_untyped_unchecked(Hash::from(HashOf::new(context)))
                }),
            );
        }
        Ok(Self {
            signatures: OutputFieldRef(&block.signatures),
            payload: PayloadProjection {
                header,
                external_entrypoints: SequenceRef(external),
                da_commitments: payload.da_commitments.as_ref().map(OutputFieldRef),
                da_proof_policies: payload.da_proof_policies.as_ref().map(OutputFieldRef),
                da_pin_intents: payload.da_pin_intents.as_ref().map(OutputFieldRef),
                npos_consensus_effects: payload.npos_consensus_effects.as_ref().map(OutputFieldRef),
                global_beacon_pulse: payload.global_beacon_pulse.as_ref().map(OutputFieldRef),
                execution_context: context,
            },
            result: None,
            commit_certificate: None,
        })
    }
}
