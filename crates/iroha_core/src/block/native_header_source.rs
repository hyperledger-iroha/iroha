// Sole original native header/body source identity, borrowed before any execution.

/// Below this size waking a worker costs more than the hash it would share.
const MIN_PAYLOAD_OVERLAP_BYTES: usize = 256 * 1024;

/// Compare a proposal with its complete wire and hash that wire in the native
/// payload domain. Both only read the same borrowed bytes, so a pipeline worker
/// can hash a large payload meanwhile. Neither result depends on the schedule,
/// and the caller still reports a comparison error first.
fn compare_and_hash_payload(
    block: &SignedBlock,
    native_payload: &[u8],
    pool: Option<&rayon::ThreadPool>,
) -> (Result<bool, norito::Error>, Hash) {
    let compare = || block.matches_resultless_proposal_wire(native_payload);
    let hash = || Hash::new_from_chunks(&[iroha_sumeragi::preimage::TAG_PAY, native_payload]);
    let Some(pool) = pool.filter(|pool| {
        native_payload.len() >= MIN_PAYLOAD_OVERLAP_BYTES && pool.current_num_threads() > 1
    }) else {
        return (compare(), hash());
    };
    let mut digest = None;
    let matches = pool.in_place_scope(|scope| {
        scope.spawn(|_| digest = Some(hash()));
        compare()
    });
    (matches, digest.unwrap_or_else(hash))
}

