//! One retained original-parent admission attempt, with bounded exact signer replay fences.
//!
//! The caller captures all World reads before dropping its view. Native lane reads subsequently
//! retain their source and pool here. The canonical capacity is unchanged; no live replay fence
//! is evicted. Completed offender vectors/compact keys retain their original execution pool
//! through one immutable World record body. TODO(S8): native proof decoding and BLS/context
//! scratch retain their existing owners; the funded body grants none of that scratch custody.
use super::*;
use crate::state::RetainedEvidenceRecord;
use crate::sumeragi::{
    evidence_history::LaneEvidenceRead, runtime_availability::history::HistoryCapture,
};
use iroha_data_model::block::consensus::LaneEvidenceScope;
use iroha_data_model::sumeragi_lanes::SumeragiLaneStakeBinding;

// SCCP records have their own generation/activation dedup and penalty owner.
// A closed DATA record must never become a native signer replay fence.
fn require_native_replay_record(
    record: &RetainedEvidenceRecord,
) -> Result<&Evidence, EvidenceAdmissionError> {
    if matches!(
        record.attribution.scope,
        iroha_data_model::block::consensus::EvidenceScope::SccpGeneration { .. }
    ) {
        return Err(invalid(
            "SCCP records cannot enter native evidence replay admission",
        ));
    }
    record
        .native_evidence()
        .ok_or_else(|| invalid("SCCP records cannot enter native evidence replay admission"))
}

// Skip only an exact retained SCCP owner. Neither its peer list nor its permanent
// offence key enters the Native horizon/count/signer fences.
fn native_replay_record<'a>(
    key: &Hash,
    record: &'a RetainedEvidenceRecord,
) -> Result<Option<&'a Evidence>, EvidenceAdmissionError> {
    if native_lifecycle_evidence(record)?.is_some() {
        return require_native_replay_record(record).map(Some);
    }
    if record.sccp_evidence_id().map(Hash::prehashed).as_ref() != Some(key) {
        return Err(invalid(
            "retained SCCP evidence identity differs from its table key",
        ));
    }
    Ok(None)
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct OriginalSigner {
    signer: u32,
    key: (usize, [u8; iroha_sumeragi::types::MAX_PUBLIC_KEY_LEN]),
    lane_stake: Option<SumeragiLaneStakeBinding>,
}
impl OriginalSigner {
    fn from_offender(offender: &EvidenceOffender) -> Result<Self, EvidenceAdmissionError> {
        let (algorithm, bytes) = offender
            .peer_id
            .public_key()
            .borrowed_parts()
            .map_err(|_| invalid("retained signer key is malformed"))?;
        let expected = match algorithm {
            iroha_crypto::Algorithm::BlsNormal => iroha_crypto::bls::consensus::PUBLIC_KEY_LEN,
            iroha_crypto::Algorithm::MlDsa => iroha_crypto::ML_DSA_65_PUBLIC_KEY_BYTES,
            _ => {
                return Err(invalid(
                    "retained signer has an unsupported native identity",
                ));
            }
        };
        if bytes.len() != expected {
            return Err(invalid("retained signer key has invalid geometry"));
        }
        let mut key = (expected, [0; iroha_sumeragi::types::MAX_PUBLIC_KEY_LEN]);
        key.1[..expected].copy_from_slice(bytes);
        Ok(Self {
            signer: offender.signer,
            key,
            lane_stake: offender.lane_stake,
        })
    }
}
struct ReplayFence {
    key: Hash,
    retained: bool,
    instance: [u8; 32],
    epoch: u64,
    context: [u8; 32],
    generation: [u8; 32],
    first_signer: usize,
    count: usize,
}
impl ReplayFence {
    fn new(
        key: Hash,
        retained: bool,
        attribution: &EvidenceAttribution,
        signers: &mut ChargedBuffer<OriginalSigner>,
    ) -> Result<Self, EvidenceAdmissionError> {
        if attribution.offenders.len() > iroha_sumeragi::types::MAX_COMMITTEE_SIZE
            || !attribution
                .offenders
                .windows(2)
                .all(|pair| pair[0].signer < pair[1].signer)
        {
            return Err(invalid("retained offender geometry is noncanonical"));
        }
        let first_signer = signers.as_slice().len();
        for source in &attribution.offenders {
            signers
                .try_push(OriginalSigner::from_offender(source)?)
                .map_err(|_| EvidencePreparationError::Invariant)?;
        }
        Ok(Self {
            key,
            retained,
            instance: attribution.instance,
            epoch: attribution.epoch,
            context: attribution.context_id,
            generation: attribution.authority_generation,
            first_signer,
            count: attribution.offenders.len(),
        })
    }
    fn shares(
        &self,
        attribution: &EvidenceAttribution,
        signers: &[OriginalSigner],
    ) -> Result<bool, EvidenceAdmissionError> {
        // `context` retains the complete attribution context identity.
        let retained_context_id = self.context;
        if !self.retained
            || self.instance != attribution.instance
            || self.epoch != attribution.epoch
            || retained_context_id != attribution.context_id
            || self.generation != attribution.authority_generation
        {
            return Ok(false);
        }
        for offender in &attribution.offenders {
            let original = OriginalSigner::from_offender(offender)?;
            let original_signers = signers
                .get(self.first_signer..self.first_signer + self.count)
                .ok_or(EvidencePreparationError::Invariant)?;
            if original_signers
                .iter()
                .any(|retained| retained.key == original.key)
            {
                return Ok(true);
            }
        }
        // Empty-offender safety violations remain exact-hash replay fences only.
        Ok(false)
    }
}
struct Candidate {
    key: Hash,
    frame: Option<ChargedBuffer<u8>>,
    native: NativeEvidence,
    lane: Option<LaneEvidenceRead>,
    verified: Option<AdmittedEvidence>,
}

