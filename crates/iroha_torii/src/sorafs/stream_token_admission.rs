//! Native stream-token quota, sequencing, and reputation-callback admission.
//!
//! Production gateways use the daemon-owned native [`StreamTokenGatewayAdmissionProviderV1`].
//! The provider owns the atomic quota decision, sealed monotonic gateway sequence, and durable
//! ordered callback outbox. Torii never reconstructs or rewrites the returned typed outcome;
//! [`StreamTokenAdmissionCaptureV1`] passes it unchanged with the original deadline to native
//! reputation delivery, and acknowledges the durable row only after that callback succeeds.
//! Accepted requests then require
//! a fresh current Serving observation under the same original operation deadline.
use iroha_config::parameters::is_production_runtime_handle;
use iroha_core::query::stream_token_gateway::observation::VerifiedStreamTokenGatewayCheckV1;
use iroha_data_model::sorafs::reputation::StreamTokenValidationStatusV1;
use iroha_data_model::sorafs::stream_token_gateway::{
    STREAM_TOKEN_GATEWAY_RECONCILE_MAX_ITEMS_V1, StreamTokenGatewayAdmissionAckV1,
    StreamTokenGatewayAdmissionDeliveryStateV1, StreamTokenGatewayAdmissionErrorV1,
    StreamTokenGatewayAdmissionQualificationV1, StreamTokenGatewayAdmissionReadbackV1,
    StreamTokenGatewayAdmissionRecordV1, StreamTokenGatewayAdmissionRequestV1,
    StreamTokenGatewayAdmissionResultV1, native::stream_token_gateway_pending_readback_digest_v1,
};
use std::{
    fmt,
    sync::{Arc, Mutex, OnceLock, Weak},
    time::{Duration, Instant},
};
/// Recovery scheduling decision, distinct from an authenticated empty pending result.
#[derive(Debug)]
pub enum StreamTokenGatewayReconciliationReadV1 {
    /// Complete native preparation found no local work. No Check was signed or consumed.
    Idle,
    /// Fresh preparation committed the exact sole record already being reconciled locally.
    ForegroundInProgress,
    /// Pending readback authenticated by the original signed native Check.
    Checked(StreamTokenGatewayAdmissionReadbackV1),
}
/// Scheduling outcome of one background callback-recovery tick. It grants no serving authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamTokenReconciliationOutcomeV1 {
    /// No work was scheduled; this is not proof of delivery or authenticated emptiness.
    Idle,
    /// The complete pending suffix matches the live authenticated foreground admission.
    ForegroundInProgress,
    /// One fully checked bounded batch completed, with this many delivered records.
    Reconciled(u32),
}
/// Pinned native quota, sealed sequence, and ordered-outbox boundary.
///
/// The local handle and configured qualification identify the selected owner; neither grants
/// authority. Every stateful operation must independently authenticate its exact purpose against
/// the configured qualification and current policy/account permissions. The daemon constructs the
/// native implementation from local Core; arbitrary external providers are rejected at startup.
pub trait StreamTokenGatewayAdmissionProviderV1: Send + Sync + fmt::Debug {
    /// Return the stable credential-free provider handle.
    fn handle(&self) -> &str;
    /// Return the immutable configured identity without I/O or live-authority claims.
    ///
    /// This value must remain fixed for the lifetime of the provider. It only detects a substituted
    /// owner; every operation still authenticates its own current purpose and exact policy pins.
    fn configured_qualification(&self) -> StreamTokenGatewayAdmissionQualificationV1;
    /// Read the current authenticated public binding for startup qualification.
    ///
    /// This read grants no serving permission. `admit` independently checks eligibility for new
    /// requests; retained pending rows, acknowledgements, and lease release remain recoverable.
    ///
    /// # Errors
    ///
    /// Fails when the authoritative binding is unavailable, stale, or malformed.
    fn qualification(
        &self,
        deadline: Instant,
    ) -> Result<StreamTokenGatewayAdmissionQualificationV1, StreamTokenGatewayAdmissionErrorV1>;
    /// Atomically apply quota, allocate a sealed monotonic sequence, and append
    /// one ordered pending callback row.
    ///
    /// Exact replay must return the byte-identical retained record. Substituted
    /// material for the same request context must fail closed.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid or substituted requests, stale authority,
    /// conflicting durable state, unavailable admission state, or an expired deadline.
    /// An ambiguous mutation must be reconciled under the same request identity.
    fn admit(
        &self,
        request: &StreamTokenGatewayAdmissionRequestV1,
        deadline: Instant,
    ) -> Result<StreamTokenGatewayAdmissionResultV1, StreamTokenGatewayAdmissionErrorV1>;
    /// Admit and retain this call's move-only Admission proof for the reputation owner.
    ///
    /// Providers without a native proof perform an independent delivery check. Torii holds
    /// the proof only on this physical request's stack while reconciling predecessors.
    ///
    /// # Errors
    /// Propagates the exact admission failure under the original deadline.
    fn admit_for_delivery(
        &self,
        request: &StreamTokenGatewayAdmissionRequestV1,
        deadline: Instant,
    ) -> Result<
        (
            StreamTokenGatewayAdmissionResultV1,
            Option<Box<VerifiedStreamTokenGatewayCheckV1>>,
        ),
        StreamTokenGatewayAdmissionErrorV1,
    > {
        self.admit(request, deadline).map(|result| (result, None))
    }
    /// Return the oldest pending callback rows in gateway-sequence order.
    ///
    /// # Errors
    ///
    /// Returns an error if the bounded pending suffix cannot be authenticated
    /// under current authority before the original deadline.
    fn pending(
        &self,
        max_items: u32,
        deadline: Instant,
    ) -> Result<StreamTokenGatewayAdmissionReadbackV1, StreamTokenGatewayAdmissionErrorV1>;
    /// Prepare callback recovery under the original deadline, without signing an empty poll.
    ///
    /// Idle requires complete native preparation, including finality and current permissions;
    /// a preparation error must remain an error. Only a complete, unmetered prepared prefix
    /// matching the live foreground's original singleton commitment may skip a nonempty poll.
    /// Before Admission, the caller supplies no foreground digest. All nonempty work then
    /// requires the same signed Check as `pending`. Only background recovery may defer a
    /// foreground-owned singleton.
    ///
    /// # Errors
    ///
    /// Returns an error if native preparation, current authority, pending readback,
    /// or the original deadline check fails, including when no work is pending.
    fn pending_for_reconciliation(
        &self,
        max_items: u32,
        deadline: Instant,
        foreground_digest: &dyn Fn() -> Option<[u8; 32]>,
    ) -> Result<StreamTokenGatewayReconciliationReadV1, StreamTokenGatewayAdmissionErrorV1>;
    /// Durably acknowledge one callback only after reputation admission succeeds.
    ///
    /// # Errors
    ///
    /// Returns an error for a substituted record, unresolved reputation delivery,
    /// stale authority, durable-state conflict, unavailable storage, or an expired
    /// deadline. Ambiguous acknowledgements require exact reconciliation.
    fn acknowledge(
        &self,
        record: &StreamTokenGatewayAdmissionRecordV1,
        deadline: Instant,
    ) -> Result<StreamTokenGatewayAdmissionAckV1, StreamTokenGatewayAdmissionErrorV1>;
    /// Acknowledge the exact pending Accepted record and consume its final Serving proof.
    ///
    /// Only the last callback for the caller's own physical attempt may use this operation.
    /// The Serving proof must authenticate the original acknowledgement execution and its
    /// Delivered reputation record. This operation makes no first-write or replay claim.
    ///
    /// # Errors
    /// Refuses an unsuccessful acknowledgement or a missing, stale or substituted Serving
    /// proof under the original deadline.
    fn acknowledge_for_serving(
        &self,
        request: &StreamTokenGatewayAdmissionRequestV1,
        record: &StreamTokenGatewayAdmissionRecordV1,
        deadline: Instant,
    ) -> Result<StreamTokenGatewayAdmissionRecordV1, StreamTokenGatewayAdmissionErrorV1> {
        self.acknowledge(record, deadline)?;
        self.confirm_serving(request, record, deadline)
    }
    /// Idempotently release one accepted cross-replica concurrency lease.
    ///
    /// A crashed caller need not run this method: the deployment provider must expire the lease at
    /// `lease_expires_at_unix_ms` before admitting another stream against the signed ceiling.
    ///
    /// # Errors
    ///
    /// Returns an error if the record or current authority cannot be authenticated,
    /// the lease transition conflicts or is unavailable, or the original deadline
    /// expires; an ambiguous result requires exact reconciliation.
    fn release_lease(
        &self,
        record: &StreamTokenGatewayAdmissionRecordV1,
        deadline: Instant,
    ) -> Result<StreamTokenGatewayAdmissionAckV1, StreamTokenGatewayAdmissionErrorV1>;
    /// Authorize this same Accepted physical attempt after its reputation callback is acknowledged.
    ///
    /// The implementation must consume a fresh authenticated current Serving observation at its
    /// final synchronous handoff, checking the original lease, policy and account permissions.
    /// Historical admission or acknowledgement DTOs alone cannot authorize this operation.
    /// Reuse the caller's original absolute deadline for every proof and any retry.
    ///
    /// # Errors
    ///
    /// Returns an error if fresh serving evidence, the original lease, policy,
    /// account permissions, or acknowledged reputation delivery cannot be proven
    /// before the original deadline.
    fn confirm_serving(
        &self,
        request: &StreamTokenGatewayAdmissionRequestV1,
        record: &StreamTokenGatewayAdmissionRecordV1,
        deadline: Instant,
    ) -> Result<StreamTokenGatewayAdmissionRecordV1, StreamTokenGatewayAdmissionErrorV1>;
}
/// Native reputation delivery for an exact consensus-owned admission record.
///
/// The daemon constructs this owner directly from native Core proof and software custody.
/// The configured binding identifies its gateway; it is never authority to sign or acknowledge.
/// Each call independently authenticates the original record, governed recorder intent and
/// current disposition using the caller's original deadline. Local queues and journals alone
/// cannot establish successful delivery.
pub trait StreamTokenReputationDeliveryV1: Send + Sync + fmt::Debug {
    /// Return the immutable configured gateway identity without I/O or an authority claim.
    fn configured_qualification(&self) -> StreamTokenGatewayAdmissionQualificationV1;
    /// Finish or recover the exact native delivery and authenticate its closed disposition.
    ///
    /// Counted outcomes must retain their original governed transaction payload across retries.
    /// A still-pending or merely expiry-eligible intent is not success: expiry must be committed
    /// and independently proven first. Native acknowledgement rechecks the disposition, and a
    /// subsequent Serving proof requires Delivered for an Accepted physical attempt.
    ///
    /// # Errors
    /// Rejects substituted records, unavailable or stale authority, unresolved delivery and
    /// expired deadlines. Recovery never extends the deadline or creates a replacement intent.
    fn deliver(
        &self,
        record: &StreamTokenGatewayAdmissionRecordV1,
        deadline: Instant,
    ) -> Result<(), StreamTokenGatewayAdmissionErrorV1>;
    /// Consume the current request's exact original Admission Check after prefix validation.
    ///
    /// # Errors
    /// Rejects providers without native proof custody, mismatched sources and failed
    /// reauthentication. A rejected proof must never trigger a replacement signature.
    fn deliver_from_admission(
        &self,
        _request: &StreamTokenGatewayAdmissionRequestV1,
        _record: &StreamTokenGatewayAdmissionRecordV1,
        _deadline: Instant,
        _proof: VerifiedStreamTokenGatewayCheckV1,
    ) -> Result<(), StreamTokenGatewayAdmissionErrorV1> {
        Err(StreamTokenGatewayAdmissionErrorV1::BindingMismatch)
    }
}
// One process-local scheduling hint per capture. The foreground owns the strong reference
// only while it can finish this specific request. It never supplies evidence of delivery.
struct ForegroundAdmission {
    request: StreamTokenGatewayAdmissionRequestV1,
    deadline: Instant,
    // Published only after a signed Admission authenticates this request's original record.
    pending_digest: OnceLock<[u8; 32]>,
}