/// Fixed source identity minted from an exact native proposal. This is not finality authority:
/// the pristine schedule capture rechecks the instance, epoch and committed parent/result.
/// No native Header/skipped-leader list or body allocation is cloned into this token.
pub struct NativeHeaderSource<'state> {
    state: &'state State,
    generation: u64,
    header: BlockHeader,
    #[cfg(test)]
    proposal_hash: Hash,
    #[cfg(test)]
    consensus_hash: Hash,
    expected_context: iroha_data_model::consensus::GlobalThresholdBeaconPulseContextV1,
    pulse: Option<iroha_data_model::consensus::FinalizedGlobalThresholdBeaconPulseV1>,
}
impl NativeHeaderSource<'_> {
    #[cfg(test)]
    #[expect(
        clippy::result_large_err,
        reason = "Block validation propagates original resource and execution refusal owners without allocating an error box"
    )]
    fn validate_body(&self, block: &SignedBlock) -> Result<(), BlockValidationError> {
        if !block.is_resultless_proposal()
            || block.header() != self.header
            || block
                .canonical_proposal_wire_hash()
                .map_err(|error| ValidBlock::execution_context_error(error.to_string()))?
                != self.proposal_hash
        {
            return Err(ValidBlock::execution_context_error(
                "native source body changed after exact header binding",
            ));
        }
        Ok(())
    }
    /// Exact original carrier header, without reconstructed global context.
    pub(crate) fn header(&self) -> BlockHeader {
        self.header
    }
    /// Exact borrowed State owner of this pending source.
    pub(crate) fn state(&self) -> &State {
        self.state
    }
    /// Original State publication observed before effects.
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }
}
impl ValidBlock {
    /// Bind every original proposal byte to its actual native header before expansion or effects.
    /// The returned source does not authorize another body or replace schedule/certificate checks.
    #[expect(
        clippy::result_large_err,
        reason = "Block validation propagates original resource and execution refusal owners without allocating an error box"
    )]
    pub(crate) fn native_header_source<'state>(
        block: &SignedBlock,
        state: &'state State,
        native_header: &iroha_sumeragi::message::BlockHeader,
        native_payload: &[u8],
        successor_context: &mut crate::sumeragi::certified_chain::SuccessorContextPreparation,
    ) -> Result<NativeHeaderSource<'state>, BlockValidationError> {
        Self::native_header_source_with_beacon(
            block,
            state,
            native_header,
            native_payload,
            successor_context,
            None,
        )
        .map(|(source, _)| source)
    }

    /// Bind an exact proposal and check its original public evidence under the
    /// authenticated source policy. The evidence-free entry must refuse both
    /// PQ control slots, including a missing B−2 marker. A draw is available
    /// only to the caller that supplies the verified freeze and public opening.
    #[expect(
        clippy::result_large_err,
        reason = "preserve the original native execution refusal without allocation"
    )]
    pub(crate) fn native_header_source_with_beacon<'state>(
        block: &SignedBlock,
        state: &'state State,
        native_header: &iroha_sumeragi::message::BlockHeader,
        native_payload: &[u8],
        successor_context: &mut crate::sumeragi::certified_chain::SuccessorContextPreparation,
        evidence: Option<super::pq_beacon::PqEvidence<'_>>,
    ) -> Result<
        (
            NativeHeaderSource<'state>,
            Option<iroha_data_model::sumeragi_finality::pq_beacon::OutcomeV1>,
        ),
        BlockValidationError,
    > {
        use iroha_data_model::sumeragi::epoch::BeaconEpochBindingV1;

        successor_context.pq_beacon = None;
        let pool = state.pipeline_parallelism().pool();
        let (matches, payload_hash) =
            compare_and_hash_payload(block, native_payload, pool.as_deref());
        let matches = matches.map_err(|error| Self::execution_context_error(error.to_string()))?;
        if !matches
            || native_header.height != block.header().height().get()
            || native_header.origin_view != block.header().view_change_index()
            || usize::try_from(native_header.payload_len).ok() != Some(native_payload.len())
            || native_header.payload_hash.0 != <[u8; 32]>::from(payload_hash)
        {
            return Err(Self::execution_context_error(
                "native header differs from its exact original work payload",
            ));
        }
        let expected_context = iroha_data_model::consensus::GlobalThresholdBeaconPulseContextV1 {
            instance: native_header.instance.0,
            epoch: native_header.epoch.epoch,
            epoch_context_id: native_header.epoch.context.0,
            parent_consensus_hash: native_header.parent_hash.0,
            parent_result: native_header.parent_result.0,
        };
        let generation = state.state_view_generation();
        let view = state.query_view();
        let authenticated = (|| {
            successor_context.authenticate(&view, &block.header(), &expected_context)?;
            let current = &view
                .world()
                .consensus_schedule()
                .ready(native_header.height)?
                .epoch;
            if current.authorization.beacon == BeaconEpochBindingV1::PqV1 {
                let tip = view.native_execution_tip().ok_or_else(|| {
                    Self::execution_context_error("PQ proposal lacks its authenticated parent")
                })?;
                let remaining = current
                    .authorization
                    .last_height
                    .checked_sub(native_header.height);
                state.pq_beacon_staging.retire_before(tip.height());
                if evidence.is_none() && !matches!(remaining, Some(1 | 2)) {
                    state.drive_pq_inbox(native_header.instance.0, native_header.height, None);
                }
                let staged = if evidence.is_none() && matches!(remaining, Some(1 | 2)) {
                    let bytes = native_header.control_witness.as_slice();
                    let shape = match remaining {
                        Some(2) => bytes.len() == 48 && bytes != [0; 48],
                        Some(1) => {
                            bytes.len() == 112
                                && bytes[..48] != [0; 48]
                                && bytes[48..80] != [0; 32]
                                && bytes[80..] != [0; 32]
                        }
                        _ => false,
                    };
                    if !shape {
                        return Err(Self::execution_context_error("malformed native PQ control"));
                    }
                    state.drive_pq_inbox(
                        native_header.instance.0,
                        native_header.height,
                        Some(&native_header.control_witness),
                    );
                    Some(
                        state
                            .pq_beacon_staging
                            .candidate(tip, native_header.instance.0)
                            .filter(|entry| entry.control() == native_header.control_witness)
                            .ok_or(BlockValidationError::PqBeaconPending)?,
                    )
                } else {
                    None
                };
                let evidence = evidence.or_else(|| staged.as_ref().map(|entry| entry.evidence()));
                let draw = super::pq_beacon::validate_control(
                    tip.root_scope(),
                    current,
                    &block.header(),
                    native_header,
                    evidence,
                )
                .map_err(|error| Self::execution_context_error(error.to_string()))?;
                let boundary = if remaining == Some(0) {
                    Some(
                        state
                            .pq_beacon_staging
                            .prepare_election(tip, generation, &view.execution_budget())
                            .map_err(crate::sumeragi::schedule::boundary_capture_attempt_error)?
                            .ok_or(BlockValidationError::PqBeaconPending)?,
                    )
                } else {
                    None
                };
                successor_context.pq_beacon = Some(super::pq_beacon::CheckedControl::new(
                    native_header.height,
                    expected_context,
                    draw,
                    boundary,
                ));
                return Ok((None, draw));
            }
            if evidence.is_some() {
                return Err(Self::execution_context_error(
                    "unexpected PQ evidence under the signed threshold policy",
                ));
            }
            let pulse =
                crate::sumeragi::epoch_beacon::control::decode(&native_header.control_witness)
                    .map_err(|error| Self::execution_context_error(error.to_string()))?;
            Ok((pulse, None))
        })();
        let observed_generation = state.state_view_generation();
        if !crate::state::is_stable_state_view_generation(generation, observed_generation) {
            return Err(BlockValidationError::NativeSourceChanged {
                authenticated_generation: generation,
                observed_generation,
            });
        }
        let (pulse, draw) = authenticated?;
        Ok((
            NativeHeaderSource {
                state,
                generation,
                header: block.header(),
                #[cfg(test)]
                proposal_hash: Hash::new(native_payload),
                #[cfg(test)]
                consensus_hash: Hash::prehashed(
                    native_header
                        .hash(&crate::sumeragi::crypto::BlsCrypto::new())
                        .0,
                ),
                expected_context,
                pulse,
            },
            draw,
        ))
    }
}