pub(in crate::sumeragi) struct AdmissionRead {
    generation: u64,
    tip: Option<NativeExecutionTip>,
    carrier: u64,
    fences: ChargedBuffer<ReplayFence>,
    signers: ChargedBuffer<OriginalSigner>,
    candidates: ChargedBuffer<Candidate>,
    admitted: ChargedBuffer<AdmittedEvidence>,
    proof_budget: AllocationBudget,
    execution_budget: AllocationBudget,
}
impl AdmissionRead {
    pub(in crate::sumeragi) fn capture(
        state: &State,
        view: &StateView<'_>,
        generation: u64,
        carrier: u64,
        proofs: &[Evidence],
    ) -> Result<Self, EvidenceAdmissionError> {
        Self::capture_observing(state, view, generation, carrier, proofs, |_| {})
    }

    // The observer only borrows the actual charged decoder source. It cannot
    // substitute a native proof or return a syntax/authority verdict. Production
    // supplies no observation; every path invokes the same canonical decoder.
    fn capture_observing(
        state: &State,
        view: &StateView<'_>,
        generation: u64,
        carrier: u64,
        proofs: &[Evidence],
        mut observe: impl FnMut(&ChargedBuffer<u8>),
    ) -> Result<Self, EvidenceAdmissionError> {
        if !crate::state::is_stable_state_view_generation(generation, state.state_view_generation())
        {
            return Err(EvidencePreparationError::OriginalHistoryPending.into());
        }
        if !std::ptr::eq(view.ivm, &raw const state.ivm)
            || !view
                .pipeline_ivm_prepared_cache
                .execution_budget()
                .same_pool(&state.ivm_execution_budget())
            || !std::ptr::eq(view.kura(), state.kura_handle().as_ref())
            || view.network_id() != state.network_id_ref()
            || view.chain_id() != state.chain_id_ref()
        {
            return Err(EvidenceAdmissionError::Source(
                std::io::Error::from(std::io::ErrorKind::InvalidInput).into(),
            ));
        }
        if proofs.len() > MAX_EVIDENCE_ADMISSIONS_PER_BLOCK {
            return Err(invalid("too many evidence admissions"));
        }
        let incoming = checked_evidence_byte_sum(
            0,
            proofs.iter().map(evidence_encoded_len),
            MAX_EVIDENCE_ADMISSION_BYTES,
        )
        .ok_or_else(|| invalid("evidence admission bytes exceed the block limit"))?;
        let capacity = committed_evidence_capacity(view.world());
        if capacity.record_capacity_exceeded || capacity.byte_capacity_exceeded {
            return Err(invalid("retained evidence exceeds its canonical capacity"));
        }
        let tip = view.native_execution_tip();
        if !proofs.is_empty() && tip.and_then(|tip| tip.height().checked_add(1)) != Some(carrier) {
            return Err(invalid(
                "evidence carrier is not the original parent's successor",
            ));
        }
        let budget = state.evidence_preparation_budget();
        let execution_budget = state.ivm_execution_budget();
        if proofs.is_empty() {
            return Ok(Self {
                generation,
                tip,
                carrier,
                fences: ChargedBuffer::new(0, budget).map_err(EvidencePreparationError::from)?,
                signers: ChargedBuffer::new(0, budget).map_err(EvidencePreparationError::from)?,
                candidates: ChargedBuffer::new(0, budget)
                    .map_err(EvidencePreparationError::from)?,
                admitted: ChargedBuffer::new(0, budget).map_err(EvidencePreparationError::from)?,
                proof_budget: budget.clone(),
                execution_budget: execution_budget.clone(),
            });
        }
        let count =
            view.world()
                .consensus_evidence()
                .iter()
                .try_fold(0_usize, |sum, (key, record)| {
                    if native_replay_record(key, record)?.is_none() {
                        return Ok(sum);
                    }
                    sum.checked_add(1)
                        .ok_or_else(|| invalid("retained record count overflows"))
                })?;
        let mut fences =
            ChargedBuffer::new(count, budget).map_err(EvidencePreparationError::from)?;
        let signer_count =
            view.world()
                .consensus_evidence()
                .iter()
                .try_fold(0_usize, |sum, (key, record)| {
                    if native_replay_record(key, record)?.is_none() {
                        return Ok(sum);
                    }
                    require_native_replay_record(record)?;
                    let count = record.attribution.offenders.len();
                    if count > iroha_sumeragi::types::MAX_COMMITTEE_SIZE {
                        return Err(invalid("retained offender geometry is noncanonical"));
                    }
                    sum.checked_add(count)
                        .ok_or_else(|| invalid("retained signer count overflows"))
                })?;
        let mut signers =
            ChargedBuffer::new(signer_count, budget).map_err(EvidencePreparationError::from)?;
        let mut retained_count = 0;
        let mut retained_bytes = 0;
        for (key, record) in view.world().consensus_evidence().iter() {
            let Some(proof) = native_replay_record(key, record)? else {
                continue;
            };
            let retained = !committed_evidence_record_is_prunable(view.world(), record, carrier)?;
            if retained {
                retained_count += 1;
                retained_bytes += evidence_encoded_len(proof);
            }
            fences
                .try_push(ReplayFence::new(
                    *key,
                    retained,
                    &record.attribution,
                    &mut signers,
                )?)
                .map_err(|_| EvidencePreparationError::Invariant)?;
        }
        if retained_count + proofs.len() > MAX_COMMITTED_EVIDENCE_RECORDS
            || checked_evidence_byte_sum(retained_bytes, [incoming], MAX_COMMITTED_EVIDENCE_BYTES)
                .is_none()
        {
            return Err(invalid("retained evidence has no reclaimable capacity"));
        }
        let mut candidates =
            ChargedBuffer::new(proofs.len(), budget).map_err(EvidencePreparationError::from)?;
        let admitted =
            ChargedBuffer::new(proofs.len(), budget).map_err(EvidencePreparationError::from)?;
        let mut previous = None;
        for proof in proofs {
            let parameters = view
                .world()
                .sumeragi_npos_parameters()?
                .filter(|parameters| parameters.evidence_horizon_blocks() > 0)
                .ok_or_else(|| invalid("evidence requires a signed positive NPoS horizon"))?;
            let key = evidence_key(proof);
            if previous.is_some_and(|previous| previous >= key) {
                return Err(invalid("evidence keys must be strictly increasing"));
            }
            // Hash identity is table-wide even though Native signer fences are not.
            if fences.as_slice().iter().any(|fence| fence.key == key)
                || view.world().consensus_evidence().get(&key).is_some()
            {
                return Err(invalid("evidence is already committed"));
            }
            let mut frame = ChargedBuffer::new(evidence_encoded_len(proof), budget)
                .map_err(EvidencePreparationError::from)?;
            frame
                .append(proof.native_frame())
                .map_err(|_| EvidencePreparationError::Invariant)?;
            let native = decode_candidate_source(&frame, budget, &mut observe)?;
            let (instance, height, _) = super::super::evidence_history::subject(&native);
            let mut matching = view
                .world()
                .sumeragi_lanes()
                .custody
                .iter()
                .filter(|row| row.instance == instance.0);
            let row = matching.next();
            if matching.next().is_some() {
                return Err(invalid("native instance has ambiguous original custody"));
            }
            let (lane, verified) = if let Some(row) = row {
                row.validate().map_err(invalid)?;
                if row.evidence_horizon != parameters.evidence_horizon_blocks()
                    || row.slashing_delay != parameters.slashing_delay_blocks()
                    || row
                        .created_at
                        .checked_add(2)
                        .is_none_or(|active| active >= carrier)
                    || (!cfg!(all(test, sumeragi_core_mutation = "HC4"))
                        && !row.admits_at(carrier).map_err(invalid)?)
                    || !row.covers_native_subject(height).map_err(invalid)?
                {
                    return Err(invalid(
                        "native lane offence is outside original custody admission or coverage",
                    ));
                }
                let tip = tip.expect("a nonempty batch has an original parent");
                let scope = LaneEvidenceScope {
                    lane: row.lane,
                    incarnation: row.incarnation,
                    created_at: row.created_at,
                    admission_parent_height: tip.height(),
                    admission_parent_hash: tip.iroha_hash(),
                    admission_parent_core_hash: tip.core_hash().0,
                    admission_parent_result: tip.result().0,
                };
                let capture = HistoryCapture::from_view(state, view, generation)
                    .map_err(EvidenceAdmissionError::Source)?
                    .ok_or_else(|| invalid("native lane admission has no original history cut"))?;
                (Some(LaneEvidenceRead::new(capture, scope, height)), None)
            } else {
                if height >= carrier || carrier - height > parameters.evidence_horizon_blocks() {
                    return Err(invalid(
                        "offence is not prior to its carrier within the signed horizon",
                    ));
                }
                let verified = super::super::evidence_history::verify_from_state(
                    view,
                    &native,
                    |_, _| Ok(()),
                )?;
                (
                    None,
                    Some(AdmittedEvidence::from_verified(
                        key,
                        verified.into_attribution(),
                    )),
                )
            };
            candidates
                .try_push(Candidate {
                    key,
                    frame: Some(frame),
                    native,
                    lane,
                    verified,
                })
                .map_err(|_| EvidencePreparationError::Invariant)?;
            previous = Some(key);
        }
        Ok(Self {
            generation,
            tip,
            carrier,
            fences,
            signers,
            candidates,
            admitted,
            proof_budget: budget.clone(),
            execution_budget: execution_budget.clone(),
        })
    }
    pub(in crate::sumeragi) fn matches(
        &self,
        generation: u64,
        carrier: u64,
        proofs: &[Evidence],
    ) -> bool {
        self.generation == generation
            && self.carrier == carrier
            && self.candidates.as_slice().len() == proofs.len()
            && self
                .candidates
                .as_slice()
                .iter()
                .zip(proofs)
                .all(|(candidate, proof)| {
                    candidate
                        .frame
                        .as_ref()
                        .map(ChargedBuffer::as_slice)
                        .or_else(|| {
                            candidate
                                .verified
                                .as_ref()
                                .and_then(AdmittedEvidence::native_frame)
                        })
                        == Some(proof.native_frame())
                })
    }
    pub(in crate::sumeragi) fn complete(&mut self) -> Result<(), EvidenceAdmissionError> {
        self.complete_observing_replay(&mut None)
    }
    fn complete_observing_replay(
        &mut self,
        replay: &mut Option<(Hash, LocalLane)>,
    ) -> Result<(), EvidenceAdmissionError> {
        for index in 0..self.candidates.as_slice().len() {
            if self.candidates.as_slice()[index].verified.is_none() {
                let candidate = &mut self.candidates.as_mut_slice()[index];
                let verified = candidate
                    .lane
                    .as_mut()
                    .expect("an unfinished candidate retains its original lane reader")
                    .poll(&candidate.native)?;
                if Some(verified.tip()) != self.tip {
                    return Err(EvidencePreparationError::Invariant.into());
                }
                candidate.verified = Some(AdmittedEvidence::from_verified(
                    candidate.key,
                    verified.into_attribution(),
                ));
            }
            let current = &self.candidates.as_slice()[index]
                .verified
                .as_ref()
                .expect("independently verified")
                .attribution();
            for fence in self.fences.as_slice() {
                if fence.shares(current, self.signers.as_slice())? {
                    // Only a committed fence proves the newly appended report redundant.
                    // Lane fences last through the incarnation's entire admission interval.
                    // A root fence may expire earlier, and a multi-signer proof may still
                    // name an unaccounted signer. Neither authorizes local removal.
                    if index + 1 == self.candidates.as_slice().len()
                        && current.offenders.len() == 1
                        && let iroha_data_model::block::consensus::EvidenceScope::Lane(scope) =
                            &current.scope
                    {
                        *replay = Some((
                            self.candidates.as_slice()[index].key,
                            LocalLane {
                                lane: scope.lane,
                                incarnation: scope.incarnation,
                                instance: current.instance,
                                created_at: scope.created_at,
                            },
                        ));
                    }
                    return Err(invalid(
                        "a retained report already accounts for an original signer in this epoch",
                    ));
                }
            }
            if self.candidates.as_slice()[..index].iter().any(|candidate| {
                shares_offender(
                    candidate
                        .verified
                        .as_ref()
                        .expect("earlier complete candidate")
                        .attribution(),
                    current,
                )
            }) {
                return Err(invalid(
                    "a retained report already accounts for an original signer in this epoch",
                ));
            }
        }
        // Every original proof/authentication/replay guard completes before the new
        // shared shell admission. A later local refusal retains both completed graphs
        // in this same candidate; cache retirement remains generation/tip guarded.
        for candidate in self.candidates.as_mut_slice() {
            candidate
                .verified
                .as_mut()
                .ok_or(EvidencePreparationError::Invariant)?
                .bind_body(
                    &mut candidate.frame,
                    &self.proof_budget,
                    &self.execution_budget,
                )?;
        }
        Ok(())
    }
    pub(in crate::sumeragi) fn finish(
        mut self,
    ) -> Result<ChargedBuffer<AdmittedEvidence>, EvidenceAdmissionError> {
        for candidate in self.candidates.as_mut_slice() {
            self.admitted
                .try_push(
                    candidate
                        .verified
                        .take()
                        .ok_or(EvidencePreparationError::Invariant)?,
                )
                .map_err(|_| EvidencePreparationError::Invariant)?;
        }
        Ok(self.admitted)
    }
}