/// Qualified Torii capture boundary combining native admission with finalized reputation delivery.
#[derive(Clone)]
pub struct StreamTokenAdmissionCaptureV1 {
    provider: Arc<dyn StreamTokenGatewayAdmissionProviderV1>,
    reputation: Arc<dyn StreamTokenReputationDeliveryV1>,
    expected_handle: Arc<str>,
    expected_qualification: StreamTokenGatewayAdmissionQualificationV1,
    reconcile_max_items: u32,
    operation_timeout: Duration,
    foreground: Arc<Mutex<Weak<ForegroundAdmission>>>,
}
impl fmt::Debug for StreamTokenAdmissionCaptureV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StreamTokenAdmissionCaptureV1")
            .field("expected_handle", &self.expected_handle)
            .field("expected_qualification", &self.expected_qualification)
            .field("reconcile_max_items", &self.reconcile_max_items)
            .field("operation_timeout", &self.operation_timeout)
            .finish_non_exhaustive()
    }
}
impl StreamTokenAdmissionCaptureV1 {
    /// Construct and live-qualify the strict production capture boundary.
    ///
    /// # Errors
    ///
    /// Rejects unavailable, substituted, stale, inert, or test-marked public bindings and a
    /// substituted native delivery binding. A current recovery-only binding is allowed;
    /// the provider independently authorizes new admissions.
    pub fn try_new(
        expected_handle: impl Into<String>,
        expected_qualification: StreamTokenGatewayAdmissionQualificationV1,
        reconcile_max_items: u32,
        operation_timeout: Duration,
        provider: Arc<dyn StreamTokenGatewayAdmissionProviderV1>,
        reputation: Arc<dyn StreamTokenReputationDeliveryV1>,
    ) -> Result<Self, StreamTokenGatewayAdmissionErrorV1> {
        let deadline = operation_deadline(operation_timeout)?;
        let expected_handle = expected_handle.into();
        expected_qualification.validate()?;
        if !is_production_runtime_handle(&expected_handle)
            || provider.handle() != expected_handle
            || provider.configured_qualification() != expected_qualification
            || reputation.configured_qualification() != expected_qualification
            || reconcile_max_items == 0
            || reconcile_max_items > STREAM_TOKEN_GATEWAY_RECONCILE_MAX_ITEMS_V1
        {
            return Err(StreamTokenGatewayAdmissionErrorV1::BindingMismatch);
        }
        if provider.qualification(deadline)? != expected_qualification {
            return Err(StreamTokenGatewayAdmissionErrorV1::BindingMismatch);
        }
        let capture = Self {
            provider,
            reputation,
            expected_handle: Arc::from(expected_handle),
            expected_qualification,
            reconcile_max_items,
            operation_timeout,
            foreground: Arc::default(),
        };
        capture.ensure_configured_binding(deadline)?;
        Ok(capture)
    }
    /// Revalidate this capture against an independently derived launch binding.
    ///
    /// # Errors
    ///
    /// Rejects substituted launch inputs or live provider drift.
    pub fn validate_expected_binding(
        &self,
        expected_handle: &str,
        expected_qualification: StreamTokenGatewayAdmissionQualificationV1,
        expected_reconcile_max_items: u32,
        expected_operation_timeout: Duration,
    ) -> Result<(), StreamTokenGatewayAdmissionErrorV1> {
        expected_qualification.validate()?;
        if !is_production_runtime_handle(expected_handle)
            || self.expected_handle.as_ref() != expected_handle
            || self.expected_qualification != expected_qualification
            || self.reconcile_max_items != expected_reconcile_max_items
            || self.operation_timeout != expected_operation_timeout
        {
            return Err(StreamTokenGatewayAdmissionErrorV1::BindingMismatch);
        }
        let deadline = self.begin_operation()?;
        self.ensure_configured_binding(deadline)?;
        if self.provider.qualification(deadline)? != self.expected_qualification {
            return Err(StreamTokenGatewayAdmissionErrorV1::StaleOrRevoked);
        }
        self.ensure_configured_binding(deadline)
    }
    /// Establish the original deadline before admission work or blocking-worker queuing.
    ///
    /// # Errors
    /// Rejects an invalid configured duration or monotonic-clock overflow.
    pub fn begin_operation(&self) -> Result<Instant, StreamTokenGatewayAdmissionErrorV1> {
        operation_deadline(self.operation_timeout)
    }
    /// Commit one admission and synchronously deliver its exact typed outcome.
    ///
    /// The external row remains pending if reputation admission or durable
    /// acknowledgement fails, so a restart can replay it exactly.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid requests, provider drift, unavailable or
    /// substituted admission evidence, failed reputation delivery or acknowledgement,
    /// failed current serving authorization, or expiration of the original deadline.
    pub fn admit(
        &self,
        request: &StreamTokenGatewayAdmissionRequestV1,
        deadline: Instant,
    ) -> Result<StreamTokenGatewayAdmissionRecordV1, StreamTokenGatewayAdmissionErrorV1> {
        ensure_live(deadline)?;
        request.validate()?;
        self.reconcile_until(None, deadline)?;
        self.ensure_configured_binding(deadline)?;
        // The externally visible Admit can precede the return of its authenticated readback.
        let foreground = self.track_foreground(request, deadline);
        let (admission, proof) = self.provider.admit_for_delivery(request, deadline)?;
        admission.validate_for_request(request, self.expected_qualification)?;
        self.ensure_configured_binding(deadline)?;
        let required = match admission.delivery_state {
            StreamTokenGatewayAdmissionDeliveryStateV1::Pending {
                predecessor_sequence,
            } => {
                if let Some(owner) = &foreground {
                    let singleton = StreamTokenGatewayAdmissionReadbackV1 {
                        acknowledged_through_sequence: predecessor_sequence,
                        high_water_sequence: admission.record.outcome.binding.gateway_sequence,
                        records: vec![admission.record],
                    };
                    if let Ok(digest) = stream_token_gateway_pending_readback_digest_v1(
                        self.expected_qualification,
                        self.reconcile_max_items,
                        &singleton,
                    ) {
                        let _ = owner.pending_digest.set(digest);
                    }
                }
                self.reconcile_until(Some(&admission.record), deadline)?
            }
            StreamTokenGatewayAdmissionDeliveryStateV1::AcknowledgedExactReplay { .. } => {
                RequiredRecord::Acknowledged
            }
        };
        let accepted = admission.record.outcome.status == StreamTokenValidationStatusV1::Accepted;
        match required {
            RequiredRecord::Absent => {
                return Err(StreamTokenGatewayAdmissionErrorV1::SubstitutedOutcome);
            }
            RequiredRecord::Acknowledged => {
                self.deliver_acknowledged_replay(&admission.record, deadline)?;
            }
            RequiredRecord::Pending if accepted => {
                // Every predecessor is already acknowledged. Keep this callback's durable
                // acknowledgement and final serving handoff together under one deadline.
                ensure_live(deadline)?;
                if let Some(proof) = proof {
                    self.reputation.deliver_from_admission(
                        request,
                        &admission.record,
                        deadline,
                        *proof,
                    )?;
                } else {
                    self.reputation.deliver(&admission.record, deadline)?;
                }
                self.ensure_configured_binding(deadline)?;
            }
            RequiredRecord::Pending => self.deliver_record(&admission.record, deadline)?,
        }
        ensure_live(deadline)?;
        if accepted {
            let serving = if required == RequiredRecord::Pending {
                self.provider
                    .acknowledge_for_serving(request, &admission.record, deadline)?
            } else {
                self.provider
                    .confirm_serving(request, &admission.record, deadline)?
            };
            if serving != admission.record {
                return Err(StreamTokenGatewayAdmissionErrorV1::SubstitutedOutcome);
            }
        }
        ensure_live(deadline)?;
        Ok(admission.record)
    }
    fn track_foreground(
        &self,
        request: &StreamTokenGatewayAdmissionRequestV1,
        deadline: Instant,
    ) -> Option<Arc<ForegroundAdmission>> {
        if norito::core::decode_limits_active() {
            return None;
        }
        let mut slot = self.foreground.try_lock().ok()?;
        if slot.strong_count() != 0 {
            return None;
        }
        let foreground = Arc::new(ForegroundAdmission {
            request: request.clone(),
            deadline,
            pending_digest: OnceLock::new(),
        });
        *slot = Arc::downgrade(&foreground);
        Some(foreground)
    }

