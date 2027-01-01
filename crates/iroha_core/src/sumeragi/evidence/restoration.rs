//! Retained original-cut lane reauthentication before a restored evidence table is usable.
use super::*;
use crate::state::RetainedEvidenceRecord;
use crate::sumeragi::{
    evidence_history::{LaneEvidenceRead, VerifiedNativeEvidence},
    runtime_availability::history::HistoryCapture,
};
use iroha_data_model::block::consensus::{EvidenceScope, LaneEvidenceScope};

type EvidenceSnapshot<'a> =
    mv::storage::Snapshot<'a, Hash, RetainedEvidenceRecord, record::EvidenceMode>;

// Enumerate both cuts without copying the proof graph or reading the same applied
// report twice. A deleted record has no current body to authenticate on its behalf.
pub(super) fn native_rows<'a>(
    records: &'a EvidenceSnapshot<'_>,
) -> impl Iterator<Item = (&'a Hash, &'a RetainedEvidenceRecord, bool)> {
    let retained = records.current().iter().map(|(key, row)| (key, row, false));
    let removed = records.revert_map().iter().filter_map(|(key, old)| {
        let row = old.as_ref()?;
        records
            .current()
            .get(key)
            .is_none()
            .then_some((key, row, true))
    });
    retained
        .chain(removed)
        .filter(|(_, row, _)| row.native_evidence().is_some())
}

// A carrier creates a pending row. The only permitted update changes the
// terminal marker, preserving the complete admitted body and carrier metadata.
pub(super) fn validate_native_preimage(
    current: &RetainedEvidenceRecord,
    undo: Option<&Option<RetainedEvidenceRecord>>,
    height: u64,
) -> Result<(), EvidenceAdmissionError> {
    let valid = if current.recorded_at_height == height {
        matches!(undo, Some(None))
    } else if current.penalty_status == (EvidencePenaltyStatus::Applied { height }) {
        matches!(undo, Some(Some(parent))
            if parent.penalty_status == EvidencePenaltyStatus::Pending
                && parent.recorded_at_height == current.recorded_at_height
                && parent.recorded_at_view == current.recorded_at_view
                && parent.recorded_at_ms == current.recorded_at_ms
                && **parent == **current)
    } else {
        undo.is_none_or(|prior| prior.as_ref() == Some(current))
    };
    if !valid {
        return Err(invalid(
            "restored native evidence differs from its original preimage",
        ));
    }
    Ok(())
}

struct RestoredLane {
    key: Hash,
    frame: ChargedBuffer<u8>,
    scope: LaneEvidenceScope,
    native: NativeEvidence,
    read: LaneEvidenceRead,
    verified: Option<VerifiedNativeEvidence>,
}
/// Original State and proof frames remain in this job across every local read refusal.
pub(super) struct RestorationRead {
    generation: u64,
    tip: Option<NativeExecutionTip>,
    lanes: ChargedBuffer<RestoredLane>,
    sccp: Option<SccpJob>,
}
struct SccpJob {
    read: crate::sumeragi::runtime_availability::history::sccp::SccpHistoryRead,
    reducer: crate::smartcontracts::isi::sccp::forgery::SccpRestore,
}
/// An absent/early/non-Global original cut, a portable checkpoint or a predecessor
/// prefix without a readable SCCP history cannot authenticate SCCP claims in either
/// current or predecessor state. Inspect the union of current and nonempty undo values:
/// every value in that union occurs in one of the two exact cuts; undo `None` adds none.
fn require_no_sccp_claims(state: &State) -> Result<(), EvidenceAdmissionError> {
    let records = state.world.consensus_evidence.snapshot();
    let has_record = records
        .current()
        .iter()
        .map(|(_, record)| record)
        .chain(
            records
                .revert_map()
                .iter()
                .filter_map(|(_, old)| old.as_ref()),
        )
        .any(|record| {
            record.native_evidence().is_none()
                || matches!(
                    record.attribution.scope,
                    EvidenceScope::SccpGeneration { .. }
                )
        });
    let offences = state.world.sccp_forgery_offences.snapshot();
    let has_offence = !offences.current().is_empty()
        || offences.revert_map().iter().any(|(_, old)| old.is_some());
    let maximum = state.world.sccp_forgery_max_generation.view();
    let previous = state.world.sccp_forgery_max_generation.predecessor_view();
    let has_maximum =
        maximum.get().is_some() || previous.get().as_ref().is_some_and(Option::is_some);
    if has_record || has_offence || has_maximum {
        return Err(invalid("SCCP restore has no original Global history"));
    }
    Ok(())
}