// This helper has no offered/unfunded proof input. Both observation and the
// mandatory canonical reader borrow this one charged backing. The completed
// candidate retains it; a failed initial capture retires it normally.
// TODO: retain unfinished decoded graphs across refusal and physically fund
// native descendants beyond the charged frame and canonical pair outputs.
fn decode_candidate_source(
    frame: &ChargedBuffer<u8>,
    budget: &AllocationBudget,
    observe: &mut impl FnMut(&ChargedBuffer<u8>),
) -> Result<NativeEvidence, EvidenceAdmissionError> {
    observe(frame);
    Evidence::decode_native_frame_in(frame.as_slice(), budget).map_err(EvidenceAdmissionError::from)
}

/// The State owns one bounded original request. A newer publication cancels the obsolete cut;
/// a competing request cannot replace in-progress native acquisition from the same cut.
#[derive(Default)]
pub struct AdmissionCache {
    pending: Option<AdmissionRead>,
    pub(super) restore: Option<super::restoration::RestorationRead>,
}

impl AdmissionCache {
    // Check after acquiring the cache. An old caller may have lost the race to
    // a publication and a new reader since observing its original generation.
    // Both callers defer refund notifications until after unlocking the cache.
    pub(super) fn retain_generation(
        &mut self,
        state: &State,
        generation: u64,
    ) -> Result<(), EvidenceAdmissionError> {
        if !crate::state::is_stable_state_view_generation(generation, state.state_view_generation())
        {
            return Err(EvidencePreparationError::OriginalHistoryPending.into());
        }
        if self
            .pending
            .as_ref()
            .is_some_and(|read| read.generation != generation)
        {
            self.pending = None;
        }
        if self
            .restore
            .as_ref()
            .is_some_and(|read| !read.belongs_to_generation(generation))
        {
            self.restore = None;
        }
        Ok(())
    }
}

