use std::{collections::VecDeque, num::NonZeroU64, sync::Arc};

use crate::sumeragi::{
    InboundBlockMessage,
    message::BlockMessage,
    v2::{
        AdapterError, AdapterFingerprints, DecisionLocalProposalDisposition,
        DeferredAdmissionOrdinalSource, SumeragiV2Adapter, VerifiedHeightContext,
        classify_decided_local_proposal,
    },
    v2_block_sync::{CommitCertificateAdmissionError, V2BlockSyncDiscovery},
    v2_core::Generation,
    v2_runtime::RuntimeQueueConfig,
};
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair, Signature, SignatureOf};
use iroha_data_model::{
    block::{BlockHeader, BlockSignature, SignedBlock, consensus_v2 as wire},
    merge::MergeQuorumCertificate,
    peer::PeerId,
};
use tempfile::TempDir;

use super::*;

#[test]
fn post_finality_cleanup_accumulates_typed_warnings_in_order() {
    let mut outcome = PostFinalityCleanupOutcome::default();
    outcome.record(PostFinalityCleanupTarget::SafetyWal, "WAL directory sync");

    let mut storage_cleanup = PostFinalityCleanupOutcome::default();
    storage_cleanup.record(
        PostFinalityCleanupTarget::DurableBodies,
        "body worker disconnected",
    );
    storage_cleanup.record(
        PostFinalityCleanupTarget::PayloadChunks,
        "chunk root retained",
    );
    outcome.append(storage_cleanup);

    assert_eq!(outcome.warnings().len(), 3);
    assert_eq!(
        outcome
            .warnings()
            .iter()
            .map(PostFinalityCleanupWarning::target)
            .collect::<Vec<_>>(),
        vec![
            PostFinalityCleanupTarget::SafetyWal,
            PostFinalityCleanupTarget::DurableBodies,
            PostFinalityCleanupTarget::PayloadChunks,
        ]
    );
    assert_eq!(outcome.warnings()[0].reason(), "WAL directory sync");
    assert_eq!(
        PostFinalityCleanupTarget::CleanupWorker.as_str(),
        "cleanup_worker"
    );
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum RuntimeCompletion {
    BodyAvailable(EventTag, wire::PayloadManifest),
    BodyStored(
        EventTag,
        wire::ConsensusRound,
        wire::BlockSubject,
        DurableBodyReceipt,
    ),
    ValidationSucceeded(
        EventTag,
        wire::ConsensusRound,
        wire::BlockSubject,
        ValidatedBodyReceipt,
    ),
    ValidationFailed(EventTag, wire::ConsensusRound, wire::BlockSubject),
    Signature(EventTag, Vec<u8>),
    Application(EventTag, wire::BlockSubject),
    LocalProposal(
        EventTag,
        wire::PayloadManifest,
        DurableBodyReceipt,
        ValidatedBodyReceipt,
    ),
}

#[derive(Default)]
struct FakeRuntime {
    steps: VecDeque<Result<RuntimeStep<AdapterEffect>, String>>,
    completions: Vec<RuntimeCompletion>,
    reserved_body_available: Option<BodyAvailableReservation>,
    decided_body: Option<DurableDecision>,
    decision_on_next_step: Option<DurableDecision>,
    round_tag: Option<EventTag>,
    fail_enqueue: bool,
    fail_enqueue_hits: usize,
    panic_step: bool,
    scheduler_ownership_ready: bool,
    omit_scheduler_ownership: bool,
    reject_scheduler_ownership: bool,
    next_lifecycle_ordinal: u128,
    effect_owners: BTreeMap<Hash, RuntimeEffectOwnership>,
    external_lifecycle_owners: Vec<RuntimeLifecycleOwner>,
    external_lifecycle_owner_capacity: Option<usize>,
    active_view_producer_retained: bool,
    completed_proposal_fanouts: Vec<(wire::ConsensusRound, RuntimeEffectOwnership)>,
    leader_wire_terminal_batches: VecDeque<Vec<LeaderWireRuntimeTerminal>>,
    leader_wire_terminal_after_lock: Option<LeaderWireRuntimeTerminal>,
    leader_wire_terminal_after_decision: Option<LeaderWireRuntimeTerminal>,
}

/// Actual executor/runtime ownership projected without retaining a shadow
/// state machine. Fatal fail-stop metadata is deliberately excluded: a
/// rejected admission may latch it, but no body owner or accounting value
/// may change.
#[derive(Clone, Debug, PartialEq, Eq)]
struct BodyOwnershipProjection {
    next_work_id: u64,
    pending_fetches: BTreeMap<EffectWorkId, PendingFetch>,
    pending_stores: BTreeMap<EffectWorkId, PendingStore>,
    pending_validations: BTreeMap<EffectWorkId, PendingValidation>,
    deferred_merge_work: BTreeMap<EffectWorkId, HashOf<MergeLedgerEntry>>,
    body_pipeline_owners: BTreeMap<(wire::ConsensusRound, wire::BlockSubject), BodyPipelineOwner>,
    certified_work: BTreeMap<HashOf<wire::CertifiedBodyRequest>, EffectWorkId>,
    outstanding_request_hashes: BTreeSet<HashOf<wire::CertifiedBodyRequest>>,
    ready_bodies: BTreeMap<(wire::ConsensusRound, wire::BlockSubject), ReadyBody>,
    authenticated_genesis_body: Option<(wire::BlockSubject, Arc<[u8]>)>,
    retained_locked_body: Option<(wire::BlockSubject, Arc<[u8]>)>,
    ready_body_bytes: u64,
    pending_store_bytes: u64,
    recovered_bodies: BTreeMap<
        (wire::ConsensusRound, wire::BlockSubject),
        (wire::PayloadManifest, DurableBodyReceipt),
    >,
    durable_bodies: BTreeMap<(wire::ConsensusRound, wire::BlockSubject), DurableBodyReceipt>,
    validated_bodies: BTreeMap<(wire::ConsensusRound, wire::BlockSubject), ValidatedBodyReceipt>,
    rejected_bodies: BTreeMap<(wire::ConsensusRound, wire::BlockSubject), DurableBodyReceipt>,
    runtime_completions: Vec<RuntimeCompletion>,
    runtime_body_reservation: Option<BodyAvailableReservation>,
}

impl V2EffectExecutor<FakeRuntime> {
    fn body_ownership_projection(&self) -> BodyOwnershipProjection {
        BodyOwnershipProjection {
            next_work_id: self.next_work_id,
            pending_fetches: self.pending_fetches.clone(),
            pending_stores: self.pending_stores.clone(),
            pending_validations: self.pending_validations.clone(),
            deferred_merge_work: self.deferred_merge_work.clone(),
            body_pipeline_owners: self.body_pipeline_owners.clone(),
            certified_work: self.certified_work.clone(),
            outstanding_request_hashes: self.outstanding_requests.hashes(),
            ready_bodies: self.ready_bodies.clone(),
            authenticated_genesis_body: self.authenticated_genesis_body.clone(),
            retained_locked_body: self.retained_locked_body.clone(),
            ready_body_bytes: self.ready_body_bytes,
            pending_store_bytes: self.pending_store_bytes,
            recovered_bodies: self.recovered_bodies.clone(),
            durable_bodies: self.durable_bodies.clone(),
            validated_bodies: self.validated_bodies.clone(),
            rejected_bodies: self.rejected_bodies.clone(),
            runtime_completions: self.runtime.completions.clone(),
            runtime_body_reservation: self.runtime.reserved_body_available.clone(),
        }
    }
}

impl FakeRuntime {
    fn push(&mut self, completion: RuntimeCompletion) -> Result<(), EnqueueError> {
        if self.fail_enqueue {
            self.fail_enqueue_hits = self.fail_enqueue_hits.saturating_add(1);
            return Err(EnqueueError::Full);
        }
        self.completions.push(completion);
        Ok(())
    }

    fn test_effect_ownership(&mut self, effect: &AdapterEffect) -> RuntimeEffectOwnership {
        let mut identity = Vec::new();
        match effect {
            AdapterEffect::FetchBody { round, subject, .. }
            | AdapterEffect::StoreBody { round, subject, .. }
            | AdapterEffect::ValidateBody { round, subject, .. } => {
                identity.extend_from_slice(b"body-pipeline");
                identity.extend_from_slice(&round.encode());
                identity.extend_from_slice(&subject.encode());
            }
            AdapterEffect::Sign { request, .. } => {
                identity.extend_from_slice(b"sign");
                identity.extend_from_slice(&request.signature_preimage());
            }
            AdapterEffect::Apply {
                subject,
                certificate,
                ..
            } => {
                identity.extend_from_slice(b"apply");
                identity.extend_from_slice(&subject.encode());
                identity.extend_from_slice(&certificate.as_ref().encode());
            }
            AdapterEffect::Broadcast(message) => {
                identity.extend_from_slice(b"broadcast");
                identity.extend_from_slice(&message.encode());
            }
            AdapterEffect::EnterView { tag, .. } => {
                identity.extend_from_slice(b"enter-view");
                identity.extend_from_slice(&tag.height().to_le_bytes());
                identity.extend_from_slice(&tag.view().to_le_bytes());
            }
            AdapterEffect::ReportEquivocation { .. }
            | AdapterEffect::ReportInvalidCertifiedBody { .. } => {
                identity.extend_from_slice(format!("{effect:?}").as_bytes());
            }
        }
        let identity = Hash::new(identity);
        if let Some(existing) = self.effect_owners.get(&identity) {
            return existing.clone();
        }
        let tag = self
            .round_tag
            .unwrap_or_else(|| EventTag::new(1, 0, Generation::new(0)));
        let ownership = RuntimeEffectOwnership::fresh_for_test(tag, self.next_lifecycle_ordinal);
        self.next_lifecycle_ordinal = self.next_lifecycle_ordinal.saturating_add(1);
        self.effect_owners.insert(identity, ownership.clone());
        ownership
    }
}

impl EffectRuntime for FakeRuntime {
    fn step_effects(&mut self, _now: Instant) -> Result<RuntimeStep<AdapterEffect>, String> {
        assert!(!self.panic_step, "model safety-WAL step panic");
        if self.scheduler_ownership_ready {
            return Err("fake runtime scheduler owner was not consumed".to_owned());
        }
        let step = self.steps.pop_front().unwrap_or(Ok(RuntimeStep::Idle));
        if matches!(&step, Ok(RuntimeStep::Advanced(_)))
            && let Some(decision) = self.decision_on_next_step.take()
        {
            self.decided_body = Some(decision);
        }
        if step.is_ok() && !self.omit_scheduler_ownership {
            self.scheduler_ownership_ready = true;
        }
        step
    }

    fn step_recovery_effects(
        &mut self,
        now: Instant,
    ) -> Result<RuntimeStep<AdapterEffect>, String> {
        self.step_effects(now)
    }

    fn take_effect_ownership(
        &mut self,
        effects: &[AdapterEffect],
    ) -> Result<Vec<RuntimeEffectOwnership>, String> {
        Ok(effects
            .iter()
            .map(|effect| self.test_effect_ownership(effect))
            .collect())
    }

    fn take_leader_wire_runtime_terminals(
        &mut self,
    ) -> Result<Vec<LeaderWireRuntimeTerminal>, String> {
        Ok(self
            .leader_wire_terminal_batches
            .pop_front()
            .unwrap_or_default())
    }

    fn set_external_lifecycle_owners(
        &mut self,
        owners: Vec<RuntimeLifecycleOwner>,
    ) -> Result<(), String> {
        if self
            .external_lifecycle_owner_capacity
            .is_some_and(|capacity| owners.len() > capacity)
        {
            return Err("fake external lifecycle-owner capacity exceeded".to_owned());
        }
        self.external_lifecycle_owners = owners;
        Ok(())
    }

    fn configure_external_lifecycle_owner_capacity(
        &mut self,
        max_pending_work: usize,
    ) -> Result<(), String> {
        self.external_lifecycle_owner_capacity = Some(
            max_pending_work
                .checked_add(MAX_EFFECTS_PER_STEP)
                .ok_or_else(|| "fake external lifecycle-owner capacity overflowed".to_owned())?,
        );
        Ok(())
    }

    fn reconcile_active_view_producer(
        &mut self,
        _tag: EventTag,
        retain: bool,
    ) -> Result<(), String> {
        self.active_view_producer_retained = retain;
        Ok(())
    }

    fn complete_active_view_producer_after_proposal_fanout(
        &mut self,
        proposal_round: wire::ConsensusRound,
        ownership: &RuntimeEffectOwnership,
    ) -> Result<(), String> {
        if self.active_view_producer_retained {
            self.active_view_producer_retained = false;
            self.completed_proposal_fanouts
                .push((proposal_round, ownership.clone()));
        }
        Ok(())
    }

    fn mint_local_proposal_effect_ownership(
        &mut self,
        tag: EventTag,
        manifest: &wire::PayloadManifest,
    ) -> Result<RuntimeEffectOwnership, String> {
        let mut semantic = Vec::from(b"body-pipeline".as_slice());
        semantic.extend_from_slice(&manifest.round.encode());
        semantic.extend_from_slice(&manifest.subject.encode());
        let identity = Hash::new(semantic);
        if let Some(existing) = self.effect_owners.get(&identity) {
            return Ok(existing.clone());
        }
        let ownership = RuntimeEffectOwnership::fresh_for_test(tag, self.next_lifecycle_ordinal);
        self.next_lifecycle_ordinal = self.next_lifecycle_ordinal.saturating_add(1);
        self.effect_owners.insert(identity, ownership.clone());
        Ok(ownership)
    }

    fn take_scheduler_ownership(&mut self) -> Result<(), String> {
        if self.reject_scheduler_ownership {
            return Err("fake runtime scheduler owner was invalid".to_owned());
        }
        if !self.scheduler_ownership_ready {
            return Err("fake runtime scheduler owner was missing".to_owned());
        }
        self.scheduler_ownership_ready = false;
        Ok(())
    }

    fn authoritative_tag(&self) -> Option<EventTag> {
        self.round_tag
    }

    fn decided_body(&self) -> Result<Option<DurableDecision>, String> {
        Ok(self.decided_body)
    }

    fn reserve_body_available(
        &mut self,
        tag: EventTag,
        manifest: wire::PayloadManifest,
    ) -> Result<BodyAvailableReservation, EnqueueError> {
        let mut logical_owners = 0usize;
        let mut exact_owners = 0usize;
        for completion in &self.completions {
            if let RuntimeCompletion::BodyAvailable(queued_tag, queued_manifest) = completion
                && *queued_tag == tag
                && queued_manifest.round == manifest.round
                && queued_manifest.subject == manifest.subject
            {
                logical_owners = logical_owners.saturating_add(1);
                exact_owners =
                    exact_owners.saturating_add(usize::from(queued_manifest == &manifest));
            }
        }
        match (logical_owners, exact_owners) {
            (1, 1) => return Ok(BodyAvailableReservation::coalesced(tag, manifest)),
            (0, 0) => {}
            _ => return Err(EnqueueError::DuplicateCompletionOwnership),
        }
        if let Some(existing) = &self.reserved_body_available {
            let expected = BodyAvailableReservation::reserved(tag, manifest.clone());
            if existing == &expected {
                return Ok(existing.clone());
            }
            return Err(EnqueueError::DuplicateCompletionOwnership);
        }
        if self.fail_enqueue {
            self.fail_enqueue_hits = self.fail_enqueue_hits.saturating_add(1);
            return Err(EnqueueError::Full);
        }
        if self.completions.len() >= 16 {
            return Err(EnqueueError::Full);
        }
        let reservation = BodyAvailableReservation::reserved(tag, manifest);
        self.reserved_body_available = Some(reservation.clone());
        Ok(reservation)
    }

    fn commit_body_available(
        &mut self,
        reservation: BodyAvailableReservation,
    ) -> Result<(), EnqueueError> {
        if !reservation.owns_new_slot() {
            return Ok(());
        }
        if self.reserved_body_available.as_ref() != Some(&reservation) {
            return Err(EnqueueError::FailClosed);
        }
        self.reserved_body_available = None;
        self.completions.push(RuntimeCompletion::BodyAvailable(
            reservation.tag(),
            reservation.manifest().clone(),
        ));
        Ok(())
    }

    fn abort_body_available(&mut self, reservation: BodyAvailableReservation) {
        let _retained_exact_owner = !reservation.owns_new_slot()
            || self.reserved_body_available.as_ref() == Some(&reservation);
    }

    fn rebind_body_available(
        &mut self,
        previous: EventTag,
        rebound: EventTag,
        manifest: &wire::PayloadManifest,
    ) -> Result<bool, String> {
        let mut rebound_count = 0usize;
        for completion in &mut self.completions {
            if let RuntimeCompletion::BodyAvailable(tag, queued) = completion
                && *tag == previous
                && queued == manifest
            {
                *tag = rebound;
                rebound_count = rebound_count.saturating_add(1);
            }
        }
        if rebound_count > 1 {
            return Err("duplicate queued body-available completions".to_owned());
        }
        Ok(rebound_count == 1)
    }

    fn retire_body_available(
        &mut self,
        tag: EventTag,
        manifest: &wire::PayloadManifest,
    ) -> Result<bool, String> {
        let before = self.completions.len();
        self.completions.retain(|completion| {
            !matches!(
                completion,
                RuntimeCompletion::BodyAvailable(queued_tag, queued_manifest)
                    if *queued_tag == tag && queued_manifest == manifest
            )
        });
        let retired = before.saturating_sub(self.completions.len());
        if retired > 1 {
            return Err("duplicate queued body-available completions".to_owned());
        }
        Ok(retired == 1)
    }

    fn retire_body_pipeline_completions(
        &mut self,
        tag: EventTag,
        round: wire::ConsensusRound,
        subject: wire::BlockSubject,
    ) -> Result<RetiredBodyPipelineCompletions, String> {
        let mut retired = RetiredBodyPipelineCompletions::default();
        self.completions.retain(|completion| {
            let remove = match completion {
                RuntimeCompletion::BodyAvailable(queued_tag, manifest)
                    if *queued_tag == tag
                        && manifest.round == round
                        && manifest.subject == subject =>
                {
                    retired.record_body_available();
                    true
                }
                RuntimeCompletion::BodyStored(queued_tag, queued_round, queued_subject, _)
                    if *queued_tag == tag
                        && *queued_round == round
                        && *queued_subject == subject =>
                {
                    retired.record_body_stored();
                    true
                }
                RuntimeCompletion::ValidationSucceeded(
                    queued_tag,
                    queued_round,
                    queued_subject,
                    _,
                )
                | RuntimeCompletion::ValidationFailed(queued_tag, queued_round, queued_subject)
                    if *queued_tag == tag
                        && *queued_round == round
                        && *queued_subject == subject =>
                {
                    retired.record_validation();
                    true
                }
                RuntimeCompletion::LocalProposal(queued_tag, manifest, ..)
                    if *queued_tag == tag
                        && manifest.round == round
                        && manifest.subject == subject =>
                {
                    retired.record_local_proposal();
                    true
                }
                RuntimeCompletion::BodyAvailable(..)
                | RuntimeCompletion::BodyStored(..)
                | RuntimeCompletion::ValidationSucceeded(..)
                | RuntimeCompletion::ValidationFailed(..)
                | RuntimeCompletion::Signature(..)
                | RuntimeCompletion::Application(..)
                | RuntimeCompletion::LocalProposal(..) => false,
            };
            !remove
        });
        Ok(retired)
    }

    fn retire_unsafe_proposals_for_lock(
        &mut self,
        _locked_round: wire::ConsensusRound,
        _locked_subject: wire::BlockSubject,
    ) -> Result<usize, String> {
        if let Some(terminal) = self.leader_wire_terminal_after_lock.take() {
            self.leader_wire_terminal_batches.push_back(vec![terminal]);
        }
        Ok(0)
    }

    fn retire_proposal_work_after_decision(
        &mut self,
        decision_round: wire::ConsensusRound,
        decision_subject: wire::BlockSubject,
        decision_commitment: wire::ExecutionCommitment,
    ) -> Result<DecisionProposalRetirement, String> {
        let decision_tag = self.round_tag.unwrap_or_else(|| {
            EventTag::new(
                decision_round.height,
                decision_round.view,
                Generation::new(7),
            )
        });
        let mut retainable = 0usize;
        let mut recovery_only = 0usize;
        let mut conflicting = 0usize;
        for completion in &self.completions {
            let RuntimeCompletion::LocalProposal(
                queued_tag,
                manifest,
                durable_receipt,
                validated_receipt,
            ) = completion
            else {
                continue;
            };
            match classify_decided_local_proposal(
                *queued_tag,
                manifest,
                durable_receipt,
                validated_receipt,
                decision_tag,
                decision_round,
                decision_subject,
                decision_commitment,
            ) {
                Some(DecisionLocalProposalDisposition::Retain) => {
                    retainable = retainable.saturating_add(1);
                }
                Some(DecisionLocalProposalDisposition::RetireForRecovery) => {
                    recovery_only = recovery_only.saturating_add(1);
                }
                Some(DecisionLocalProposalDisposition::Conflict) => {
                    conflicting = conflicting.saturating_add(1);
                }
                None => {}
            }
        }
        if conflicting != 0 {
            return Err(
                "decided local-proposal evidence conflicts with the durable Decision".to_owned(),
            );
        }
        if retainable.saturating_add(recovery_only) > 1 {
            return Err("duplicate exact decided local-proposal completions".to_owned());
        }
        self.completions.retain(|completion| {
            if let RuntimeCompletion::LocalProposal(
                queued_tag,
                manifest,
                durable_receipt,
                validated_receipt,
            ) = completion
                && manifest.round.height == decision_round.height
            {
                return matches!(
                    classify_decided_local_proposal(
                        *queued_tag,
                        manifest,
                        durable_receipt,
                        validated_receipt,
                        decision_tag,
                        decision_round,
                        decision_subject,
                        decision_commitment,
                    ),
                    Some(DecisionLocalProposalDisposition::Retain)
                );
            }
            true
        });
        if let Some(terminal) = self.leader_wire_terminal_after_decision.take() {
            self.leader_wire_terminal_batches.push_back(vec![terminal]);
        }
        Ok(DecisionProposalRetirement::new(
            (retainable == 1).then_some(decision_tag),
            recovery_only,
        ))
    }

    fn enqueue_body_stored(
        &mut self,
        tag: EventTag,
        round: wire::ConsensusRound,
        subject: wire::BlockSubject,
        receipt: DurableBodyReceipt,
    ) -> Result<(), EnqueueError> {
        self.push(RuntimeCompletion::BodyStored(tag, round, subject, receipt))
    }

    fn enqueue_validation_succeeded(
        &mut self,
        tag: EventTag,
        round: wire::ConsensusRound,
        subject: wire::BlockSubject,
        receipt: ValidatedBodyReceipt,
    ) -> Result<(), EnqueueError> {
        self.push(RuntimeCompletion::ValidationSucceeded(
            tag, round, subject, receipt,
        ))
    }

    fn enqueue_validation_failed(
        &mut self,
        tag: EventTag,
        round: wire::ConsensusRound,
        subject: wire::BlockSubject,
    ) -> Result<(), EnqueueError> {
        self.push(RuntimeCompletion::ValidationFailed(tag, round, subject))
    }

    fn enqueue_validation_failures_atomically(
        &mut self,
        failures: &[(EventTag, wire::ConsensusRound, wire::BlockSubject)],
    ) -> Result<(), EnqueueError> {
        if self.fail_enqueue {
            self.fail_enqueue_hits = self.fail_enqueue_hits.saturating_add(1);
            return Err(EnqueueError::Full);
        }
        self.completions.extend(
            failures.iter().copied().map(|(tag, round, subject)| {
                RuntimeCompletion::ValidationFailed(tag, round, subject)
            }),
        );
        Ok(())
    }

    fn enqueue_signature(&mut self, tag: EventTag, signature: Vec<u8>) -> Result<(), EnqueueError> {
        self.push(RuntimeCompletion::Signature(tag, signature))
    }

    fn enqueue_application_completed(
        &mut self,
        tag: EventTag,
        subject: wire::BlockSubject,
    ) -> Result<(), EnqueueError> {
        self.push(RuntimeCompletion::Application(tag, subject))
    }

    fn enqueue_local_proposal(
        &mut self,
        tag: EventTag,
        manifest: wire::PayloadManifest,
        durable_receipt: DurableBodyReceipt,
        validated_receipt: ValidatedBodyReceipt,
    ) -> Result<(), EnqueueError> {
        self.push(RuntimeCompletion::LocalProposal(
            tag,
            manifest,
            durable_receipt,
            validated_receipt,
        ))
    }

    fn verify_certificate(
        &self,
        context: &wire::HeightContext,
        certificate: &wire::QuorumCertificate,
    ) -> Result<(), String> {
        certificate
            .validate(context)
            .map_err(|error| error.to_string())
    }

    fn queued_commands(&self) -> usize {
        self.completions.len()
    }

    fn remaining_completion_capacity(&self) -> usize {
        16usize.saturating_sub(
            self.completions
                .len()
                .saturating_add(usize::from(self.reserved_body_available.is_some())),
        )
    }

    fn queue_snapshot(&self, _now: Instant) -> RuntimeQueueSnapshot {
        let empty = RuntimeQueueLaneSnapshot {
            depth: 0,
            capacity: 16,
            oldest_age: None,
            max_service_debt: 0,
        };
        RuntimeQueueSnapshot {
            normal: empty,
            progress: empty,
            completion: RuntimeQueueLaneSnapshot {
                depth: self.completions.len(),
                ..empty
            },
        }
    }

    fn watchdog_threshold(&self) -> Duration {
        Duration::from_secs(12)
    }
}

#[derive(Default)]
struct FakeServices {
    _body_directory: Option<TempDir>,
    body_store: Option<V2BodyStore>,
    requester_key: Option<KeyPair>,
    effect_service_order: Vec<&'static str>,
    sign_tasks: Vec<ConsensusSignTask>,
    cancelled_signatures: Vec<EffectWorkId>,
    retired_outbound_subjects: Vec<wire::BlockSubject>,
    retired_all_outbound: usize,
    retired_candidate_work: usize,
    broadcasts: Vec<wire::ConsensusMessageV2>,
    fetch_tasks: Vec<BodyFetchTask>,
    cancelled_fetches: Vec<EffectWorkId>,
    completed_reconstruction_fetches: Vec<EffectWorkId>,
    completed_certified_fetches: Vec<EffectWorkId>,
    chunks: Vec<EffectWorkId>,
    reject_authenticated_chunks: bool,
    store_tasks: Vec<BodyStoreTask>,
    cancelled_stores: Vec<EffectWorkId>,
    inflight_stores: BTreeSet<EffectWorkId>,
    validation_tasks: Vec<BodyValidationTask>,
    cancelled_validations: Vec<EffectWorkId>,
    deferred_merge_sidecars: Vec<(
        EffectWorkId,
        wire::ConsensusRound,
        wire::BlockSubject,
        CertifiedMergeLedgerReference,
    )>,
    apply_tasks: Vec<ApplyTask>,
    entered_views: Vec<EventTag>,
    equivocations: Vec<(PeerId, wire::ConsensusRound, EquivocationKind)>,
    invalid_bodies: Vec<wire::BlockSubject>,
    rejected_validations: Vec<String>,
    statuses: Vec<EffectExecutorStatus>,
    closed: Vec<String>,
    fail_on: Option<&'static str>,
    fail_on_call: Option<(&'static str, usize)>,
    retry_certified_fetch_once: bool,
    operation_calls: BTreeMap<&'static str, usize>,
    validation_error: Option<String>,
    leader_wire_terminals: Vec<LeaderWireRuntimeTerminal>,
    decision_serve_reconciliation_pending: bool,
    durable_serve_decision: Option<wire::BlockSubject>,
}

impl FakeServices {
    fn check(&mut self, operation: &'static str) -> Result<(), String> {
        let call = *self
            .operation_calls
            .entry(operation)
            .and_modify(|count| *count = count.saturating_add(1))
            .or_insert(1);
        if self.fail_on == Some(operation) {
            self.fail_on = None;
            Err(format!("{operation} failed"))
        } else if self.fail_on_call == Some((operation, call)) {
            self.fail_on_call = None;
            Err(format!("{operation} call {call} failed"))
        } else {
            Ok(())
        }
    }

    fn execute_store(&mut self, work_id: EffectWorkId) -> BodyStoreCompletion {
        let task = self
            .store_tasks
            .iter()
            .rev()
            .find(|task| task.id() == work_id)
            .expect("store task")
            .clone();
        self.body_store
            .as_mut()
            .expect("body store service")
            .execute_store_task(&task)
            .expect("execute durable store task")
    }

    fn execute_validation(&mut self, work_id: EffectWorkId) -> BodyValidationCompletion {
        let task = self
            .validation_tasks
            .iter()
            .rev()
            .find(|task| task.id() == work_id)
            .expect("validation task");
        let rejection = self.validation_error.clone();
        let execution_commitment = fixture_execution_commitment();
        self.body_store
            .as_mut()
            .expect("body store service")
            .execute_validation_task(task, move |_| match rejection {
                Some(reason) => Err(reason),
                None => Ok(execution_commitment),
            })
            .expect("execute deterministic validation task")
    }
}

impl V2EffectServices for FakeServices {
    type Error = String;

    fn begin_decision_serve_reconciliation(&mut self) -> Result<(), Self::Error> {
        self.check("begin-decision-serve-reconciliation")?;
        if self.decision_serve_reconciliation_pending {
            return Err("Decision/Serve reconciliation fence is already active".to_owned());
        }
        self.decision_serve_reconciliation_pending = true;
        Ok(())
    }

    fn finish_decision_serve_reconciliation(
        &mut self,
        decided_subject: Option<wire::BlockSubject>,
    ) -> Result<(), Self::Error> {
        self.check("finish-decision-serve-reconciliation")?;
        if !self.decision_serve_reconciliation_pending {
            return Err("Decision/Serve reconciliation fence is not active".to_owned());
        }
        match (self.durable_serve_decision, decided_subject) {
            (Some(retained), Some(observed)) if retained != observed => {
                return Err("one height published two durable Serve Decision subjects".to_owned());
            }
            (Some(_), None) => {
                return Err(
                    "runtime lost its durable Decision while clearing the Serve admission fence"
                        .to_owned(),
                );
            }
            (None, Some(observed)) => self.durable_serve_decision = Some(observed),
            (Some(_), Some(_)) | (None, None) => {}
        }
        self.decision_serve_reconciliation_pending = false;
        Ok(())
    }

    fn complete_leader_wire_runtime_terminal(
        &mut self,
        terminal: LeaderWireRuntimeTerminal,
    ) -> Result<(), Self::Error> {
        self.check("leader-wire-terminal")?;
        self.leader_wire_terminals.push(terminal);
        Ok(())
    }

    fn enqueue_consensus_sign(&mut self, task: ConsensusSignTask) -> Result<(), Self::Error> {
        self.check("sign")?;
        self.effect_service_order.push("sign");
        self.sign_tasks.push(task);
        Ok(())
    }

    fn cancel_consensus_sign(&mut self, work_id: EffectWorkId) -> Result<(), Self::Error> {
        self.check("cancel-sign")?;
        self.cancelled_signatures.push(work_id);
        Ok(())
    }

    fn retire_outbound_payload_for_subject(
        &mut self,
        subject: wire::BlockSubject,
    ) -> Result<(), Self::Error> {
        self.check("retire-outbound-subject")?;
        self.retired_outbound_subjects.push(subject);
        Ok(())
    }

    fn retire_all_outbound_payloads(&mut self) -> Result<(), Self::Error> {
        self.check("retire-all-outbound")?;
        self.retired_all_outbound = self.retired_all_outbound.saturating_add(1);
        Ok(())
    }

    fn retire_candidate_work_after_decision(
        &mut self,
        _decision_round: wire::ConsensusRound,
        _decision_subject: wire::BlockSubject,
    ) -> Result<(), Self::Error> {
        self.check("retire-candidate-work")?;
        self.retired_candidate_work = self.retired_candidate_work.saturating_add(1);
        Ok(())
    }

    fn broadcast_consensus(
        &mut self,
        message: wire::ConsensusMessageV2,
    ) -> Result<(), Self::Error> {
        self.check("broadcast")?;
        self.effect_service_order.push("broadcast");
        self.broadcasts.push(message);
        Ok(())
    }

    fn sign_body_request(&mut self, preimage: &[u8]) -> Result<Vec<u8>, Self::Error> {
        self.check("body-sign")?;
        let key = self
            .requester_key
            .as_ref()
            .ok_or_else(|| "missing requester key".to_owned())?;
        Ok(Signature::new(key.private_key(), preimage)
            .payload()
            .to_vec())
    }

    fn enqueue_body_fetch(&mut self, task: BodyFetchTask) -> Result<(), Self::Error> {
        self.check("fetch")?;
        self.fetch_tasks.push(task);
        Ok(())
    }

    fn rebind_body_fetch(
        &mut self,
        previous: &BodyFetchTask,
        rebound: BodyFetchTask,
    ) -> Result<(), Self::Error> {
        self.check("rebind-fetch")?;
        if !rebound.rebinds_consumer_of(previous) {
            return Err("invalid body-fetch consumer rebind".to_owned());
        }
        let owned = self
            .fetch_tasks
            .iter_mut()
            .rev()
            .find(|task| task.id() == previous.id())
            .ok_or_else(|| "body-fetch consumer rebind has no service owner".to_owned())?;
        if owned != previous {
            return Err("body-fetch consumer rebind differs from service ownership".to_owned());
        }
        *owned = rebound;
        Ok(())
    }

    fn cancel_body_fetch(&mut self, task: &BodyFetchTask) -> Result<(), Self::Error> {
        self.check("cancel-fetch")?;
        self.cancelled_fetches.push(task.id());
        Ok(())
    }

    fn complete_body_reconstruction_fetch(
        &mut self,
        task: &BodyFetchTask,
    ) -> Result<(), Self::Error> {
        self.check("complete-reconstruction-fetch")?;
        self.completed_reconstruction_fetches.push(task.id());
        Ok(())
    }

    fn complete_certified_body_fetch(
        &mut self,
        task: &BodyFetchTask,
    ) -> Result<CertifiedBodyFetchCompletionDisposition, Self::Error> {
        if self.retry_certified_fetch_once {
            self.retry_certified_fetch_once = false;
            return Ok(CertifiedBodyFetchCompletionDisposition::Retryable);
        }
        self.check("complete-certified-fetch")?;
        self.completed_certified_fetches.push(task.id());
        Ok(CertifiedBodyFetchCompletionDisposition::Completed)
    }

    fn accept_authenticated_chunk(
        &mut self,
        task: &BodyFetchTask,
        _chunk: AuthenticatedPayloadChunk,
    ) -> Result<AuthenticatedChunkDisposition, Self::Error> {
        self.check("chunk")?;
        self.chunks.push(task.id());
        Ok(if self.reject_authenticated_chunks {
            AuthenticatedChunkDisposition::Rejected
        } else {
            AuthenticatedChunkDisposition::Accepted
        })
    }

    fn enqueue_body_store(&mut self, task: BodyStoreTask) -> Result<(), Self::Error> {
        self.check("store")?;
        self.store_tasks.push(task);
        Ok(())
    }

    fn cancel_body_store(&mut self, work_id: EffectWorkId) -> Result<bool, Self::Error> {
        self.check("cancel-store")?;
        self.cancelled_stores.push(work_id);
        Ok(!self.inflight_stores.contains(&work_id))
    }

    fn enqueue_body_validation(&mut self, task: BodyValidationTask) -> Result<(), Self::Error> {
        self.check("validation")?;
        self.validation_tasks.push(task);
        Ok(())
    }

    fn cancel_body_validation(&mut self, work_id: EffectWorkId) -> Result<(), Self::Error> {
        self.check("cancel-validation")?;
        self.cancelled_validations.push(work_id);
        Ok(())
    }

    fn work_deferred_for_merge_sidecar(
        &mut self,
        work_id: EffectWorkId,
        round: wire::ConsensusRound,
        subject: wire::BlockSubject,
        reference: &CertifiedMergeLedgerReference,
    ) -> Result<(), Self::Error> {
        self.check("merge-sidecar")?;
        self.deferred_merge_sidecars
            .push((work_id, round, subject, reference.clone()));
        Ok(())
    }

    fn enqueue_apply(&mut self, task: ApplyTask) -> Result<(), Self::Error> {
        self.check("apply")?;
        self.apply_tasks.push(task);
        Ok(())
    }

    fn entered_view(
        &mut self,
        tag: EventTag,
        _certificate: wire::TimeoutCertificate,
    ) -> Result<(), Self::Error> {
        self.check("view")?;
        self.entered_views.push(tag);
        Ok(())
    }

    fn report_equivocation(
        &mut self,
        offender: PeerId,
        round: wire::ConsensusRound,
        kind: EquivocationKind,
    ) -> Result<(), Self::Error> {
        self.check("equivocation")?;
        self.effect_service_order.push("equivocation");
        self.equivocations.push((offender, round, kind));
        Ok(())
    }

    fn report_invalid_certified_body(
        &mut self,
        subject: wire::BlockSubject,
        _certificate: wire::QuorumCertificate,
    ) -> Result<(), Self::Error> {
        self.check("invalid-body")?;
        self.effect_service_order.push("invalid-body");
        self.invalid_bodies.push(subject);
        Ok(())
    }

    fn validation_rejected(
        &mut self,
        _round: wire::ConsensusRound,
        _subject: wire::BlockSubject,
        reason: &str,
    ) {
        self.rejected_validations.push(reason.to_owned());
    }

    fn publish_effect_status(&mut self, status: &EffectExecutorStatus) -> Result<(), Self::Error> {
        self.check("status")?;
        self.statuses.push(status.clone());
        Ok(())
    }

    fn fail_closed(&mut self, reason: &str) {
        self.closed.push(reason.to_owned());
    }
}

fn fixture_validator_keys(algorithm: Algorithm, reason: &'static str) -> Vec<KeyPair> {
    let mut keys = (1_u8..=4)
        .map(|seed| KeyPair::try_from_seed(vec![seed; 32], algorithm).expect(reason))
        .collect::<Vec<_>>();
    keys.sort_by(|left, right| left.public_key().cmp(right.public_key()));
    keys
}

fn fixture_height_context(
    chain_id: &'static str,
    validator_keys: &[KeyPair],
    quorum_reason: &'static str,
    nexus_context: &'static [u8],
    leader_seed: [u8; 32],
) -> wire::HeightContext {
    let roster = validator_keys
        .iter()
        .map(|key| wire::ValidatorPower {
            validator: PeerId::new(key.public_key().clone()),
            power: 1,
        })
        .collect::<Vec<_>>();
    wire::HeightContext {
        chain_id: chain_id.into(),
        protocol_version: wire::PROTOCOL_VERSION,
        height: 1,
        epoch: 0,
        epoch_end_height: 100,
        next_epoch_snapshot: None,
        mode: wire::ConsensusMode::Permissioned,
        parent_commit_qc: None,
        snapshot_bootstrap: None,
        roster: roster.clone(),
        quorum: wire::DualQuorum::from_roster(&roster).expect(quorum_reason),
        nexus_amx_context_hash: Hash::new(nexus_context),
        execution_policy_hash: Hash::new(b"test execution policy"),
        da_layout: wire::DataAvailabilityLayout {
            encoding: wire::PayloadEncoding::Plain,
            chunk_size_bytes: 1_048_576,
            data_shards: 0,
            parity_shards: 0,
            max_payload_size_bytes: 1_048_576,
            max_chunk_count: 1,
        },
        leader_seed,
    }
}

fn fixture_block_manifest(
    context: &wire::HeightContext,
    validator_keys: &[KeyPair],
    timestamp_ms: u64,
    signature_reason: &'static str,
    body_reason: &'static str,
    manifest_reason: &'static str,
) -> (
    SignedBlock,
    Vec<u8>,
    wire::BlockSubject,
    wire::PayloadManifest,
) {
    let round = round(context, 0);
    let header = BlockHeader::new(
        NonZeroU64::new(1).expect("height"),
        None,
        None,
        None,
        timestamp_ms,
        0,
    );
    let signature = SignatureOf::try_from_hash(validator_keys[0].private_key(), header.hash())
        .expect(signature_reason);
    let block = SignedBlock::presigned(BlockSignature::new(0, signature), header, Vec::new());
    let body = block.encode_wire().expect(body_reason);
    let subject = wire::BlockSubject {
        parent_block_hash: None,
        block_hash: block.hash(),
        payload_hash: Hash::new(&body),
    };
    let manifest = wire::PayloadManifest::derive(
        context,
        round,
        subject,
        u64::try_from(body.len()).expect("body length"),
        std::slice::from_ref(&body),
    )
    .expect(manifest_reason);
    (block, body, subject, manifest)
}

fn signed_quorum_certificate(
    validator_keys: &[KeyPair],
    round: wire::ConsensusRound,
    subject: wire::BlockSubject,
    phase: wire::GlobalPhase,
    execution_commitment: wire::ExecutionCommitment,
    aggregate_reason: &'static str,
) -> wire::QuorumCertificate {
    let signers = vec![0, 1, 2];
    let preimage = wire::Vote {
        round,
        proposal_round: round,
        phase,
        subject,
        execution_commitment,
        signer: signers[0],
        signature: Vec::new(),
    }
    .signature_preimage();
    let shares = signers
        .iter()
        .map(|signer| {
            Signature::new(
                validator_keys[usize::try_from(*signer).expect("small signer index")].private_key(),
                &preimage,
            )
            .payload()
            .to_vec()
        })
        .collect::<Vec<_>>();
    let share_refs = shares.iter().map(Vec::as_slice).collect::<Vec<_>>();
    wire::QuorumCertificate {
        round,
        proposal_round: round,
        phase,
        subject,
        execution_commitment,
        signers,
        aggregate_signature: iroha_crypto::bls_normal_aggregate_signatures(&share_refs)
            .expect(aggregate_reason),
    }
}

struct Fixture {
    context: wire::HeightContext,
    validator_keys: Vec<KeyPair>,
    requester_key: KeyPair,
    block: SignedBlock,
    body: Vec<u8>,
    manifest: wire::PayloadManifest,
}

impl Fixture {
    fn new() -> Self {
        let validator_keys =
            fixture_validator_keys(Algorithm::Ed25519, "deterministic validator key");
        let context = fixture_height_context(
            "v2-effect-executor-test",
            &validator_keys,
            "quorum",
            b"nexus amx context",
            [0x33; 32],
        );
        let (block, body, _, manifest) = fixture_block_manifest(
            &context,
            &validator_keys,
            1_000,
            "block signature",
            "canonical body",
            "manifest",
        );
        let requester_key =
            KeyPair::try_from_seed(vec![99; 32], Algorithm::Ed25519).expect("requester key");
        Self {
            context,
            validator_keys,
            requester_key,
            block,
            body,
            manifest,
        }
    }

    fn services(&self) -> FakeServices {
        let directory = TempDir::new().expect("body-store directory");
        let body_store = V2BodyStore::open_with_policy(
            directory.path(),
            self.context.clone(),
            BlockSignaturePolicy::GenesisAuthority(self.validator_keys[0].public_key().clone()),
        )
        .expect("body-store service");
        FakeServices {
            _body_directory: Some(directory),
            body_store: Some(body_store),
            requester_key: Some(self.requester_key.clone()),
            ..FakeServices::default()
        }
    }

    fn executor(&self, config: EffectQueueConfig) -> V2EffectExecutor<FakeRuntime> {
        V2EffectExecutor::with_runtime(
            FakeRuntime {
                round_tag: Some(tag(0)),
                ..FakeRuntime::default()
            },
            BTreeMap::new(),
            self.context.clone(),
            PeerId::new(self.requester_key.public_key().clone()),
            Some(0),
            config,
        )
        .expect("effect executor")
    }

    fn executor_and_services(
        &self,
        config: EffectQueueConfig,
    ) -> (V2EffectExecutor<FakeRuntime>, FakeServices) {
        (self.executor(config), self.services())
    }

    fn qc(&self, phase: wire::GlobalPhase) -> wire::QuorumCertificate {
        wire::QuorumCertificate {
            round: self.manifest.round,
            proposal_round: self.manifest.round,
            phase,
            subject: self.manifest.subject,
            execution_commitment: fixture_execution_commitment(),
            signers: vec![0, 1, 2],
            aggregate_signature: vec![1],
        }
    }

    fn signed_response(
        &self,
        request_hash: HashOf<wire::CertifiedBodyRequest>,
    ) -> wire::CertifiedBodyResponse {
        self.signed_response_with(request_hash, self.manifest.clone(), 0)
    }

    fn signed_response_with(
        &self,
        request_hash: HashOf<wire::CertifiedBodyRequest>,
        manifest: wire::PayloadManifest,
        responder: wire::ValidatorIndex,
    ) -> wire::CertifiedBodyResponse {
        signed_certified_response_fields(
            &self.validator_keys,
            request_hash,
            manifest,
            self.body.clone(),
            responder,
        )
    }
}

fn fixture_parts(
    config: EffectQueueConfig,
) -> (Fixture, V2EffectExecutor<FakeRuntime>, FakeServices) {
    let fixture = Fixture::new();
    let (executor, services) = fixture.executor_and_services(config);
    (fixture, executor, services)
}

fn fixture_with_certified_fetch(
    reason: &'static str,
) -> (Fixture, V2EffectExecutor<FakeRuntime>, FakeServices) {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    let certificate = fixture.qc(wire::GlobalPhase::Prepare);
    let sources = certified_sources(&fixture, &certificate);
    consume_effect(
        fetch_with_manifest_effect(tag(0), fixture.manifest.clone(), sources, Some(certificate)),
        &mut executor,
        &mut services,
    )
    .expect(reason);
    (fixture, executor, services)
}

fn fixture_with_local_store(
    config: EffectQueueConfig,
    admission_reason: &'static str,
) -> (
    Fixture,
    V2EffectExecutor<FakeRuntime>,
    FakeServices,
    EffectWorkId,
) {
    let (fixture, mut executor, mut services) = fixture_parts(config);
    executor
        .admit_local_proposal(
            tag(0),
            fixture.manifest.clone(),
            fixture.body.clone(),
            &mut services,
        )
        .expect(admission_reason);
    let store_id = services.store_tasks[0].id();
    (fixture, executor, services, store_id)
}

fn fixture_with_validation(
    admission_reason: &'static str,
    store_reason: &'static str,
) -> (
    Fixture,
    V2EffectExecutor<FakeRuntime>,
    FakeServices,
    EffectWorkId,
) {
    let (fixture, mut executor, mut services, store_id) =
        fixture_with_local_store(EffectQueueConfig::default(), admission_reason);
    execute_store_completion(&mut executor, &mut services, store_id, store_reason);
    let work_id = services.validation_tasks[0].id();
    (fixture, executor, services, work_id)
}

fn fixture_with_inflight_store() -> (
    Fixture,
    V2EffectExecutor<FakeRuntime>,
    FakeServices,
    EffectWorkId,
) {
    let (fixture, executor, mut services, store_id) =
        fixture_with_local_store(EffectQueueConfig::default(), "start old-view body store");
    services.inflight_stores.insert(store_id);
    (fixture, executor, services, store_id)
}

fn fixture_with_completed_local_proposal(
    config: EffectQueueConfig,
    admission_reason: &'static str,
) -> (Fixture, V2EffectExecutor<FakeRuntime>, FakeServices) {
    let (fixture, mut executor, mut services, _) =
        fixture_with_local_store(config, admission_reason);
    complete_local_proposal_chain(&mut executor, &mut services);
    (fixture, executor, services)
}

fn admit_distinct_certified_fetch(
    fixture: &Fixture,
    executor: &mut V2EffectExecutor<FakeRuntime>,
    services: &mut FakeServices,
    reason: &'static str,
) -> (wire::ConsensusRound, wire::BlockSubject) {
    let (subject, body) = distinct_body(fixture);
    let manifest = wire::PayloadManifest::derive(
        &fixture.context,
        fixture.manifest.round,
        subject,
        u64::try_from(body.len()).expect("losing body length"),
        std::slice::from_ref(&body),
    )
    .expect("losing manifest");
    let key = (manifest.round, manifest.subject);
    let mut certificate = fixture.qc(wire::GlobalPhase::Prepare);
    certificate.subject = manifest.subject;
    let sources = certified_sources(fixture, &certificate);
    consume_effect(
        fetch_with_manifest_effect(tag(0), manifest, sources, Some(certificate)),
        executor,
        services,
    )
    .expect(reason);
    key
}

fn fetch_body_effect(
    tag: EventTag,
    round: wire::ConsensusRound,
    subject: wire::BlockSubject,
    manifest: Option<wire::PayloadManifest>,
    certified_sources: Vec<PeerId>,
    certificate: Option<wire::QuorumCertificate>,
) -> AdapterEffect {
    AdapterEffect::FetchBody {
        tag,
        round,
        subject,
        manifest,
        certified_sources,
        certificate,
    }
}

fn ordinary_fetch_effect(tag: EventTag, manifest: wire::PayloadManifest) -> AdapterEffect {
    fetch_with_manifest_effect(tag, manifest, Vec::new(), None)
}

fn fetch_with_manifest_effect(
    tag: EventTag,
    manifest: wire::PayloadManifest,
    certified_sources: Vec<PeerId>,
    certificate: Option<wire::QuorumCertificate>,
) -> AdapterEffect {
    fetch_body_effect(
        tag,
        manifest.round,
        manifest.subject,
        Some(manifest),
        certified_sources,
        certificate,
    )
}

fn certified_fetch_effect(
    tag: EventTag,
    certified_sources: Vec<PeerId>,
    certificate: wire::QuorumCertificate,
) -> AdapterEffect {
    fetch_body_effect(
        tag,
        certificate.round,
        certificate.subject,
        None,
        certified_sources,
        Some(certificate),
    )
}

fn store_body_effect(
    tag: EventTag,
    round: wire::ConsensusRound,
    subject: wire::BlockSubject,
) -> AdapterEffect {
    AdapterEffect::StoreBody {
        tag,
        round,
        subject,
    }
}

fn store_manifest_effect(tag: EventTag, manifest: &wire::PayloadManifest) -> AdapterEffect {
    store_body_effect(tag, manifest.round, manifest.subject)
}

fn validate_body_effect(
    tag: EventTag,
    round: wire::ConsensusRound,
    subject: wire::BlockSubject,
) -> AdapterEffect {
    AdapterEffect::ValidateBody {
        tag,
        round,
        subject,
    }
}

fn validate_manifest_effect(tag: EventTag, manifest: &wire::PayloadManifest) -> AdapterEffect {
    validate_body_effect(tag, manifest.round, manifest.subject)
}

fn apply_effect(
    tag: EventTag,
    subject: wire::BlockSubject,
    certificate: wire::QuorumCertificate,
) -> AdapterEffect {
    AdapterEffect::Apply {
        tag,
        subject,
        certificate,
    }
}

fn sign_effect(tag: EventTag, request: SignRequest) -> AdapterEffect {
    AdapterEffect::Sign { tag, request }
}

fn enter_view_effect(
    tag: EventTag,
    certificate: wire::TimeoutCertificate,
    protected_body: Option<(wire::ConsensusRound, wire::BlockSubject)>,
) -> AdapterEffect {
    AdapterEffect::EnterView {
        tag,
        certificate,
        protected_body,
    }
}

fn enter_view_without_lock(tag: EventTag, certificate: wire::TimeoutCertificate) -> AdapterEffect {
    enter_view_effect(tag, certificate, None)
}

fn equivocation_effect(
    offender: PeerId,
    round: wire::ConsensusRound,
    kind: EquivocationKind,
) -> AdapterEffect {
    AdapterEffect::ReportEquivocation {
        offender,
        round,
        kind,
    }
}

fn invalid_certified_body_effect(
    subject: wire::BlockSubject,
    certificate: wire::QuorumCertificate,
) -> AdapterEffect {
    AdapterEffect::ReportInvalidCertifiedBody {
        subject,
        certificate,
    }
}

fn durable_decision(certificate: &wire::QuorumCertificate) -> DurableDecision {
    (
        certificate.round,
        certificate.proposal_round,
        certificate.subject,
        certificate.execution_commitment,
    )
}

fn conflicting_apply_certificate(fixture: &Fixture) -> wire::QuorumCertificate {
    let mut certificate = fixture.qc(wire::GlobalPhase::Commit);
    certificate.execution_commitment = wire::ExecutionCommitment::without_topups_or_merge_carrier(
        Hash::new(b"conflicting terminal parent state"),
        Hash::new(b"conflicting terminal post state"),
        Hash::new(b"conflicting terminal ordinary writes"),
        certificate.execution_commitment.executed_block_wire_len,
        Hash::new(b"conflicting terminal executed block"),
    );
    certificate
}

fn consume_effect(
    effect: AdapterEffect,
    executor: &mut V2EffectExecutor<FakeRuntime>,
    services: &mut FakeServices,
) -> Result<usize, EffectExecutorError> {
    executor.consume_effects(vec![effect], services)
}

fn enter_view_ok(
    executor: &mut V2EffectExecutor<FakeRuntime>,
    services: &mut FakeServices,
    tag: EventTag,
    certificate: wire::TimeoutCertificate,
    protected_body: Option<(wire::ConsensusRound, wire::BlockSubject)>,
    reason: &'static str,
) {
    consume_effect(
        enter_view_effect(tag, certificate, protected_body),
        executor,
        services,
    )
    .expect(reason);
}

fn consume_production_effect(
    effect: AdapterEffect,
    executor: &mut V2EffectExecutor,
    services: &mut FakeServices,
) -> Result<usize, EffectExecutorError> {
    executor.consume_effects(vec![effect], services)
}

fn execute_store_completion(
    executor: &mut V2EffectExecutor<FakeRuntime>,
    services: &mut FakeServices,
    work_id: EffectWorkId,
    reason: &'static str,
) -> CompletionDisposition {
    let completion = services.execute_store(work_id);
    executor
        .complete_body_store(completion, services)
        .expect(reason)
}

fn execute_validation_completion(
    executor: &mut V2EffectExecutor<FakeRuntime>,
    services: &mut FakeServices,
    work_id: EffectWorkId,
    reason: &'static str,
) -> CompletionDisposition {
    let completion = services.execute_validation(work_id);
    executor
        .complete_body_validation(completion, services)
        .expect(reason)
}

fn retain_fetch_and_start_store(
    fixture: &Fixture,
    executor: &mut V2EffectExecutor<FakeRuntime>,
    services: &mut FakeServices,
    consumer: EventTag,
    manifest: &wire::PayloadManifest,
    retain_reason: &'static str,
    fetch_reason: &'static str,
    store_reason: &'static str,
) -> EffectWorkId {
    executor
        .retain_locked_body_for_recovery(
            consumer,
            manifest.round,
            manifest.subject,
            fixture.body.clone(),
            services,
        )
        .expect(retain_reason);
    consume_effect(
        ordinary_fetch_effect(consumer, manifest.clone()),
        executor,
        services,
    )
    .expect(fetch_reason);
    executor.runtime.completions.clear();
    consume_effect(
        store_manifest_effect(consumer, manifest),
        executor,
        services,
    )
    .expect(store_reason);
    services.store_tasks[0].id()
}

fn assert_executor_open(executor: &V2EffectExecutor<FakeRuntime>, services: &FakeServices) {
    assert!(!executor.status().fail_closed);
    assert!(services.closed.is_empty());
}

fn assert_no_certified_fetch(executor: &V2EffectExecutor<FakeRuntime>) {
    assert!(executor.pending_fetches.is_empty());
    assert!(executor.certified_work.is_empty());
    assert!(executor.outstanding_requests.is_empty());
}

fn assert_last_body_available(
    executor: &V2EffectExecutor<FakeRuntime>,
    expected_tag: EventTag,
    expected_manifest: &wire::PayloadManifest,
) {
    assert_eq!(
        executor.runtime.completions.last(),
        Some(&RuntimeCompletion::BodyAvailable(
            expected_tag,
            expected_manifest.clone(),
        ))
    );
}

fn assert_only_body_available(
    executor: &V2EffectExecutor<FakeRuntime>,
    expected_tag: EventTag,
    expected_manifest: &wire::PayloadManifest,
) {
    assert_eq!(
        executor.runtime.completions.as_slice(),
        &[RuntimeCompletion::BodyAvailable(
            expected_tag,
            expected_manifest.clone(),
        )]
    );
}

fn assert_last_validation_succeeded(
    executor: &V2EffectExecutor<FakeRuntime>,
    expected_tag: EventTag,
    expected_round: wire::ConsensusRound,
    expected_subject: wire::BlockSubject,
) {
    assert!(matches!(
        executor.runtime.completions.last(),
        Some(RuntimeCompletion::ValidationSucceeded(tag, round, subject, _))
            if *tag == expected_tag
                && *round == expected_round
                && *subject == expected_subject
    ));
}

fn assert_only_validation_succeeded(
    executor: &V2EffectExecutor<FakeRuntime>,
    expected_tag: EventTag,
    expected_round: wire::ConsensusRound,
    expected_subject: wire::BlockSubject,
) {
    assert!(matches!(
        executor.runtime.completions.as_slice(),
        [RuntimeCompletion::ValidationSucceeded(tag, round, subject, _)]
            if *tag == expected_tag
                && *round == expected_round
                && *subject == expected_subject
    ));
}

struct ProductionTransportFixture {
    _directory: TempDir,
    context: wire::HeightContext,
    validator_keys: Vec<KeyPair>,
    requester_key: KeyPair,
    responder_key: KeyPair,
    round: wire::ConsensusRound,
    subject: wire::BlockSubject,
    body: Vec<u8>,
    manifest: wire::PayloadManifest,
    canonical_commitment: wire::ExecutionCommitment,
    conflicting_commitment: wire::ExecutionCommitment,
    executor: V2EffectExecutor,
}

#[derive(Clone, Copy)]
enum CertifiedResponseAdmissionCase {
    TransportCompletion,
    FullReducerPrefix,
}

type CertifiedBodyFixture = (
    wire::BlockSubject,
    wire::PayloadManifest,
    wire::QuorumCertificate,
);

impl ProductionTransportFixture {
    fn new() -> Self {
        Self::new_with_local_validator(None)
    }

    fn new_validator() -> Self {
        Self::new_with_local_validator(Some(0))
    }

    fn services(&self) -> FakeServices {
        FakeServices {
            requester_key: Some(self.requester_key.clone()),
            ..FakeServices::default()
        }
    }

    fn new_with_local_validator(local_validator: Option<wire::ValidatorIndex>) -> Self {
        let validator_keys =
            fixture_validator_keys(Algorithm::BlsNormal, "deterministic BLS validator key");
        let context = fixture_height_context(
            "v2-production-transport-regression",
            &validator_keys,
            "dual quorum",
            b"production transport nexus/amx context",
            [0x62; 32],
        );
        let (_, body, subject, manifest) = fixture_block_manifest(
            &context,
            &validator_keys,
            3_000,
            "production transport block signature",
            "production transport canonical block wire",
            "canonical production transport manifest",
        );
        let round = manifest.round;
        let durable =
            DurableBodyReceipt::for_test(context.id(), round, subject, HashOf::new(&manifest));
        let validated = ValidatedBodyReceipt::for_test(durable.clone());
        let canonical_commitment = validated.execution_commitment();
        let conflicting_commitment = wire::ExecutionCommitment::without_topups_or_merge_carrier(
            Hash::new(b"conflicting parent state"),
            Hash::new(b"conflicting post state"),
            Hash::new(b"conflicting ordinary writes"),
            1,
            Hash::new(b"conflicting executed block wire"),
        );
        assert_ne!(canonical_commitment, conflicting_commitment);

        let proofs = validator_keys
            .iter()
            .map(|key| {
                iroha_crypto::bls_normal_pop_prove(key.private_key())
                    .expect("validator proof of possession")
            })
            .collect::<Vec<_>>();
        let verified =
            VerifiedHeightContext::genesis(context.clone(), proofs).expect("verified context");
        let directory = TempDir::new().expect("production runtime directory");
        let (adapter, startup_effects) = SumeragiV2Adapter::open(
            directory.path().join("transport-regression-safety.wal"),
            verified,
            local_validator,
            Generation::new(1),
            [0x63; 32],
            AdapterFingerprints {
                node: Hash::new(b"production transport node"),
                build: Hash::new(b"production transport build"),
                config: Hash::new(b"production transport config"),
            },
            DeferredAdmissionOrdinalSource::new(0),
        )
        .expect("open production adapter");
        assert!(startup_effects.is_empty());
        let started = Instant::now();
        let (mut runtime, startup_effects) = SerializedV2Runtime::new(
            adapter,
            startup_effects,
            started,
            Duration::from_secs(10),
            RuntimeQueueConfig::default(),
        )
        .expect("serialized production runtime");
        assert!(startup_effects.is_empty());
        runtime
            .recover_validated_body(&manifest, &validated)
            .expect("bind locally validated execution commitment");

        let requester_key = KeyPair::try_from_seed(vec![90; 32], Algorithm::BlsNormal)
            .expect("deterministic requester key");
        let responder_key = KeyPair::try_from_seed(vec![91; 32], Algorithm::BlsNormal)
            .expect("deterministic responder key");
        let recovered_bodies = BTreeMap::from([((round, subject), (manifest.clone(), durable))]);
        let executor = V2EffectExecutor::with_runtime(
            runtime,
            recovered_bodies,
            context.clone(),
            PeerId::new(requester_key.public_key().clone()),
            local_validator,
            EffectQueueConfig::default(),
        )
        .expect("production effect executor");

        Self {
            _directory: directory,
            context,
            validator_keys,
            requester_key,
            responder_key,
            round,
            subject,
            body,
            manifest,
            canonical_commitment,
            conflicting_commitment,
            executor,
        }
    }

    fn quorum_certificate(
        &self,
        phase: wire::GlobalPhase,
        execution_commitment: wire::ExecutionCommitment,
    ) -> wire::QuorumCertificate {
        self.quorum_certificate_for(self.round, self.subject, phase, execution_commitment)
    }

    fn quorum_certificate_for(
        &self,
        round: wire::ConsensusRound,
        subject: wire::BlockSubject,
        phase: wire::GlobalPhase,
        execution_commitment: wire::ExecutionCommitment,
    ) -> wire::QuorumCertificate {
        signed_quorum_certificate(
            &self.validator_keys,
            round,
            subject,
            phase,
            execution_commitment,
            "aggregate quorum certificate",
        )
    }

    fn signed_normal_proposal(&self, ordinal: u64) -> wire::ConsensusMessageV2 {
        let mut body = b"production normal-ingress saturation body".to_vec();
        body.extend_from_slice(&ordinal.to_le_bytes());
        let mut block_preimage = b"production normal-ingress saturation block".to_vec();
        block_preimage.extend_from_slice(&ordinal.to_le_bytes());
        let subject = wire::BlockSubject {
            parent_block_hash: None,
            block_hash: HashOf::from_untyped_unchecked(Hash::new(block_preimage)),
            payload_hash: Hash::new(&body),
        };
        let manifest = wire::PayloadManifest::derive(
            &self.context,
            self.round,
            subject,
            u64::try_from(body.len()).expect("normal saturation body length"),
            std::slice::from_ref(&body),
        )
        .expect("normal saturation proposal manifest");
        let proposer = self.context.leader(self.round.view);
        let mut proposal = wire::Proposal {
            round: self.round,
            proposer,
            subject,
            manifest,
            justification: wire::ProposalJustification::ParentCommit(
                wire::ParentCommitJustification { certificate: None },
            ),
            signature: Vec::new(),
        };
        proposal.signature = Signature::new(
            self.validator_keys[usize::try_from(proposer).expect("small proposer index")]
                .private_key(),
            &proposal.signature_preimage(),
        )
        .payload()
        .to_vec();
        wire::ConsensusMessageV2::new(wire::ConsensusMessageV2Payload::Proposal(proposal))
    }

    fn signed_timeout_vote(&self, view: u64) -> wire::ConsensusMessageV2 {
        let mut vote = wire::TimeoutVote {
            round: round(&self.context, view),
            highest_prepare_qc: None,
            signer: 0,
            signature: Vec::new(),
        };
        vote.signature = Signature::new(
            self.validator_keys[0].private_key(),
            &vote.signature_preimage(),
        )
        .payload()
        .to_vec();
        wire::ConsensusMessageV2::new(wire::ConsensusMessageV2Payload::TimeoutVote(vote))
    }

    fn certified_sources(&self, _certificate: &wire::QuorumCertificate) -> Vec<PeerId> {
        self.context
            .roster
            .iter()
            .map(|entry| entry.validator.clone())
            .collect()
    }

    fn certified_body_fixture(
        &self,
        round: wire::ConsensusRound,
        body: Vec<u8>,
        block_hash_preimage: &'static [u8],
        length_reason: &'static str,
        manifest_reason: &'static str,
    ) -> CertifiedBodyFixture {
        let subject = wire::BlockSubject {
            parent_block_hash: None,
            block_hash: HashOf::from_untyped_unchecked(Hash::new(block_hash_preimage)),
            payload_hash: Hash::new(&body),
        };
        let manifest = wire::PayloadManifest::derive(
            &self.context,
            round,
            subject,
            u64::try_from(body.len()).expect(length_reason),
            std::slice::from_ref(&body),
        )
        .expect(manifest_reason);
        let durable =
            DurableBodyReceipt::for_test(self.context.id(), round, subject, HashOf::new(&manifest));
        let commitment = ValidatedBodyReceipt::for_test(durable).execution_commitment();
        let certificate =
            self.quorum_certificate_for(round, subject, wire::GlobalPhase::Prepare, commitment);
        (subject, manifest, certificate)
    }

    fn certified_body_request(
        &self,
        certificate: wire::QuorumCertificate,
    ) -> wire::CertifiedBodyRequest {
        let mut request = wire::CertifiedBodyRequest {
            round: self.round,
            subject: self.subject,
            certificate,
            requester: PeerId::new(self.requester_key.public_key().clone()),
            signature: Vec::new(),
        };
        request.signature = Signature::new(
            self.requester_key.private_key(),
            &request.signature_preimage(),
        )
        .payload()
        .to_vec();
        request
    }

    fn signed_response(
        &self,
        request_hash: HashOf<wire::CertifiedBodyRequest>,
    ) -> wire::CertifiedBodyResponse {
        signed_certified_response_fields(
            &self.validator_keys,
            request_hash,
            self.manifest.clone(),
            self.body.clone(),
            0,
        )
    }

    fn accept_response_with_ingress(
        &mut self,
        services: &mut FakeServices,
        response: wire::CertifiedBodyResponse,
        admission_case: CertifiedResponseAdmissionCase,
        completion_reason: &'static str,
    ) -> CompletionDisposition {
        let envelope = wire::ConsensusMessageV2::new(
            wire::ConsensusMessageV2Payload::CertifiedBodyResponse(response.clone()),
        );
        let responder = self.context.roster[0].validator.clone();
        let ownership = certified_response_ingress_ownership(&response, responder.clone());
        let admissible = self
            .executor
            .can_admit_network_message_with_ingress_ownership(&envelope, &ownership);
        match admission_case {
            CertifiedResponseAdmissionCase::TransportCompletion => assert!(
                admissible,
                "the exact transport completion remains admissible under request pressure"
            ),
            CertifiedResponseAdmissionCase::FullReducerPrefix => assert!(
                admissible,
                "the exact response must cross the full reducer ingress prefix"
            ),
        }
        self.executor
            .accept_certified_body_response_with_ingress_ownership(
                response, &responder, &ownership, services,
            )
            .expect(completion_reason)
    }
}

struct CertifiedRequestPressureSetup {
    fixture: ProductionTransportFixture,
    started: Instant,
    services: FakeServices,
    task: BodyFetchTask,
    request_hash: HashOf<wire::CertifiedBodyRequest>,
}

fn certified_request_pressure_setup(
    max_pending_work: usize,
    clock_reason: &'static str,
) -> CertifiedRequestPressureSetup {
    let mut fixture = ProductionTransportFixture::new_validator();
    fixture.executor.config = EffectQueueConfig::new(max_pending_work, 4, 1 << 20, 1);
    fixture.executor.outstanding_requests =
        OutstandingCertifiedBodyRequests::new(1).expect("one certified-request slot");
    fixture.executor.recovered_bodies.clear();
    let started = Instant::now();
    fixture
        .executor
        .arm_live_clocks(started)
        .expect(clock_reason);
    let mut services = fixture.services();
    let certificate =
        fixture.quorum_certificate(wire::GlobalPhase::Prepare, fixture.canonical_commitment);
    let current_tag = fixture.executor.current_tag();
    let sources = fixture.certified_sources(&certificate);
    consume_production_effect(
        fetch_body_effect(
            current_tag,
            fixture.round,
            fixture.subject,
            Some(fixture.manifest.clone()),
            sources,
            Some(certificate),
        ),
        &mut fixture.executor,
        &mut services,
    )
    .expect("A occupies the sole certified-request slot");
    let task = services.fetch_tasks[0].clone();
    let request_hash = HashOf::new(
        task.certified_request()
            .expect("A owns the sole certified request"),
    );
    CertifiedRequestPressureSetup {
        fixture,
        started,
        services,
        task,
        request_hash,
    }
}

#[test]
fn production_certified_body_request_rejects_locally_conflicting_qc_without_fail_close() {
    let fixture = ProductionTransportFixture::new();
    let certificate =
        fixture.quorum_certificate(wire::GlobalPhase::Prepare, fixture.conflicting_commitment);
    let request = fixture.certified_body_request(certificate);
    let requester = PeerId::new(fixture.requester_key.public_key().clone());

    assert!(matches!(
        fixture
            .executor
            .authenticate_certified_body_request(request, &requester),
        Err(V2TransportError::CertificateRejected(reason))
            if reason.contains("conflicting Sumeragi v2 execution commitments")
    ));
    assert!(fixture.executor.runtime.driver().ingress_ready());
    assert!(!fixture.executor.status().fail_closed);
}

#[test]
fn production_commit_certificate_response_conflict_keeps_discovery_outstanding_and_runtime_open() {
    let mut fixture = ProductionTransportFixture::new();
    let requester = PeerId::new(fixture.requester_key.public_key().clone());
    let mut discovery = V2BlockSyncDiscovery::new(fixture.context.clone(), requester, 1)
        .expect("current-height discovery");
    let request_envelope = discovery
        .begin(&fixture.requester_key)
        .expect("begin signed current-height request");
    let wire::ConsensusMessageV2Payload::CommitCertificateRequest(request) =
        request_envelope.payload
    else {
        panic!("discovery emits a CommitCertificateRequest")
    };
    let request_hash = HashOf::new(&request);
    let mut response = wire::CommitCertificateResponse {
        request_hash,
        certificate: fixture
            .quorum_certificate(wire::GlobalPhase::Commit, fixture.conflicting_commitment),
        responder: PeerId::new(fixture.responder_key.public_key().clone()),
        signature: Vec::new(),
    };
    response.signature = Signature::new(
        fixture.responder_key.private_key(),
        &response.signature_preimage(),
    )
    .payload()
    .to_vec();
    let responder = PeerId::new(fixture.responder_key.public_key().clone());
    let retry = response.clone();
    let discovered = discovery
        .authenticate_response(response, &responder)
        .expect("authenticate signed outer response");

    let admission = discovery.enqueue_and_complete(discovered, |message| {
        let reducer_admission = CommitCertificateReducerAdmission::for_test(&message);
        fixture
            .executor
            .enqueue_network(message)
            .map(|_| reducer_admission)
    });
    assert!(matches!(
        admission,
        Err(CommitCertificateAdmissionError::Enqueue(
            NetworkIngressError::Authentication(AdapterError::ConflictingExecutionCommitment)
        ))
    ));
    assert_eq!(discovery.outstanding_len(), 1);
    assert!(discovery.retransmit(request_hash).is_some());
    let _authenticated_retry = discovery
        .authenticate_response(retry, &responder)
        .expect("rejected runtime handoff leaves the response retryable");
    assert!(fixture.executor.runtime.driver().ingress_ready());
    assert!(!fixture.executor.status().fail_closed);
}

#[test]
fn discovered_commit_certificate_mints_exact_reducer_admission_only_after_enqueue() {
    let mut fixture = ProductionTransportFixture::new();
    let message =
        wire::ConsensusMessageV2::new(wire::ConsensusMessageV2Payload::QuorumCertificate(
            fixture.quorum_certificate(wire::GlobalPhase::Commit, fixture.canonical_commitment),
        ));
    let sender = PeerId::new(fixture.validator_keys[0].public_key().clone());
    let ownership = fair_transport_ingress_ownership(message.clone(), sender);
    let admission = fixture
        .executor
        .enqueue_discovered_commit_certificate(message.clone(), ownership)
        .expect("exact authenticated CommitQC enters serialized reducer ingress");
    assert!(admission.matches(&message));

    let prepare =
        wire::ConsensusMessageV2::new(wire::ConsensusMessageV2Payload::QuorumCertificate(
            fixture.quorum_certificate(wire::GlobalPhase::Prepare, fixture.canonical_commitment),
        ));
    let prepare_owner = fair_transport_ingress_ownership(
        prepare.clone(),
        PeerId::new(fixture.validator_keys[0].public_key().clone()),
    );
    assert!(matches!(
        fixture
            .executor
            .enqueue_discovered_commit_certificate(prepare, prepare_owner),
        Err(NetworkIngressError::Authentication(
            AdapterError::DurableCommitMismatch
        ))
    ));

    let transport = wire::ConsensusMessageV2::new(
        wire::ConsensusMessageV2Payload::CommitCertificateRequest(wire::CommitCertificateRequest {
            protocol_version: wire::PROTOCOL_VERSION,
            chain_id: fixture.context.chain_id.clone(),
            context_id: fixture.context.id(),
            height: fixture.context.height,
            requester: PeerId::new(fixture.requester_key.public_key().clone()),
            signature: Vec::new(),
        }),
    );
    let transport_owner = fair_transport_ingress_ownership(
        transport.clone(),
        PeerId::new(fixture.requester_key.public_key().clone()),
    );
    assert!(matches!(
        fixture
            .executor
            .enqueue_discovered_commit_certificate(transport, transport_owner),
        Err(NetworkIngressError::TransportPayload)
    ));
}

fn round(context: &wire::HeightContext, view: u64) -> wire::ConsensusRound {
    wire::ConsensusRound {
        context_id: context.id(),
        height: context.height,
        view,
    }
}

fn fixture_execution_commitment() -> wire::ExecutionCommitment {
    wire::ExecutionCommitment::without_topups_or_merge_carrier(
        Hash::new(b"effects fixture parent state"),
        Hash::new(b"effects fixture post state"),
        Hash::new(b"effects fixture ordinary writes"),
        1,
        Hash::new(b"effects fixture executed block wire"),
    )
}

fn tag(view: u64) -> EventTag {
    EventTag::new(1, view, Generation::new(7 + view))
}

fn vote(fixture: &Fixture) -> wire::Vote {
    wire::Vote {
        round: fixture.manifest.round,
        proposal_round: fixture.manifest.round,
        phase: wire::GlobalPhase::Prepare,
        subject: fixture.manifest.subject,
        execution_commitment: fixture_execution_commitment(),
        signer: 0,
        signature: Vec::new(),
    }
}

fn proposal(fixture: &Fixture) -> wire::ConsensusMessageV2 {
    wire::ConsensusMessageV2::new(wire::ConsensusMessageV2Payload::Proposal(wire::Proposal {
        round: fixture.manifest.round,
        proposer: fixture.context.leader(fixture.manifest.round.view),
        subject: fixture.manifest.subject,
        manifest: fixture.manifest.clone(),
        justification: wire::ProposalJustification::ParentCommit(wire::ParentCommitJustification {
            certificate: None,
        }),
        signature: vec![0x91],
    }))
}

fn timeout_certificate(fixture: &Fixture) -> wire::TimeoutCertificate {
    wire::TimeoutCertificate {
        round: fixture.manifest.round,
        groups: vec![wire::TimeoutVoteGroup {
            highest_prepare_qc: None,
            signers: vec![0, 1, 2],
            aggregate_signature: vec![1],
        }],
    }
}

fn manifest_at_view(fixture: &Fixture, view: u64) -> wire::PayloadManifest {
    wire::PayloadManifest::derive(
        &fixture.context,
        round(&fixture.context, view),
        fixture.manifest.subject,
        u64::try_from(fixture.body.len()).expect("body length"),
        std::slice::from_ref(&fixture.body),
    )
    .expect("view manifest")
}

fn alternate_manifest(fixture: &Fixture) -> wire::PayloadManifest {
    let mut alternate_chunk = fixture.body.clone();
    alternate_chunk[0] ^= 1;
    wire::PayloadManifest::derive(
        &fixture.context,
        fixture.manifest.round,
        fixture.manifest.subject,
        u64::try_from(fixture.body.len()).expect("body length"),
        std::slice::from_ref(&alternate_chunk),
    )
    .expect("structurally valid alternate manifest")
}

fn distinct_body(fixture: &Fixture) -> (wire::BlockSubject, Vec<u8>) {
    let header = BlockHeader::new(
        NonZeroU64::new(1).expect("height"),
        None,
        None,
        None,
        2_000,
        0,
    );
    let signature =
        SignatureOf::try_from_hash(fixture.validator_keys[0].private_key(), header.hash())
            .expect("distinct block signature");
    let block = SignedBlock::presigned(BlockSignature::new(0, signature), header, Vec::new());
    let body = block.encode_wire().expect("distinct canonical body");
    let subject = wire::BlockSubject {
        parent_block_hash: None,
        block_hash: block.hash(),
        payload_hash: Hash::new(&body),
    };
    (subject, body)
}

fn timeout_at_view(fixture: &Fixture, view: u64) -> wire::TimeoutCertificate {
    wire::TimeoutCertificate {
        round: round(&fixture.context, view),
        groups: vec![wire::TimeoutVoteGroup {
            highest_prepare_qc: None,
            signers: vec![0, 1, 2],
            aggregate_signature: vec![1],
        }],
    }
}

fn timeout_with_high_prepare(
    fixture: &Fixture,
    view: u64,
    high_prepare: wire::QuorumCertificate,
) -> wire::TimeoutCertificate {
    let mut timeout = timeout_at_view(fixture, view);
    timeout.groups[0].highest_prepare_qc = Some(high_prepare);
    timeout
}

fn timeout_sign(fixture: &Fixture, view: u64) -> AdapterEffect {
    sign_effect(
        tag(view),
        SignRequest::TimeoutVote(wire::TimeoutVote {
            round: round(&fixture.context, view),
            highest_prepare_qc: None,
            signer: 0,
            signature: Vec::new(),
        }),
    )
}

fn prepare_qc_for_subject(
    round: wire::ConsensusRound,
    subject: wire::BlockSubject,
) -> wire::QuorumCertificate {
    wire::QuorumCertificate {
        round,
        proposal_round: round,
        phase: wire::GlobalPhase::Prepare,
        subject,
        execution_commitment: fixture_execution_commitment(),
        signers: vec![0, 1, 2],
        aggregate_signature: vec![1],
    }
}

fn certified_sources(fixture: &Fixture, _certificate: &wire::QuorumCertificate) -> Vec<PeerId> {
    fixture
        .context
        .roster
        .iter()
        .map(|entry| entry.validator.clone())
        .collect()
}

fn signed_payload_chunk(fixture: &Fixture) -> wire::PayloadChunk {
    let mut chunk = wire::PayloadChunk {
        manifest_hash: HashOf::new(&fixture.manifest),
        index: 0,
        bytes: fixture.body.clone(),
        sender: 0,
        signature: Vec::new(),
    };
    chunk.signature = Signature::new(
        fixture.validator_keys[0].private_key(),
        &chunk
            .signature_preimage(&fixture.context, &fixture.manifest)
            .expect("chunk preimage"),
    )
    .payload()
    .to_vec();
    chunk
}

fn signed_certified_response_fields(
    validator_keys: &[KeyPair],
    request_hash: HashOf<wire::CertifiedBodyRequest>,
    manifest: wire::PayloadManifest,
    body: Vec<u8>,
    responder: wire::ValidatorIndex,
) -> wire::CertifiedBodyResponse {
    let mut response = wire::CertifiedBodyResponse {
        request_hash,
        manifest,
        body,
        responder,
        signature: Vec::new(),
    };
    response.signature = Signature::new(
        validator_keys[usize::try_from(responder).expect("responder index")].private_key(),
        &response.signature_preimage(),
    )
    .payload()
    .to_vec();
    response
}

fn signed_certified_response(
    fixture: &Fixture,
    task: &BodyFetchTask,
    manifest: wire::PayloadManifest,
    body: Vec<u8>,
    responder: wire::ValidatorIndex,
) -> wire::CertifiedBodyResponse {
    let request = task
        .certified_request()
        .expect("certified fetch task owns its request");
    signed_certified_response_fields(
        &fixture.validator_keys,
        HashOf::new(request),
        manifest,
        body,
        responder,
    )
}

fn certified_response_ingress_ownership(
    response: &wire::CertifiedBodyResponse,
    responder: PeerId,
) -> FairV2IngressOwnershipEvidence {
    fair_transport_ingress_ownership(
        wire::ConsensusMessageV2::new(wire::ConsensusMessageV2Payload::CertifiedBodyResponse(
            response.clone(),
        )),
        responder,
    )
}

fn certified_response_runtime_ingress_ownership(
    fixture: &Fixture,
    response: &wire::CertifiedBodyResponse,
    responder: PeerId,
) -> (
    TempDir,
    crate::sumeragi::FairV2Ingress,
    Arc<super::super::serviced_candidate_store::LeaderWireLifecycleStoreGate>,
    FairV2IngressOwnershipEvidence,
) {
    let roster = fixture
        .context
        .roster
        .iter()
        .map(|entry| entry.validator.clone())
        .collect::<Vec<_>>();
    let directory = TempDir::new().expect("temporary response leader-wire directory");
    let ingress = crate::sumeragi::FairV2Ingress::new(
        8,
        8 * 1024 * 1024,
        8 * 1024 * 1024,
        4 * 1024 * 1024,
        4 * 1024 * 1024,
    );
    ingress
        .configure_roster_for_context(
            roster.clone(),
            &fixture.context.chain_id,
            fixture.context.da_layout,
        )
        .expect("configure response leader-wire ingress");
    ingress.require_leader_wire_lifecycle_gate();
    let capacity =
        super::super::serviced_candidate_store::LeaderWireLifecycleStoreGate::derived_capacity(
            roster.len(),
            fixture.context.da_layout.max_chunk_count,
        )
        .expect("derive response lifecycle capacity");
    let owner = [0xE5; 32];
    let recovery_authority =
        super::super::serviced_candidate_store::LeaderWireRecoveryAuthority::from_replayed_adapter(
            fixture.context.id(),
            fixture.context.height,
            owner,
            response.manifest.round.view,
            false,
        );
    let (gate, restore) =
        super::super::serviced_candidate_store::LeaderWireLifecycleStoreGate::open(
            &directory.path().join("response-leader-wire.wal"),
            fixture.context.id(),
            fixture.context.height,
            owner,
            roster.iter().cloned().collect(),
            capacity,
            fixture.context.da_layout.max_chunk_count,
            recovery_authority,
            &[],
            &[],
        )
        .expect("open response leader-wire gate");
    ingress
        .bind_leader_wire_lifecycle_gate(
            Arc::clone(&gate),
            restore,
            super::super::v2_runtime::RuntimeLifecycleOrdinalSource::after_high_watermark(64),
            fixture.context.id(),
            fixture.context.height,
        )
        .expect("bind response leader-wire gate");
    ingress.open().expect("open response leader-wire ingress");
    let message = wire::ConsensusMessageV2::new(
        wire::ConsensusMessageV2Payload::CertifiedBodyResponse(response.clone()),
    );
    assert!(matches!(
        ingress.try_push(InboundBlockMessage::new(
            BlockMessage::V2(message),
            Some(responder),
        )),
        Ok(crate::sumeragi::FairV2IngressPushDisposition::Enqueued)
    ));
    let mut inbound = ingress
        .try_recv()
        .expect("drain exact response ingress carrier");
    let mut ownership = inbound
        .take_ingress_ownership()
        .expect("response retains fair-ingress ownership");
    ingress
        .bind_leader_wire_runtime_ownership(&mut ownership)
        .expect("bind response leader-wire runtime receipt");
    (directory, ingress, gate, ownership)
}

fn payload_chunk_ingress_ownership(
    chunk: &wire::PayloadChunk,
    sender: PeerId,
) -> FairV2IngressOwnershipEvidence {
    fair_transport_ingress_ownership(
        wire::ConsensusMessageV2::new(wire::ConsensusMessageV2Payload::PayloadChunk(chunk.clone())),
        sender,
    )
}

fn fair_transport_ingress_ownership(
    message: wire::ConsensusMessageV2,
    sender: PeerId,
) -> FairV2IngressOwnershipEvidence {
    let mut inbound = crate::sumeragi::fair_v2_ingress_admit_for_test(InboundBlockMessage::new(
        BlockMessage::V2(message),
        Some(sender),
    ));
    inbound
        .take_ingress_ownership()
        .expect("real fair ingress attaches certified-response ownership")
}

fn manifest_for_payload(fixture: &Fixture, label: &'static [u8]) -> wire::PayloadManifest {
    let body = label.to_vec();
    let subject = wire::BlockSubject {
        parent_block_hash: None,
        block_hash: HashOf::from_untyped_unchecked(Hash::new(label)),
        payload_hash: Hash::new(&body),
    };
    wire::PayloadManifest::derive(
        &fixture.context,
        fixture.manifest.round,
        subject,
        u64::try_from(body.len()).expect("payload length"),
        std::slice::from_ref(&body),
    )
    .expect("payload manifest")
}

fn deferred_merge_waiters(
    second_block_hash: &'static [u8],
    retention_reason: &'static str,
) -> (
    V2EffectExecutor<FakeRuntime>,
    FakeServices,
    wire::ConsensusRound,
    wire::BlockSubject,
    HashOf<MergeLedgerEntry>,
) {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    let (pending, reference, entry_hash) = pending_merge_validation(&fixture);
    let round = pending.task.round();
    let first_subject = pending.task.subject();
    let second_subject = wire::BlockSubject {
        block_hash: HashOf::from_untyped_unchecked(Hash::new(second_block_hash)),
        ..first_subject
    };
    let first_id = begin_reachable_merge_validation(
        &fixture,
        &mut executor,
        &mut services,
        round,
        first_subject,
    )
    .id();
    let second_id = begin_reachable_merge_validation(
        &fixture,
        &mut executor,
        &mut services,
        round,
        second_subject,
    )
    .id();
    for work_id in [first_id, second_id] {
        executor
            .complete_body_validation(
                BodyValidationCompletion::DeferredMergeSidecar {
                    work_id,
                    reference: reference.clone(),
                },
                &mut services,
            )
            .expect(retention_reason);
    }
    (executor, services, round, second_subject, entry_hash)
}

fn complete_local_proposal_chain(
    executor: &mut V2EffectExecutor<FakeRuntime>,
    services: &mut FakeServices,
) {
    let store_id = services.store_tasks.last().expect("local store task").id();
    let store_completion = services.execute_store(store_id);
    executor
        .complete_body_store(store_completion, services)
        .expect("local durable store completion");
    let validation_id = services
        .validation_tasks
        .last()
        .expect("local validation task")
        .id();
    let validation_completion = services.execute_validation(validation_id);
    executor
        .complete_body_validation(validation_completion, services)
        .expect("local validation completion");
}

fn persist_fsynced_validation_marker(
    executor: &mut V2EffectExecutor<FakeRuntime>,
    services: &mut FakeServices,
    fixture: &Fixture,
    manifest: wire::PayloadManifest,
) {
    executor
        .admit_local_proposal(
            tag(manifest.round.view),
            manifest,
            fixture.body.clone(),
            services,
        )
        .expect("admit exact body before vote signing");
    complete_local_proposal_chain(executor, services);

    // The helper's purpose is only to cross the real body/marker fsync
    // boundary. Keep each caller's assertions focused on the subsequent
    // signature operation.
    executor.runtime.completions.clear();
    services.store_tasks.clear();
    services.validation_tasks.clear();
    services.statuses.clear();
}

#[test]
fn queue_configuration_rejects_zero_and_pending_capacity_retains_causal_tail() {
    let fixture = Fixture::new();
    assert!(matches!(
        V2EffectExecutor::with_runtime(
            FakeRuntime::default(),
            BTreeMap::new(),
            fixture.context.clone(),
            PeerId::new(fixture.requester_key.public_key().clone()),
            Some(0),
            EffectQueueConfig::new(0, 1, 1, 1),
        ),
        Err(EffectExecutorError::InvalidQueueConfig)
    ));

    let (mut executor, mut services) =
        fixture.executor_and_services(EffectQueueConfig::new(1, 1, 1_048_576, 1));
    persist_fsynced_validation_marker(
        &mut executor,
        &mut services,
        &fixture,
        fixture.manifest.clone(),
    );
    assert!(executor.can_admit_local_proposal());
    let effects = vec![
        sign_effect(tag(0), SignRequest::Vote(vote(&fixture))),
        sign_effect(tag(0), SignRequest::Vote(vote(&fixture))),
        sign_effect(tag(0), SignRequest::Vote(vote(&fixture))),
    ];
    assert_eq!(
        executor
            .consume_effects(effects, &mut services)
            .expect("retain the capacity-blocked causal suffix"),
        1
    );
    assert_eq!(executor.status().pending_signatures, 1);
    assert_eq!(executor.status().effect_dispatch_queue.depth, 2);
    assert_eq!(
        executor.status().effect_dispatch_queue.capacity,
        MAX_EFFECTS_PER_STEP
    );
    assert_eq!(executor.status().effect_dispatch_queue.max_service_debt, 0);
    assert!(!executor.can_admit_local_proposal());
    assert_executor_open(&executor, &services);

    let first = services.sign_tasks[0].clone();
    let signature = Signature::new(
        fixture.validator_keys[0].private_key(),
        &first.request.signature_preimage(),
    )
    .payload()
    .to_vec();
    executor
        .complete_consensus_signature(first.id(), signature, &mut services)
        .expect("release the first signing slot");
    assert_eq!(
        executor
            .step(Instant::now(), &mut services)
            .expect("drain retained signing debt before another runtime step"),
        EffectExecutorStep::Advanced { effects: 1 }
    );
    assert_eq!(services.sign_tasks.len(), 2);
    assert_eq!(executor.status().pending_signatures, 1);
    assert_eq!(executor.status().effect_dispatch_queue.depth, 1);
    assert_eq!(
        executor.status().effect_dispatch_queue.max_service_debt,
        0,
        "capacity retry is not scheduler debt and cannot transfer between FIFO heads"
    );

    let second = services.sign_tasks[1].clone();
    let signature = Signature::new(
        fixture.validator_keys[0].private_key(),
        &second.request.signature_preimage(),
    )
    .payload()
    .to_vec();
    executor
        .complete_consensus_signature(second.id(), signature, &mut services)
        .expect("release the second signing slot");
    assert_eq!(
        executor
            .step(Instant::now(), &mut services)
            .expect("drain the final retained signing effect"),
        EffectExecutorStep::Advanced { effects: 1 }
    );
    assert_eq!(services.sign_tasks.len(), 3);
    assert_eq!(executor.status().pending_signatures, 1);
    assert_eq!(executor.status().effect_dispatch_queue.depth, 0);
    assert!(!executor.status().fail_closed);
}

#[test]
fn executor_threads_its_independent_pending_bound_into_runtime_ownership() {
    let fixture = Fixture::new();
    let config = EffectQueueConfig::default();
    let executor = fixture.executor(config);
    assert_eq!(
        executor.runtime.external_lifecycle_owner_capacity,
        Some(config.max_pending_work + MAX_EFFECTS_PER_STEP)
    );
}

#[test]
fn proposal_a_distinct_prepare_qc_b_and_timeout_sign_progress_at_capacity_two() {
    let (fixture, mut executor, mut services) =
        fixture_parts(EffectQueueConfig::new(2, 4, 1 << 20, 4));

    // reducer.rs::on_proposal: an authenticated Proposal A with a missing
    // body emits the ordinary reconstruction request.
    fixture
        .manifest
        .validate(&fixture.context)
        .expect("Proposal A manifest is structurally valid");
    consume_effect(
        ordinary_fetch_effect(tag(0), fixture.manifest.clone()),
        &mut executor,
        &mut services,
    )
    .expect("Proposal A starts ordinary reconstruction");
    let proposal_a_work = services.fetch_tasks[0].id();

    // reducer.rs::on_prepare_qc: a valid same-view PrepareQC for distinct
    // subject B is independently progress-relevant and starts a certified
    // reconstruction owner.
    let (subject_b, _) = distinct_body(&fixture);
    assert_ne!(subject_b, fixture.manifest.subject);
    let prepare_b = prepare_qc_for_subject(fixture.manifest.round, subject_b);
    prepare_b
        .validate(&fixture.context)
        .expect("distinct PrepareQC B is structurally valid");
    consume_effect(
        certified_fetch_effect(
            tag(0),
            certified_sources(&fixture, &prepare_b),
            prepare_b.clone(),
        ),
        &mut executor,
        &mut services,
    )
    .expect("PrepareQC B starts certified reconstruction");
    assert_eq!(executor.pending_work(), 2);

    // reducer.rs::on_timeout: durable TimeoutVote signing must not fail
    // closed behind either body source. It deterministically retires the
    // lower-evidence Proposal A fetch and owns the released slot.
    assert_eq!(
        consume_effect(timeout_sign(&fixture, 0), &mut executor, &mut services,)
            .expect("timeout signing preempts reconstructible work"),
        1
    );
    assert_eq!(services.cancelled_fetches, vec![proposal_a_work]);
    assert_eq!(executor.pending_work(), 2);
    assert_eq!(executor.pending_signatures.len(), 1);
    assert_eq!(executor.pending_fetches.len(), 1);
    assert!(executor.pending_fetches.values().all(|pending| {
        pending.task.round == prepare_b.round && pending.task.subject == prepare_b.subject
    }));
    assert!(executor.retained_effect_batch.is_none());
    assert_executor_open(&executor, &services);
}