impl RestorationRead {
    /// Authenticate the real history before a test narrows only persisted-proof decoding.
    #[cfg(test)]
    pub(super) fn prepare_for_testing(state: &State) -> Result<Self, EvidenceAdmissionError> {
        let generation = state.state_view_generation();
        if !generation.is_multiple_of(2) {
            return Err(EvidencePreparationError::OriginalHistoryPending.into());
        }
        let view = state.view();
        let mut read = Self::capture(state, &view, generation)?;
        drop(view);
        read.complete(state)?;
        let view = state.view();
        if !crate::state::is_stable_state_view_generation(generation, state.state_view_generation())
            || !read.matches(state, &view, generation)
        {
            return Err(EvidencePreparationError::OriginalHistoryPending.into());
        }
        read.validate_sccp()?;
        Ok(read)
    }

    fn capture(
        state: &State,
        view: &StateView<'_>,
        generation: u64,
    ) -> Result<Self, EvidenceAdmissionError> {
        let capacity = committed_evidence_capacity(view.world());
        if capacity.record_capacity_exceeded || capacity.byte_capacity_exceeded {
            return Err(invalid("restored evidence exceeds canonical capacity"));
        }
        let records = state.world.consensus_evidence.snapshot();
        let unchanged = records
            .current()
            .iter()
            .filter_map(|(key, row)| records.revert_map().get(key).is_none().then_some(row));
        let preimages = records
            .revert_map()
            .iter()
            .filter_map(|(_, old)| old.as_ref());
        let prior = native_capacity(unchanged.chain(preimages));
        if prior.record_capacity_exceeded || prior.byte_capacity_exceeded {
            return Err(invalid(
                "restored predecessor evidence exceeds canonical capacity",
            ));
        }
        for (key, prior) in records.revert_map().iter() {
            if let (Some(old), Some(new)) = (prior.as_ref(), records.current().get(key))
                && old.native_evidence().is_some() != new.native_evidence().is_some()
            {
                return Err(invalid(
                    "restored evidence changed material at the same key",
                ));
            }
        }
        // The SCCP walk replays every original carrier and archive delta from genesis. A
        // portable checkpoint store omits that pre-checkpoint history permanently, so it has no
        // original Global history to authenticate claims against and must hold none.
        // TODO: authenticate SCCP claims on a portable store, either by transferring the
        // original archive interval or by starting the reducer from the certified checkpoint
        // State; until then a joined node refuses restoration once any SCCP claim exists.
        let sccp = if let Some(approval) = view.kura().verified_adoption() {
            // The certificate authenticates the predecessor decision and original wires,
            // not the SCCP deltas. Preserve the original publication, gate and budget
            // checks. Never give a predecessor body to the current genesis decoder.
            HistoryCapture::for_sccp(state, view, generation)
                .map_err(EvidenceAdmissionError::Source)?
                .ok_or_else(|| invalid("adopted evidence lacks original native history"))?;
            let predecessor = NativeExecutionTip::approved_predecessor(
                view.kura(),
                view.chain_id(),
                view.network_id(),
                view.block_hashes(),
            )
            .map_err(EvidenceAdmissionError::Invalid)?;
            let root =
                crate::sumeragi::certified_chain::authenticated_root(view).map_err(|error| {
                    EvidenceAdmissionError::Source(error.map_rejection(std::io::Error::other))
                })?;
            if root != (approval.instance(), predecessor.root_scope())
                || (view.height() == approval.facts().ledger_headers.len()
                    && (view.native_execution_tip() != Some(predecessor)
                        || view.native_execution_tip_predecessor.get().is_some()))
            {
                return Err(invalid("adopted evidence differs from the approved prefix"));
            }
            // TODO: start the reducer from authenticated predecessor generation, policy
            // and offence state before permitting even a suffix-only SCCP claim.
            require_no_sccp_claims(state)?;
            None
        } else if view.kura().checkpoint_prefix_height().is_none()
            && view.native_execution_tip().is_some_and(|tip| {
                tip.height() >= 2
                    && tip.root_scope()
                        == iroha_data_model::block::consensus::SumeragiRootScope::Global
            })
        {
            let read = crate::sumeragi::runtime_availability::history::sccp::SccpHistoryRead::new(
                HistoryCapture::for_sccp(state, view, generation)
                    .map_err(EvidenceAdmissionError::Source)?
                    .ok_or_else(|| invalid("SCCP restore lacks original native history"))?,
            );
            let reducer = crate::smartcontracts::isi::sccp::forgery::SccpRestore::new(
                state,
                read.tip_height(),
                read.budget(),
            )?;
            Some(SccpJob { read, reducer })
        } else {
            require_no_sccp_claims(state)?;
            None
        };
        let count = native_rows(&records)
            .filter(|(_, record, _)| matches!(record.attribution.scope, EvidenceScope::Lane(_)))
            .count();
        let budget = state.evidence_preparation_budget();
        let mut lanes =
            ChargedBuffer::new(count, budget).map_err(EvidencePreparationError::from)?;
        for (key, record, _) in native_rows(&records) {
            let EvidenceScope::Lane(scope) = record.attribution.scope else {
                continue;
            };
            let proof = record
                .native_evidence()
                .ok_or_else(|| invalid("SCCP material cannot enter native restoration"))?;
            if *key != evidence_key(proof)
                || scope.admission_parent_height.checked_add(1) != Some(record.recorded_at_height)
            {
                return Err(invalid("restored lane admission source differs"));
            }
            let capture = HistoryCapture::from_view(state, view, generation)
                .map_err(EvidenceAdmissionError::Source)?
                .ok_or_else(|| {
                    invalid("restored lane evidence lacks its original native execution tip")
                })?;
            let mut frame = ChargedBuffer::new(evidence_encoded_len(proof), budget)
                .map_err(EvidencePreparationError::from)?;
            frame
                .append(proof.native_frame())
                .map_err(|_| EvidencePreparationError::Invariant)?;
            let native = Evidence::decode_native_frame_in(frame.as_slice(), budget)?;
            let height = super::super::evidence_history::subject(&native).1;
            lanes
                .try_push(RestoredLane {
                    key: *key,
                    frame,
                    scope,
                    native,
                    read: LaneEvidenceRead::new(capture, scope, height),
                    verified: None,
                })
                .map_err(|_| EvidencePreparationError::Invariant)?;
        }
        Ok(Self {
            generation,
            tip: view.native_execution_tip(),
            lanes,
            sccp,
        })
    }
    pub(super) fn belongs_to_generation(&self, generation: u64) -> bool {
        self.generation == generation
    }
    fn matches(&self, state: &State, view: &StateView<'_>, generation: u64) -> bool {
        if !self.belongs_to_generation(generation) || self.tip != view.native_execution_tip() {
            return false;
        }
        let records = state.world.consensus_evidence.snapshot();
        let mut current = native_rows(&records)
            .filter(|(_, record, _)| matches!(record.attribution.scope, EvidenceScope::Lane(_)));
        self.lanes.as_slice().iter().all(|source| {
            current.next().is_some_and(|(key, record, _)| {
                *key == source.key
                    && record.attribution.scope == EvidenceScope::Lane(source.scope)
                    && record
                        .native_evidence()
                        .is_some_and(|proof| proof.native_frame() == source.frame.as_slice())
            })
        }) && current.next().is_none()
    }
    fn complete(&mut self, state: &State) -> Result<(), EvidenceAdmissionError> {
        if let Some(job) = &mut self.sccp {
            let budget = job.read.budget().clone();
            let network = job.read.network();
            job.read
                .poll::<EvidenceAdmissionError>(|source, instance| {
                    job.reducer
                        .consume(source, instance, network, &budget, state)
                })?;
        }
        for lane in self.lanes.as_mut_slice() {
            if lane.verified.is_none() {
                let verified = lane.read.poll(&lane.native)?;
                if Some(verified.tip()) != self.tip
                    || verified.scope() != EvidenceScope::Lane(lane.scope)
                {
                    return Err(EvidencePreparationError::Invariant.into());
                }
                lane.verified = Some(verified);
            }
        }
        Ok(())
    }
    pub(super) fn validate_sccp(&self) -> Result<(), EvidenceAdmissionError> {
        if let Some(job) = &self.sccp
            && (!job.read.is_complete() || !job.reducer.is_complete())
        {
            return Err(invalid(
                "SCCP original interval and both cuts are not sealed",
            ));
        }
        Ok(())
    }
    pub(super) fn verified(&self, key: &Hash) -> Option<&VerifiedNativeEvidence> {
        self.lanes
            .as_slice()
            .iter()
            .find(|lane| &lane.key == key)?
            .verified
            .as_ref()
    }
}