pub(super) fn retryable(error: &EvidenceAdmissionError) -> bool {
    use iroha_allocation::AllocationRefusal;
    use iroha_data_model::query::error::{CanonicalHistoryError, QueryExecutionFail};
    if cfg!(all(test, sumeragi_core_mutation = "HC5")) {
        return matches!(
            error,
            EvidenceAdmissionError::Source(_)
                | EvidenceAdmissionError::History(_)
                | EvidenceAdmissionError::Preparation(_)
        );
    }
    match error {
        EvidenceAdmissionError::Source(error) => matches!(
            error.io_kind(),
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
        ),
        EvidenceAdmissionError::Policy(
            crate::execution_attempt::ExecutionAttemptError::Deferred(_),
        )
        | EvidenceAdmissionError::History(
            crate::execution_attempt::ExecutionAttemptError::Deferred(_)
            | crate::execution_attempt::ExecutionAttemptError::Rejected(
                QueryExecutionFail::GasBudgetExceeded
                | QueryExecutionFail::CapacityLimit
                // Kura still returns Option for this body read. Absence at a committed hash
                // is pending, never evidence of corruption or a reason to blame the proof.
                | QueryExecutionFail::CanonicalHistory(CanonicalHistoryError::BodyUnavailable {
                    ..
                }),
            ),
        )
        | EvidenceAdmissionError::Storage(
            crate::state::sccp_forgery_custody::ForgeryStorageError::Storage(
                mv::storage::AdmittedStorageError::Busy { .. }
                | mv::storage::AdmittedStorageError::Allocation(
                    AllocationRefusal::Capacity { .. } | AllocationRefusal::ExceedsLimit { .. },
                )
                | mv::storage::AdmittedStorageError::Allocator { .. },
            )
            | crate::state::sccp_forgery_custody::ForgeryStorageError::Codec(_),
        )
        | EvidenceAdmissionError::Preparation(
            EvidencePreparationError::Admission(
                AllocationRefusal::Capacity { .. } | AllocationRefusal::ExceedsLimit { .. },
            )
            | EvidencePreparationError::Allocator { .. }
            | EvidencePreparationError::DecodeResource(_)
            | EvidencePreparationError::OriginalHistoryPending,
        ) => true,
        _ => false,
    }
}