    fn foreground_pending_digest(&self) -> Option<[u8; 32]> {
        if norito::core::decode_limits_active() {
            return None;
        }
        let owner = self.foreground.try_lock().ok()?.upgrade()?;
        if Instant::now() >= owner.deadline {
            return None;
        }
        owner.pending_digest.get().copied()
    }

    fn foreground_owns_only_pending(
        &self,
        pending: &StreamTokenGatewayAdmissionReadbackV1,
    ) -> bool {
        let [record] = pending.records.as_slice() else {
            return false;
        };
        if pending.high_water_sequence != record.outcome.binding.gateway_sequence
            || norito::core::decode_limits_active()
        {
            return false;
        }
        let owner = self
            .foreground
            .try_lock()
            .ok()
            .and_then(|slot| slot.upgrade());
        owner.is_some_and(|owner| {
            owner.request.serving_attempt_id == record.serving_attempt_id
                && record
                    .validate_for_request(&owner.request, self.expected_qualification)
                    .is_ok()
                && Instant::now() < owner.deadline
        })
    }

    /// Replay the oldest durable callback suffix after a crash or outage.
    ///
    /// # Errors
    ///
    /// Fails closed on provider drift, unordered/substituted pending rows,
    /// reputation rejection, or acknowledgement failure.
    pub fn reconcile_pending(&self) -> Result<u32, StreamTokenGatewayAdmissionErrorV1> {
        self.reconcile_one_batch(None, self.begin_operation()?)
            .map(|outcome| outcome.delivered)
    }
    /// Run one background tick, deferring an exact locally owned singleton or an empty poll.
    ///
    /// # Errors
    /// Preserves preparation, binding, deadline, readback, callback and acknowledgement errors.
    pub fn reconcile_background(
        &self,
    ) -> Result<StreamTokenReconciliationOutcomeV1, StreamTokenGatewayAdmissionErrorV1> {
        let deadline = self.begin_operation()?;
        self.ensure_configured_binding(deadline)?;
        let pending = self.provider.pending_for_reconciliation(
            self.reconcile_max_items,
            deadline,
            &|| self.foreground_pending_digest(),
        )?;
        self.ensure_configured_binding(deadline)?;
        match pending {
            StreamTokenGatewayReconciliationReadV1::Idle => {
                Ok(StreamTokenReconciliationOutcomeV1::Idle)
            }
            StreamTokenGatewayReconciliationReadV1::ForegroundInProgress => {
                Ok(StreamTokenReconciliationOutcomeV1::ForegroundInProgress)
            }
            StreamTokenGatewayReconciliationReadV1::Checked(pending)
                if self.foreground_owns_only_pending(&pending) =>
            {
                // No record may be omitted, including a later row beyond a one-record page.
                pending.validate(self.reconcile_max_items, self.expected_qualification)?;
                self.ensure_configured_binding(deadline)?;
                Ok(StreamTokenReconciliationOutcomeV1::ForegroundInProgress)
            }
            StreamTokenGatewayReconciliationReadV1::Checked(pending) => self
                .reconcile_readback(None, deadline, &(pending))
                .map(|outcome| StreamTokenReconciliationOutcomeV1::Reconciled(outcome.delivered)),
        }
    }
    /// Release an accepted external concurrency lease idempotently.
    ///
    /// # Errors
    ///
    /// Rejects substituted records or a drifting/unavailable provider. A
    /// failed release remains bounded by the externally authenticated expiry.
    pub fn release_lease(
        &self,
        record: &StreamTokenGatewayAdmissionRecordV1,
    ) -> Result<StreamTokenGatewayAdmissionAckV1, StreamTokenGatewayAdmissionErrorV1> {
        let deadline = self.begin_operation()?;
        record.validate_shape(self.expected_qualification)?;
        if record.outcome.status != StreamTokenValidationStatusV1::Accepted {
            return Err(StreamTokenGatewayAdmissionErrorV1::InvalidRequest);
        }
        self.ensure_configured_binding(deadline)?;
        let released = self.provider.release_lease(record, deadline)?;
        self.ensure_configured_binding(deadline)?;
        Ok(released)
    }
    fn reconcile_until(
        &self,
        required_record: Option<&StreamTokenGatewayAdmissionRecordV1>,
        deadline: Instant,
    ) -> Result<RequiredRecord, StreamTokenGatewayAdmissionErrorV1> {
        let mut delivered = 0_u32;
        loop {
            let batch = if required_record.is_some() {
                // A concrete record always needs an authenticated ordered prefix.
                self.reconcile_one_batch(required_record, deadline)?
            } else {
                // Before Admit, emptiness only skips optional recovery. A racing record
                // still precedes ours in the signed post-admission prefix.
                self.ensure_configured_binding(deadline)?;
                let read = self.provider.pending_for_reconciliation(
                    self.reconcile_max_items,
                    deadline,
                    &|| None,
                )?;
                self.ensure_configured_binding(deadline)?;
                match read {
                    StreamTokenGatewayReconciliationReadV1::Idle => {
                        return Ok(RequiredRecord::Absent);
                    }
                    StreamTokenGatewayReconciliationReadV1::ForegroundInProgress => {
                        return Err(StreamTokenGatewayAdmissionErrorV1::SubstitutedOutcome);
                    }
                    StreamTokenGatewayReconciliationReadV1::Checked(pending) => {
                        self.reconcile_readback(None, deadline, &pending)?
                    }
                }
            };
            delivered = delivered
                .checked_add(batch.delivered)
                .ok_or(StreamTokenGatewayAdmissionErrorV1::SubstitutedOutcome)?;
            if batch.required != RequiredRecord::Absent
                || (required_record.is_none() && batch.delivered == 0)
            {
                return Ok(batch.required);
            }
            if batch.delivered == 0 || delivered > self.expected_qualification.max_pending {
                return Err(StreamTokenGatewayAdmissionErrorV1::Unavailable);
            }
        }
    }
    fn reconcile_one_batch(
        &self,
        required_record: Option<&StreamTokenGatewayAdmissionRecordV1>,
        deadline: Instant,
    ) -> Result<StreamTokenReconcileBatchV1, StreamTokenGatewayAdmissionErrorV1> {
        self.ensure_configured_binding(deadline)?;
        let pending = self.provider.pending(self.reconcile_max_items, deadline)?;
        self.reconcile_readback(required_record, deadline, &(pending))
    }
    fn reconcile_readback(
        &self,
        required_record: Option<&StreamTokenGatewayAdmissionRecordV1>,
        deadline: Instant,
        pending: &StreamTokenGatewayAdmissionReadbackV1,
    ) -> Result<StreamTokenReconcileBatchV1, StreamTokenGatewayAdmissionErrorV1> {
        pending.validate(self.reconcile_max_items, self.expected_qualification)?;
        self.ensure_configured_binding(deadline)?;
        let mut delivery_count = pending.records.len();
        let mut required_state = RequiredRecord::Absent;
        if let Some(required) = required_record {
            let required_sequence = required.outcome.binding.gateway_sequence;
            if pending.acknowledged_through_sequence >= required_sequence {
                return Ok(StreamTokenReconcileBatchV1 {
                    delivered: 0,
                    required: RequiredRecord::Acknowledged,
                });
            }
            if pending.high_water_sequence < required_sequence {
                return Err(StreamTokenGatewayAdmissionErrorV1::SubstitutedOutcome);
            }
            match pending
                .records
                .iter()
                .position(|record| record.outcome.binding.gateway_sequence == required_sequence)
            {
                Some(position) => {
                    if &pending.records[position] != required {
                        return Err(StreamTokenGatewayAdmissionErrorV1::SubstitutedOutcome);
                    }
                    // Only drain predecessors here. The caller finishes the exact
                    // required record, after the full signed prefix has been validated.
                    delivery_count = position;
                    required_state = RequiredRecord::Pending;
                }
                None if pending.records.len() == self.reconcile_max_items as usize => {}
                None => return Err(StreamTokenGatewayAdmissionErrorV1::SubstitutedOutcome),
            }
        }
        for record in pending.records.iter().take(delivery_count) {
            self.deliver_record(record, deadline)?;
        }
        self.ensure_configured_binding(deadline)?;
        Ok(StreamTokenReconcileBatchV1 {
            delivered: u32::try_from(delivery_count)
                .map_err(|_| StreamTokenGatewayAdmissionErrorV1::SubstitutedOutcome)?,
            required: required_state,
        })
    }
    fn deliver_acknowledged_replay(
        &self,
        record: &StreamTokenGatewayAdmissionRecordV1,
        deadline: Instant,
    ) -> Result<(), StreamTokenGatewayAdmissionErrorV1> {
        ensure_live(deadline)?;
        self.reputation.deliver(record, deadline)?;
        ensure_live(deadline)?;
        if self.provider.acknowledge(record, deadline)?
            != StreamTokenGatewayAdmissionAckV1::ExactReplay
        {
            return Err(StreamTokenGatewayAdmissionErrorV1::SubstitutedOutcome);
        }
        self.ensure_configured_binding(deadline)
    }
    fn deliver_record(
        &self,
        record: &StreamTokenGatewayAdmissionRecordV1,
        deadline: Instant,
    ) -> Result<(), StreamTokenGatewayAdmissionErrorV1> {
        ensure_live(deadline)?;
        self.reputation.deliver(record, deadline)?;
        ensure_live(deadline)?;
        self.provider.acknowledge(record, deadline)?;
        self.ensure_configured_binding(deadline)?;
        Ok(())
    }
    fn ensure_configured_binding(
        &self,
        deadline: Instant,
    ) -> Result<(), StreamTokenGatewayAdmissionErrorV1> {
        ensure_live(deadline)?;
        if self.provider.handle() != self.expected_handle.as_ref()
            || self.provider.configured_qualification() != self.expected_qualification
            || self.reputation.configured_qualification() != self.expected_qualification
        {
            return Err(StreamTokenGatewayAdmissionErrorV1::StaleOrRevoked);
        }
        ensure_live(deadline)
    }
}
fn operation_deadline(timeout: Duration) -> Result<Instant, StreamTokenGatewayAdmissionErrorV1> {
    if timeout.is_zero() || timeout > Duration::from_secs(60) {
        return Err(StreamTokenGatewayAdmissionErrorV1::InvalidRequest);
    }
    Instant::now()
        .checked_add(timeout)
        .ok_or(StreamTokenGatewayAdmissionErrorV1::Unavailable)
}
fn ensure_live(deadline: Instant) -> Result<(), StreamTokenGatewayAdmissionErrorV1> {
    if Instant::now() >= deadline {
        return Err(StreamTokenGatewayAdmissionErrorV1::Unavailable);
    }
    Ok(())
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RequiredRecord {
    Absent,
    Pending,
    Acknowledged,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StreamTokenReconcileBatchV1 {
    delivered: u32,
    required: RequiredRecord,
}
#[cfg(test)]
#[path = "stream_token_admission/tests.rs"]
pub(crate) mod tests;