pub(super) fn validate(state: &State) -> Result<(), EvidenceAdmissionError> {
    let generation = state.state_view_generation();
    if !generation.is_multiple_of(2) {
        return Err(EvidencePreparationError::OriginalHistoryPending.into());
    }
    let Some(mut cache) = state.native_evidence_admission.try_lock() else {
        return Err(EvidencePreparationError::OriginalHistoryPending.into());
    };
    let view = state.view();
    cache.retain_generation(state, generation)?;
    if cache
        .restore
        .as_ref()
        .is_some_and(|read| !read.matches(state, &view, generation))
    {
        cache.restore = None;
    }
    if cache.restore.is_none() {
        cache.restore = Some(RestorationRead::capture(state, &view, generation)?);
    }
    drop(view);
    let result = cache
        .restore
        .as_mut()
        .expect("original restore cut")
        .complete(state);
    if let Err(error) = result {
        if !crate::state::is_stable_state_view_generation(generation, state.state_view_generation())
        {
            cache.restore = None;
            return Err(EvidencePreparationError::OriginalHistoryPending.into());
        }
        if !super::admission::retryable(&error) {
            cache.restore = None;
        }
        return Err(error);
    }
    let view = state.view();
    if !crate::state::is_stable_state_view_generation(generation, state.state_view_generation())
        || !cache
            .restore
            .as_ref()
            .expect("complete original restore cut")
            .matches(state, &view, generation)
    {
        cache.restore = None;
        return Err(EvidencePreparationError::OriginalHistoryPending.into());
    }
    let result = super::validate_persisted_records_inner(
        state,
        &view,
        cache
            .restore
            .as_ref()
            .expect("same verified original lane proofs"),
        state.evidence_preparation_budget(),
    );
    let result =
        if crate::state::is_stable_state_view_generation(generation, state.state_view_generation())
        {
            result
        } else {
            Err(EvidencePreparationError::OriginalHistoryPending.into())
        };
    if result.is_ok()
        || result
            .as_ref()
            .is_err_and(|error| !super::admission::retryable(error))
    {
        cache.restore = None;
    }
    result
}