/// Capture World once, drop its view before native I/O, and retain local refusal in the State.
/// Even a carrier with no evidence can retire obsolete custody after publication.
/// It never waits for the cache or cancels a same-generation acquisition.
pub(in crate::sumeragi) fn prepare_admissions(
    state: &State,
    generation: u64,
    carrier: u64,
    proofs: &[Evidence],
) -> Result<ChargedBuffer<AdmittedEvidence>, EvidenceAdmissionError> {
    prepare_admissions_observing_replay(state, generation, carrier, proofs, &mut None)
}

/// Only the matching request may report a committed lane replay to the local
/// proposer. Completing an unrelated cached acquisition grants no such authority.
pub(super) fn prepare_admissions_observing_replay(
    state: &State,
    generation: u64,
    carrier: u64,
    proofs: &[Evidence],
    replay: &mut Option<(Hash, LocalLane)>,
) -> Result<ChargedBuffer<AdmittedEvidence>, EvidenceAdmissionError> {
    // Cancelling or completing an old acquisition can release both pools.
    // Retire the cache guard before notifying waiters on either one.
    with_deferred_evidence_refunds(state, || {
        prepare_guarded(state, generation, carrier, proofs, replay)
    })
}

#[inline(never)]
fn prepare_guarded(
    state: &State,
    generation: u64,
    carrier: u64,
    proofs: &[Evidence],
    replay: &mut Option<(Hash, LocalLane)>,
) -> Result<ChargedBuffer<AdmittedEvidence>, EvidenceAdmissionError> {
    *replay = None;
    if !crate::state::is_stable_state_view_generation(generation, state.state_view_generation()) {
        return Err(EvidencePreparationError::OriginalHistoryPending.into());
    }
    let mut cache = state.native_evidence_admission.try_lock();
    if let Some(cache) = cache.as_mut()
        && !(cfg!(all(test, sumeragi_core_mutation = "HC999")) && proofs.is_empty())
    {
        cache.retain_generation(state, generation)?;
    }
    if proofs.is_empty() {
        drop(cache);
        let mut read = AdmissionRead::capture(state, &state.view(), generation, carrier, proofs)?;
        read.complete()?;
        return read.finish();
    }
    let Some(mut cache) = cache else {
        return Err(EvidencePreparationError::OriginalHistoryPending.into());
    };
    if let Some(pending) = cache.pending.as_mut()
        && !pending.matches(generation, carrier, proofs)
    {
        match pending.complete() {
            Err(error) if retryable(&error) => return Err(error),
            Ok(()) | Err(_) => cache.pending = None,
        }
    }
    if cache.pending.is_none() {
        let view = state.view();
        cache.pending = Some(AdmissionRead::capture(
            state, &view, generation, carrier, proofs,
        )?);
        drop(view);
    }
    let result = cache
        .pending
        .as_mut()
        .expect("original pending admission")
        .complete_observing_replay(replay);
    if let Err(error) = result {
        if !retryable(&error) {
            cache.pending = None;
        }
        return Err(error);
    }
    let captured_tip = cache
        .pending
        .as_ref()
        .expect("complete original admission")
        .tip;
    if !crate::state::is_stable_state_view_generation(generation, state.state_view_generation())
        || state.view().native_execution_tip() != captured_tip
        || state.state_view_generation() != generation
    {
        cache.pending = None;
        return Err(EvidencePreparationError::OriginalHistoryPending.into());
    }
    cache
        .pending
        .take()
        .expect("same complete original admission")
        .finish()
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod frame_tests;

#[cfg(test)]
mod source_tests;