#[test]
fn adopted_checkpoint_requires_claim_free_current_and_undo_evidence() {
    use crate::{
        state::{
            World,
            deserialize::KuraSeed,
            native_execution_tip::adoption_fixture,
            sccp_forgery_custody::{MaxGenerationPredecessor, initialize_max},
        },
        sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
    };
    let mut world = World::new();
    crate::runtime::keyed_state::install_for_test(&mut world);
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(world, 1_000)).unwrap();
    chain.commit(Vec::new());
    chain.commit(Vec::new());
    let snapshot = adoption_fixture::snapshot(&chain);
    let certificate = adoption_fixture::certificate(&chain);
    let record = certificate.record;
    let approval = certificate
        .verify(record.network, &record.id().unwrap())
        .unwrap();
    chain.kura().install_verified_adoption(approval).unwrap();
    let seed = KuraSeed {
        execution_budget: AllocationBudget::new(
            iroha_config::parameters::defaults::pipeline::IVM_EXECUTION_MAX_BYTES,
        ),
        lane_manifests: chain.state().lane_manifests.read().clone(),
        kura: chain.kura().clone(),
        query_handle: crate::query::store::LiveQueryStore::start_test(),
        #[cfg(feature = "telemetry")]
        telemetry: crate::telemetry::StateTelemetry::default(),
    };
    let mut restored = seed
        .into_state_from_json_str_with_configured_nexus(&snapshot, chain.state().nexus_snapshot())
        .unwrap();
    validate_persisted_records(&restored).expect("authenticated claim-free import");
    let budget = restored
        .world
        .sccp_forgery_offences
        .allocation_budget()
        .clone();
    for (current, undo) in [
        (Some(1), MaxGenerationPredecessor::Unchanged),
        (None, MaxGenerationPredecessor::Value(Some(1))),
    ] {
        restored.world.sccp_forgery_max_generation =
            initialize_max(current, undo, &budget).unwrap();
        let error = validate_persisted_records(&restored).unwrap_err();
        assert!(
            error.to_string().contains("no original Global history"),
            "{error}"
        );
    }
}
