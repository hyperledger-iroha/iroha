//! Durable orchestration of caller-retained prepared artifacts; no witness serialization.

use super::*;
use crate::workflow::{
    BuiltStepPayload, CommittedOutcome, Digest32, DispatchOutcome, DriverIdentityV1, RoundContext,
    RoundRecovery, RoundReport, RoundStatusReport, SignedStepTransaction, StepContext,
    StepDescriptorV1, StepFailure, SystemWorkflowClock, TransactionIdentityV1, WorkflowAccount,
    WorkflowBindingV1, WorkflowClock, WorkflowDriver, WorkflowEngine, WorkflowError,
    WorkflowErrorCode, WorkflowFuture, WorkflowHandle, WorkflowId, WorkflowIdentityV1,
    WorkflowJournalV1, WorkflowLedger, WorkflowPlanV1, WorkflowProgressV1, WorkflowRunOptions,
    WorkflowStorage, WorkflowStorageDurability, domain_digest,
};
use iroha_data_model::{
    block::consensus::SumeragiRootScope,
    privacy::PRIVATE_SETTLEMENT_MAX_CLEANUP_TRANSACTION_BYTES_V1,
    sumeragi_finality::{FinalityError, FinalityReadError, SumeragiFinalityVerifier},
    transaction::FeeChargeKind,
};
use std::sync::{Arc, Mutex};

mod abort;
mod observation;
mod phases;
use observation::SettlementLedger;
pub use phases::PrivateSettlementLegEvidence;
use phases::{OnlinePhases, PhasePass, PhaseRun, SettlementPhases};

const AVAILABILITY: usize = 0;
const PREPARE: usize = 1;
const REGISTER: usize = 2;
const COMMIT: usize = 3;
const FINALIZE: usize = 4;
const ABORT: usize = 5;
// The workflow contract's round transcript ceiling. 255 fixed-shape BLS certificates fit well
// below it; restricted materials never enter it. ML-DSA-65 certificates outgrow it far below
// 255 legs, as they do the receipt ceiling; the maximum-size fixture pins where. The first
// (availability) round then fails, before anything is registered on chain.
// TODO: 255 ML-DSA-65 legs need larger workflow, receipt and transaction limits.
const CERTIFICATE_TRANSCRIPT_BYTES: u32 = 1_048_576;
// Torii admits a Register only while two inclusion heights remain (`height + 2 <= expiry`)
// and a Finalize only while one remains (`height + 1 <= expiry`).
const REGISTER_INCLUSION_HEIGHTS: u64 = 2;
const FINALIZE_INCLUSION_HEIGHTS: u64 = 1;
// Repeats of one call's Commit collection never exceed this, whatever the caller's
// observation timeout and poll interval.
const MAX_COMMIT_COLLECTION_REPEATS: u32 = 64;

/// Original restricted prepared artifacts retained by the caller across restart.
///
/// This object accepts proof bytes and encrypted audit capsules, never plaintext
/// witnesses or spending keys. Supply the same artifacts again when reopening the
/// operation. Its journal binds exact artifact digests without copying them into storage.
/// Structural validation is not a local proof-verification claim: produce these artifacts
/// with the existing native settlement prover; committees independently verify every proof.
#[derive(Clone)]
pub struct PrivateSettlementRequest(Arc<Prepared>);
struct Prepared {
    account_batch: Option<iroha_data_model::nexus::account_bridge::PrivateSettlementAccountBatchV1>,
    materials: Vec<PrivateSettlementProvisionalLegMaterialV1>,
    endpoints: Vec<Vec<Url>>,
    /// The caller's local allowance for any signed carrier's canonical frame.
    max_carrier_bytes: u64,
    /// The Register limit: the governed limit within the caller's allowance.
    max_register_carrier_bytes: u64,
    digest: Digest32,
}
impl std::fmt::Debug for PrivateSettlementRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PrivateSettlementRequest")
            .field("bundle_id", &self.manifest().bundle_id)
            .field("legs", &self.0.materials.len())
            .finish_non_exhaustive()
    }
}
impl PrivateSettlementRequest {
    /// Validate exact provisional artifacts and their roster-aligned transport endpoints.
    ///
    /// `max_carrier_bytes` bounds the canonical signed frame of every carrier, Register
    /// included; no larger protocol ceiling is silently substituted. When the active
    /// governed Register limit is smaller than the local allowance, use
    /// [`Self::with_register_limit`] so Finalize and Abort keep the allowance. Passing
    /// that governed limit here instead also holds Finalize and Abort to it, so it can
    /// refuse the cleanup that admission accepts under the fixed cleanup frame. Endpoints
    /// may be updated on resume; original authority and all cryptographic/material
    /// bindings remain fixed.
    /// # Errors
    /// Incomplete/substituted material, unsupported fees, endpoints or carrier bound.
    pub fn new(
        materials: Vec<PrivateSettlementProvisionalLegMaterialV1>,
        endpoints: Vec<Vec<Url>>,
        max_carrier_bytes: u64,
    ) -> std::result::Result<Self, PrivateSettlementError> {
        Self::with_register_limit(materials, endpoints, max_carrier_bytes, max_carrier_bytes)
    }

    /// Validate the request as [`Self::new`] with a separate governed Register limit.
    ///
    /// Admission bounds Register by the active governed limit, including the Finalize or
    /// Abort continuation it reserves, but admits Finalize and Abort under the fixed
    /// cleanup frame. `max_carrier_bytes` is the caller's local allowance for every
    /// carrier; Register is held to the smaller of it and `max_register_carrier_bytes`,
    /// and Finalize and Abort to the smaller of it and the fixed cleanup frame. A small
    /// Register limit therefore cannot refuse the cleanup that still closes the bundle.
    /// Neither limit enters the request digest or the workflow identity.
    /// # Errors
    /// As [`Self::new`], or for a zero Register limit.
    pub fn with_register_limit(
        materials: Vec<PrivateSettlementProvisionalLegMaterialV1>,
        endpoints: Vec<Vec<Url>>,
        max_carrier_bytes: u64,
        max_register_carrier_bytes: u64,
    ) -> std::result::Result<Self, PrivateSettlementError> {
        Self::with_register_limit_and_account_batch(
            materials,
            endpoints,
            max_carrier_bytes,
            max_register_carrier_bytes,
            None,
        )
    }

    /// Bind the exact ordinary-account payout plan to all proved legs, including on resume.
    ///
    /// Every carrier, Register included, is held to `max_carrier_bytes`, as for [`Self::new`].
    /// # Errors
    /// Fails when the plan is absent for a funded leg or differs from any proved digest.
    pub fn with_account_batch(
        materials: Vec<PrivateSettlementProvisionalLegMaterialV1>,
        endpoints: Vec<Vec<Url>>,
        max_carrier_bytes: u64,
        account_batch: Option<
            iroha_data_model::nexus::account_bridge::PrivateSettlementAccountBatchV1,
        >,
    ) -> std::result::Result<Self, PrivateSettlementError> {
        Self::with_register_limit_and_account_batch(
            materials,
            endpoints,
            max_carrier_bytes,
            max_carrier_bytes,
            account_batch,
        )
    }

    /// [`Self::with_register_limit`] and [`Self::with_account_batch`] together: a separate
    /// governed Register limit and the exact ordinary-account payout plan.
    /// # Errors
    /// As [`Self::with_register_limit`] and [`Self::with_account_batch`].
    pub fn with_register_limit_and_account_batch(
        materials: Vec<PrivateSettlementProvisionalLegMaterialV1>,
        endpoints: Vec<Vec<Url>>,
        max_carrier_bytes: u64,
        max_register_carrier_bytes: u64,
        account_batch: Option<
            iroha_data_model::nexus::account_bridge::PrivateSettlementAccountBatchV1,
        >,
    ) -> std::result::Result<Self, PrivateSettlementError> {
        let first = materials.first().ok_or(PrivateSettlementError::Binding)?;
        let batch_digest = account_batch
            .as_ref()
            .map(|batch| {
                if batch.network_id != first.manifest.network_id {
                    return Err(PrivateSettlementError::Binding);
                }
                batch
                    .authorization_for_pools(
                        first
                            .manifest
                            .legs
                            .iter()
                            .map(|leg| (leg.route, leg.pool_id)),
                    )
                    .map(iroha_crypto::Hash::new)
                    .map_err(|_| PrivateSettlementError::Binding)
            })
            .transpose()?;
        first
            .manifest
            .validate_provisional()
            .map_err(|_| PrivateSettlementError::Binding)?;
        if materials.len() != first.manifest.legs.len()
            || endpoints.len() != materials.len()
            || !(1..=PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1 as u64).contains(&max_carrier_bytes)
            || max_register_carrier_bytes == 0
            || first
                .manifest
                .public_fee_intent
                .charge_limits()
                .iter()
                .any(|limit| limit.kind == FeeChargeKind::PipelineGas)
        {
            return Err(PrivateSettlementError::Binding);
        }
        let mut bindings = Vec::with_capacity(materials.len());
        for (index, (material, endpoints)) in materials.iter().zip(&endpoints).enumerate() {
            material
                .validate()
                .map_err(|_| PrivateSettlementError::Binding)?;
            validate_private_settlement_committee_endpoints_v1(endpoints)
                .map_err(|_| PrivateSettlementError::Binding)?;
            if material.delta.account_batch_digest != batch_digest
                || material.manifest != first.manifest
                || usize::from(material.statement.leg_ordinal) != index
            {
                return Err(PrivateSettlementError::Binding);
            }
            // validate() matched the canonical payload digest and byte length to
            // this body. Prepared owns the checked bytes and exposes no mutator.
            bindings.push((
                material.availability_body.payload_digest,
                material.availability_body,
            ));
        }
        let bytes = norito::encode_canonical(&(first.manifest.clone(), bindings))?;
        let digest = domain_digest(b"iroha:private-settlement:prepared-request:v1\0", &[&bytes]);
        Ok(Self(Arc::new(Prepared {
            account_batch,
            materials,
            endpoints,
            max_carrier_bytes,
            max_register_carrier_bytes: max_register_carrier_bytes.min(max_carrier_bytes),
            digest,
        })))
    }

    /// Admission's canonical-frame limit for this request's carrier of `phase`.
    ///
    /// Register gets the governed Register limit, which also bounds its continuation
    /// reservation. Finalize and Abort get the fixed cleanup frame, never the Register
    /// limit. Both stay within the caller's allowance.
    fn carrier_limit(&self, phase: usize) -> u64 {
        if phase == REGISTER {
            self.0.max_register_carrier_bytes
        } else {
            self.0
                .max_carrier_bytes
                .min(PRIVATE_SETTLEMENT_MAX_CLEANUP_TRANSACTION_BYTES_V1)
        }
    }
    /// Borrow the exact original prepared artifacts for advanced audit and transport inspection.
    ///
    /// These contain public statements and proofs plus encrypted outputs/audit capsules. They
    /// never contain a wallet witness, spending key or plaintext audit opening. This structural
    /// request accessor grants no verification or settlement authority and creates no copy.
    #[must_use]
    pub fn materials(&self) -> &[PrivateSettlementProvisionalLegMaterialV1] {
        &self.0.materials
    }

    /// Encode the original public/proved material vector as canonical Norito data.
    ///
    /// Counts the exact retained vector before allocating an output frame, without cloning
    /// proof or capsule owners. These bytes have no successful-execution or receipt authority.
    /// # Errors
    /// The complete canonical frame exceeds the caller's local allowance, or encoding fails.
    pub fn encode_materials(
        &self,
        maximum_bytes: usize,
    ) -> std::result::Result<Vec<u8>, PrivateSettlementError> {
        if norito::canonical_frame_len(&self.0.materials)? > maximum_bytes {
            return Err(PrivateSettlementError::Capacity);
        }
        Ok(norito::encode_canonical(&self.0.materials)?)
    }

    /// Public intent skeleton bound to the exact original proof/capsule artifacts.
    #[must_use]
    pub fn manifest(&self) -> &AtomicPrivateSettlementV1 {
        &self.0.materials[0].manifest
    }
    fn plan(&self) -> WorkflowPlanV1 {
        let round = |label| {
            StepDescriptorV1::offchain_round(label, self.0.digest, true, 0, 0)
                .with_max_transcript_bytes(CERTIFICATE_TRANSCRIPT_BYTES)
        };
        WorkflowPlanV1 {
            kind: crate::workflow::WorkflowKindV1::PrivateSettlement,
            instance: hex::encode(self.manifest().bundle_id.as_ref()),
            driver: driver_identity(),
            request_context_digest: self.0.digest,
            steps: vec![
                round("availability"),
                round("prepare"),
                StepDescriptorV1::transaction("register", self.0.digest),
                round("commit"),
                StepDescriptorV1::transaction("finalize", self.0.digest),
            ],
        }
    }
    fn manifest_with(
        &self,
        certificates: &[PrivateSettlementSidecarAvailabilityV1],
    ) -> std::result::Result<AtomicPrivateSettlementV1, PrivateSettlementError> {
        private_settlement_manifest_with_availability_v1(
            AvailabilityMaterials::Prepared(self),
            certificates,
        )
        .map_err(PrivateSettlementError::Protocol)
    }

    fn barrier(
        &self,
        journal: &WorkflowJournalV1,
    ) -> std::result::Result<PrivateSettlementPrepareBarrierV1, PrivateSettlementError> {
        let availability =
            transcript::<Vec<PrivateSettlementSidecarAvailabilityV1>>(journal, AVAILABILITY)?;
        let manifest = self.manifest_with(&availability)?;
        let certificates =
            transcript::<Vec<PrivateSettlementPhaseCertificateV1>>(journal, PREPARE)?;
        self.barrier_with(manifest, certificates)
    }

    /// The complete barrier over the retained manifest, deltas and committee authorities.
    ///
    /// The Prepare QCs may come from anywhere: each is verified against the retained
    /// authority of its leg, and its body is fixed by the retained manifest and leg.
    fn barrier_with(
        &self,
        manifest: AtomicPrivateSettlementV1,
        certificates: Vec<PrivateSettlementPhaseCertificateV1>,
    ) -> std::result::Result<PrivateSettlementPrepareBarrierV1, PrivateSettlementError> {
        Client::build_private_settlement_prepare_barrier_v1(
            manifest,
            &self
                .0
                .materials
                .iter()
                .map(|m| m.committee_authority.clone())
                .collect::<Vec<_>>(),
            self.0.materials.iter().map(|m| m.delta.clone()).collect(),
            certificates,
        )
        .map_err(PrivateSettlementError::Protocol)
    }
}

/// Local call bounds; these never change consensus validity.
#[derive(Clone, Copy, Debug)]
pub struct PrivateSettlementRunOptions {
    /// Existing durable workflow observation and exact-byte retransmission policy.
    ///
    /// Its `observation_timeout` and `poll_interval` also bound the wait for Commit voters whose
    /// State has not yet applied the Register. Only the operation's active Commit collection
    /// repeats; Prepare and the standalone collectors do not. A failed collection is repeated only
    /// when every leg that failed in it fell short of three verified votes only by members that
    /// answered the Commit signer's uniform `400 private_settlement_phase_rejected`: its verified
    /// votes and those members reach three, no failed leg returned a typed admission refusal or any
    /// other error, and no leg worker failed to start or panicked. That answer names no cause, so a
    /// member refusing for good is asked again too. The call waits one `poll_interval` before each
    /// repeat. A repeat reuses every leg already verified and reads every other leg under the
    /// wallet recovery rule (three valid bound replies and one verified Commit QC) before
    /// certifying it. No repeat starts later than `observation_timeout` after the first collection
    /// started, though the last collection can end later; a call repeats at most 64 times; and it
    /// stops once the locally authenticated height, compared without fetching a new proof, leaves
    /// no Finalize inclusion height. A failed local height check ends Commit collection with the
    /// local error and sends no further Commit request. Normal terminal observation still runs.
    /// When a bound ends the wait, the call returns the last collection's selected error, the typed
    /// [`PrivateSettlementPhaseQuorumError`], unless it independently verifies a terminal outcome.
    /// A collection that fails otherwise ends the wait with its own error. Either way the failed
    /// collection journals nothing and sends no Abort, and a later call resumes the Commit round.
    ///
    /// The same `observation_timeout` bounds the wait for a pending independent Prepare audit.
    /// Prepare asks for no vote until three counted members of every pending leg's committee report
    /// the audit threshold (`Audited` or later); a member is counted when it acknowledged this
    /// journal's promotion for the current Prepare round in this process, has not since refused it
    /// with 409 `private_settlement_conflict`, and in the pass acknowledged it or reports a
    /// non-terminal status row. A waiting pass reads the pending legs' status. A leg with fewer
    /// than three counted members is promoted to its whole committee, at most twice in one call; a
    /// leg with three sends one upload per call to each member that is neither bound nor conflicted
    /// in the current round, in the first pass of a resuming call or in the pass that finds every
    /// pending leg at the threshold. In that first pass of a resuming call, a leg with three
    /// counted members but fewer than three of them at the threshold instead challenges once, with
    /// the journaled certificate, each member that is not counted in the pass, a conflicted member
    /// included, with at most one rehydration when the upload fails other than by 409
    /// `private_settlement_conflict` or an admission refusal; a matching acknowledgement restores
    /// that member's binding. Otherwise the pass uploads nothing. Three members of a pending
    /// committee reporting `Aborted` or `Expired` end the call with a
    /// [`PrivateSettlementError::Protocol`] error before any upload or Prepare vote request,
    /// whatever the other legs answer, and the round stays as it was journaled. After the first
    /// Prepare pass returns pending, `observation_timeout` limits when another pass may start.
    /// Between passes the call sleeps, on the operation's workflow clock, for the lesser of
    /// [`Self::prepare_audit_poll_interval`] and the remaining window. A pass already in progress
    /// can finish later. If Prepare is still pending when the call observes expiry, it returns the
    /// round's `RoundPending` error with the round available to resume.
    pub workflow: WorkflowRunOptions,
    /// Interval between the passes of the wait for a pending independent Prepare audit;
    /// `None` uses `workflow.poll_interval`. It paces nothing else.
    pub prepare_audit_poll_interval: Option<std::time::Duration>,
    /// Maximum new finality HTTP reads, including authenticated-prefix catch-up
    /// and any retries of explicit query-capacity refusals.
    /// Zero permits authenticated cached recovery without acquiring another proof.
    pub max_finality_proof_reads: u16,
}
impl Default for PrivateSettlementRunOptions {
    fn default() -> Self {
        Self {
            workflow: WorkflowRunOptions::default(),
            prepare_audit_poll_interval: None,
            max_finality_proof_reads: 64,
        }
    }
}
impl PrivateSettlementRunOptions {
    /// The interval of the Prepare audit wait: [`Self::prepare_audit_poll_interval`] when set,
    /// else `workflow.poll_interval`.
    #[must_use]
    pub fn prepare_audit_interval(&self) -> std::time::Duration {
        self.prepare_audit_poll_interval
            .unwrap_or(self.workflow.poll_interval)
    }
}
/// Verified terminal outcome of the original payment and this coordinator's carrier progress.
#[derive(Debug)]
pub struct PrivateSettlementResult {
    /// Independently authenticated settlement or successful Abort of the original intent.
    pub outcome: VerifiedPrivateSettlementOutcome,
    /// Progress of the selected carrier workflow (the reason-bound child for a local Abort).
    /// Its identity and actual carrier state are retained even on external business completion.
    pub progress: WorkflowProgressV1,
}
/// Read-only recovery, which never signs, certifies, uploads or submits.
#[derive(Debug)]
pub struct PrivateSettlementRecovery {
    /// Existing durable progress of the selected carrier workflow, when one was created.
    pub progress: Option<WorkflowProgressV1>,
    /// Original terminal outcome only after fresh independent finality verification.
    pub outcome: Option<VerifiedPrivateSettlementOutcome>,
}
/// An observation, journal, policy or independently retained request failure.
#[derive(Debug, thiserror::Error)]
pub enum PrivateSettlementError {
    /// The request, checkpoint, account or trusted root was substituted.
    #[error("private settlement binding mismatch")]
    Binding,
    /// Another terminal carrier choice is already durable for this operation.
    #[error("private settlement already selected a conflicting carrier")]
    CarrierConflict,
    /// Existing typed workflow failure, including progress and ambiguous writes.
    #[error(transparent)]
    Workflow(#[from] WorkflowError),
    /// Typed Torii refusal, including policy decisions and exhausted admission retries.
    #[error(transparent)]
    Admission(#[from] PrivateSettlementAdmissionError),
    /// Original phase worker lease is busy or unavailable; no ledger failure is inferred.
    #[error("private settlement original phase custody unavailable")]
    Custody(#[source] crate::workflow::WorkflowStorageError),
    /// Authenticated pending-finality custody refused its original file, bound or publication.
    #[error(transparent)]
    FinalityStorage(#[from] PrivateSettlementFinalityStorageError),
    /// Original certificate/transport error; never written into the journal.
    #[error("private settlement phase or transport unavailable")]
    Protocol(#[source] eyre::Report),
    /// Canonical encoding/decoding failed; original local resource cause retained.
    #[error(transparent)]
    Codec(#[from] norito::Error),
    /// Existing native finality verifier refusal.
    #[error(transparent)]
    Finality(#[from] FinalityReadError),
    /// Exact input/output authentication failed.
    #[error(transparent)]
    Execution(#[from] FinalityError),
    /// Independently verified receipt was not established.
    #[error(transparent)]
    Receipt(#[from] PrivateSettlementReceiptError),
    /// Local proof budget exhausted; every unresolved identity remains retained.
    #[error("private settlement finality read budget exhausted")]
    ReadBudget,
    /// No verified successful business completion was established in this call.
    #[error("private settlement remains unresolved")]
    Unresolved,
    /// Original native worker lifecycle failed; no ledger failure is inferred.
    #[error(transparent)]
    Worker(#[from] NativeWorkerError),
    /// The original local worker admission is already occupied.
    #[error("private settlement local worker capacity unavailable")]
    Capacity,
    /// The original local synchronization owner was poisoned.
    #[error("private settlement synchronization unavailable")]
    Synchronization,
}
impl PrivateSettlementError {
    fn from_protocol(error: eyre::Report) -> Self {
        match error.downcast::<PrivateSettlementAdmissionError>() {
            Ok(refusal) => Self::Admission(refusal),
            Err(error) => Self::Protocol(error),
        }
    }
}

fn failure(error: &PrivateSettlementError) -> StepFailure {
    let code = match error {
        PrivateSettlementError::Admission(refusal) => refusal.workflow_code(),
        PrivateSettlementError::Binding
        | PrivateSettlementError::Receipt(_)
        | PrivateSettlementError::FinalityStorage(PrivateSettlementFinalityStorageError::Binding) => {
            WorkflowErrorCode::BindingMismatch
        }
        PrivateSettlementError::CarrierConflict
        | PrivateSettlementError::FinalityStorage(
            PrivateSettlementFinalityStorageError::Conflict,
        ) => WorkflowErrorCode::JournalConflict,
        _ => WorkflowErrorCode::LocalResourceUnavailable,
    };
    StepFailure::new(code, error.to_string())
}
fn lock<T>(
    value: &Mutex<T>,
) -> std::result::Result<std::sync::MutexGuard<'_, T>, PrivateSettlementError> {
    value
        .lock()
        .map_err(|_| PrivateSettlementError::Synchronization)
}
fn driver_identity() -> DriverIdentityV1 {
    DriverIdentityV1 {
        id: "private_settlement".into(),
        schema_version: 1,
    }
}
fn transcript<T: norito::NoritoSerialize + for<'de> norito::NoritoDeserialize<'de>>(
    journal: &WorkflowJournalV1,
    index: usize,
) -> std::result::Result<T, PrivateSettlementError> {
    let round = journal
        .steps
        .get(index)
        .and_then(|step| step.round.as_ref())
        .ok_or(PrivateSettlementError::Binding)?;
    if round.state != crate::workflow::RoundStateV1::RoundCompleted {
        return Err(PrivateSettlementError::Binding);
    }
    Ok(norito::decode_canonical(
        round
            .transcript
            .as_deref()
            .ok_or(PrivateSettlementError::Binding)?,
    )?)
}

/// Prepared confidential settlement using the existing journal and signing owners.
///
/// Reopen with the same external prepared artifacts and storage. Only bounded public
/// certificates and exact public carriers enter the journal. The authenticated finality
/// owner retains bounded public native checkpoints for the pending walk and its two
/// carrier phases. Restricted proofs, plaintext witnesses, capsules and secret handles
/// remain in the external prepared-artifact owner. Committee
/// methods run on one bounded blocking worker per operation, preserving their existing
/// four-endpoint fanout and transport deadlines. Inside that worker one phase dispatches
/// at most four legs together and joins every started leg before reading a result in leg
/// order, so each round records the transcript a leg-by-leg loop would. A durable request
/// lease excludes phases in reopened operations until the original worker and its
/// thread-local cleanup exit.
/// Cancellation retains that lease and its permit; recovery reads the original state first.
pub struct PrivateSettlementOperation {
    handle: WorkflowHandle,
    aborts: Vec<abort::AbortWorkflow>,
    storage: Arc<dyn WorkflowStorage>,
    action_lease: WorkflowId,
    driver: Arc<SettlementDriver>,
    ledger: Arc<SettlementLedger>,
    // The leg evidence its phase owner keeps; each `run` or `abort` call starts its per-call
    // audit-wait counts afresh.
    evidence: PrivateSettlementLegEvidence,
    call: tokio::sync::Mutex<()>,
}
impl std::fmt::Debug for PrivateSettlementOperation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PrivateSettlementOperation")
            .field("workflow_id", &self.id())
            .finish_non_exhaustive()
    }
}
impl AccountClient {
    /// Open a durable operation over exact caller-retained prepared artifacts and finality custody.
    ///
    /// The verifier must derive from independently authenticated signed genesis or an
    /// independently retained authenticated checkpoint, never trust supplied by Torii.
    /// The operation keeps its own [`PrivateSettlementLegEvidence`] for as long as it lives.
    /// # Errors
    /// Volatile storage, mismatched sponsor/network/root, malformed plan or account binding.
    pub fn private_settlement(
        &self,
        request: PrivateSettlementRequest,
        storage: Arc<dyn WorkflowStorage>,
        finality: Arc<FilePrivateSettlementFinality>,
        verifier: SumeragiFinalityVerifier,
    ) -> std::result::Result<PrivateSettlementOperation, PrivateSettlementError> {
        self.settlement_with_evidence(
            request,
            storage,
            finality,
            verifier,
            &PrivateSettlementLegEvidence::default(),
        )
    }

    /// [`Self::private_settlement`] sharing `evidence` with every other operation opened with it.
    ///
    /// For an owner that opens a new operation over the same live request on each call, as the
    /// one-call wallet does: each such operation reuses the leg certificates that the earlier
    /// ones verified for a round that is still current. Use one `evidence` per request.
    /// # Errors
    /// As [`Self::private_settlement`].
    pub fn settlement_with_evidence(
        &self,
        request: PrivateSettlementRequest,
        storage: Arc<dyn WorkflowStorage>,
        finality: Arc<FilePrivateSettlementFinality>,
        verifier: SumeragiFinalityVerifier,
        evidence: &PrivateSettlementLegEvidence,
    ) -> std::result::Result<PrivateSettlementOperation, PrivateSettlementError> {
        self.settlement_with_clock(
            request,
            storage,
            finality,
            verifier,
            evidence,
            Arc::new(SystemWorkflowClock::new()),
        )
    }

    // `clock` times and paces both the workflow engine and the driver's repeated Commit
    // collection.
    fn settlement_with_clock(
        &self,
        request: PrivateSettlementRequest,
        storage: Arc<dyn WorkflowStorage>,
        finality: Arc<FilePrivateSettlementFinality>,
        verifier: SumeragiFinalityVerifier,
        evidence: &PrivateSettlementLegEvidence,
        clock: Arc<dyn WorkflowClock>,
    ) -> std::result::Result<PrivateSettlementOperation, PrivateSettlementError> {
        if storage.durability() != WorkflowStorageDurability::Durable
            || self.authority() != request.manifest().sponsor()
            || self.network_id() != &request.manifest().network_id
            || verifier.initial_epoch().network_id != request.manifest().network_id
            || verifier.root_scope() != SumeragiRootScope::Global
            || verifier.chain_id() != self.client().chain.as_ref()
        {
            return Err(PrivateSettlementError::Binding);
        }
        let context = Arc::new(AccountWorkflowContext::new(self.clone())?);
        let plan = request.plan();
        let workflow = WorkflowIdentityV1::new(&plan, &context.binding())?.workflow_id()?;
        let finality = finality.bind(workflow, request.0.digest, &verifier)?;
        let worker = Arc::new(tokio::sync::Semaphore::new(1));
        let phases = Arc::new(OnlinePhases::new(
            self.client().clone(),
            request.clone(),
            worker.clone(),
            storage.clone(),
            evidence.clone(),
        ));
        let state = Arc::new(Mutex::new(None));
        let ledger = Arc::new(SettlementLedger::new(
            self.clone(),
            request.clone(),
            state.clone(),
            verifier,
            worker,
            storage.clone(),
            finality,
        ));
        let driver = Arc::new(SettlementDriver {
            account: self.clone(),
            request: request.clone(),
            phases,
            state: state.clone(),
            ledger: ledger.clone(),
            clock: clock.clone(),
            wait: Mutex::new(None),
        });
        let account = Arc::new(SettlementAccount {
            account: context,
            request,
            state,
            ledger: ledger.clone(),
        });
        let engine = WorkflowEngine::new(storage.clone(), account, ledger.clone(), clock);
        Ok(PrivateSettlementOperation {
            aborts: abort::workflows(&engine, &plan)?,
            action_lease: WorkflowId::from_bytes(domain_digest(
                b"iroha:private-settlement:carrier-choice:v1\0",
                &[workflow.as_bytes()],
            )),
            storage,
            handle: engine.workflow(plan)?,
            driver,
            ledger,
            evidence: evidence.clone(),
            call: tokio::sync::Mutex::new(()),
        })
    }
}
impl PrivateSettlementOperation {
    /// Stable identity of this exact request, sponsor and original journal plan.
    #[must_use]
    pub fn id(&self) -> WorkflowId {
        self.handle.id()
    }
    fn load(&self) -> std::result::Result<Option<WorkflowJournalV1>, PrivateSettlementError> {
        let journal = self.handle.journal_snapshot()?;
        if let Some(journal) = &journal {
            self.driver.load(journal)?;
        }
        Ok(journal)
    }
    /// Run or resume and return the independently verified original terminal outcome.
    /// # Errors
    /// Typed journal/resource/observation failure or unresolved outcome; original identities remain.
    pub async fn run(
        &self,
        options: &PrivateSettlementRunOptions,
    ) -> std::result::Result<PrivateSettlementResult, PrivateSettlementError> {
        self.execute(None, options).await
    }

    /// Submit or resume a sponsor-paid Abort with the original availability-complete manifest.
    ///
    /// An ordinary Abort requires verified registration and excludes a live Finalize.
    /// An Expired Abort requires global finality through expiry for a registered bundle,
    /// or strictly past expiry for an unsigned or verifiably rejected Register.
    /// Only successful finalized execution authorizes wallet release.
    /// # Errors
    /// Conflicting choice, unresolved registration or expiry, or workflow failure.
    pub async fn abort(
        &self,
        reason: PrivateSettlementAbortReasonV1,
        options: &PrivateSettlementRunOptions,
    ) -> Result<PrivateSettlementResult, PrivateSettlementError> {
        self.execute(Some(reason), options).await
    }

    async fn execute(
        &self,
        requested: Option<PrivateSettlementAbortReasonV1>,
        options: &PrivateSettlementRunOptions,
    ) -> Result<PrivateSettlementResult, PrivateSettlementError> {
        let _call = self.call.lock().await;
        let _lease = self
            .storage
            .acquire_runner(&self.action_lease)
            .map_err(PrivateSettlementError::Custody)?;
        self.ledger
            .begin_call(usize::from(options.max_finality_proof_reads))?;
        // The Prepare audit wait's per-call upload counts start here.
        self.evidence.begin_call()?;
        *lock(&self.driver.wait)? = Some(options.workflow);
        let active = self.active_abort()?;
        let selected = if let Some(journal) = self.load()? {
            let observed = self.recover_business(&journal, active).await;
            if let Ok(Some(outcome)) = observed {
                return Ok(PrivateSettlementResult {
                    outcome,
                    progress: self.carrier_progress(active, &journal)?,
                });
            }
            if let (Some(active), Some(requested)) = (active, requested)
                && requested != active.reason
                && requested != PrivateSettlementAbortReasonV1::Expired
            {
                return Err(PrivateSettlementError::CarrierConflict);
            }
            observed?;
            self.select_abort(&journal, active, requested).await?
        } else if requested.is_some() || active.is_some() {
            return Err(PrivateSettlementError::Unresolved);
        } else {
            None
        };
        let handle = selected.map_or(&self.handle, |abort| &abort.handle);
        let result = match selected {
            Some(workflow) => {
                handle
                    .run(
                        &abort::AbortDriver {
                            workflow,
                            settlement: &self.driver,
                        },
                        &options.workflow,
                    )
                    .await
            }
            None => {
                // An independent auditor may approve after promotion. Keep the original journal
                // and phase identity while the caller's observation window for the waiting
                // Prepare round is open, timed and paced on the operation's workflow clock. A
                // Commit round does not wait here: the driver repeats a refused Commit
                // collection itself (`SettlementDriver::collect`).
                let clock = &self.driver.clock;
                let timeout = u64::try_from(options.workflow.observation_timeout.as_millis())
                    .unwrap_or(u64::MAX);
                let interval = options.prepare_audit_interval();
                let mut waiting: Option<(u32, u64)> = None;
                loop {
                    let result = handle.run(self.driver.as_ref(), &options.workflow).await;
                    let Some(step) = pending_waiting_round(&result) else {
                        break result;
                    };
                    let began = match waiting {
                        Some((waiting_step, began)) if waiting_step == step => began,
                        _ => {
                            let began = clock.now_unix_ms();
                            waiting = Some((step, began));
                            began
                        }
                    };
                    let remaining =
                        timeout.saturating_sub(clock.now_unix_ms().saturating_sub(began));
                    if remaining == 0 {
                        break result;
                    }
                    clock
                        .sleep(interval.min(std::time::Duration::from_millis(remaining)))
                        .await;
                    if clock.now_unix_ms().saturating_sub(began) >= timeout {
                        break result;
                    }
                }
            }
        };
        let original_error = self.ledger.take_error()?;
        let journal = self.load()?;
        let recovered = if let Some(journal) = &journal {
            self.recover_business(journal, selected).await
        } else {
            Ok(None)
        };
        if let Ok(Some(outcome)) = recovered {
            return Ok(PrivateSettlementResult {
                outcome,
                progress: self.carrier_progress(
                    selected,
                    journal.as_ref().ok_or(PrivateSettlementError::Binding)?,
                )?,
            });
        }
        if let Some(error) = original_error {
            return Err(error);
        }
        recovered?;
        result?;
        Err(PrivateSettlementError::Unresolved)
    }

    /// Observe without starting a phase, signing or dispatching. A call on this handle
    /// waits for the current action. A competing handle holding the action lease returns Busy.
    /// # Errors
    /// Exact original observation/storage failure; no failure authorizes another identity.
    pub async fn recover(
        &self,
        options: &PrivateSettlementRunOptions,
    ) -> std::result::Result<PrivateSettlementRecovery, PrivateSettlementError> {
        let _call = self.call.lock().await;
        self.ledger
            .begin_call(usize::from(options.max_finality_proof_reads))?;
        if self.handle.journal_snapshot()?.is_none() {
            return Ok(PrivateSettlementRecovery {
                progress: None,
                outcome: None,
            });
        }
        let _lease = self
            .storage
            .acquire_runner(&self.action_lease)
            .map_err(PrivateSettlementError::Custody)?;
        let original = self.load()?.ok_or(PrivateSettlementError::Binding)?;
        let active = self.active_abort()?;
        if let Some(outcome) = self.recover_business(&original, active).await? {
            return Ok(PrivateSettlementRecovery {
                progress: Some(self.carrier_progress(active, &original)?),
                outcome: Some(outcome),
            });
        }
        let handle = if let Some(abort) = active {
            self.driver.aborting(abort.reason)?;
            &abort.handle
        } else {
            &self.handle
        };
        let result = handle
            .recover(Some(self.driver.as_ref()), &options.workflow)
            .await;
        let original_error = self.ledger.take_error()?;
        let journal = self.load()?.ok_or(PrivateSettlementError::Binding)?;
        let recovered = self.recover_business(&journal, active).await;
        if let Ok(Some(outcome)) = recovered {
            return Ok(PrivateSettlementRecovery {
                progress: Some(self.carrier_progress(active, &journal)?),
                outcome: Some(outcome),
            });
        }
        if let Some(error) = original_error {
            return Err(error);
        }
        recovered?;
        Ok(PrivateSettlementRecovery {
            progress: Some(result?),
            outcome: None,
        })
    }
}

enum PublicContext {
    Available {
        manifest: AtomicPrivateSettlementV1,
        abort: Option<PrivateSettlementAbortReasonV1>,
    },
    Prepared {
        barrier: PrivateSettlementPrepareBarrierV1,
        phase: usize,
        abort: Option<PrivateSettlementAbortReasonV1>,
    },
}
impl PublicContext {
    fn prepared(barrier: PrivateSettlementPrepareBarrierV1, phase: usize) -> Self {
        Self::Prepared {
            barrier,
            phase,
            abort: None,
        }
    }
    fn manifest(&self) -> &AtomicPrivateSettlementV1 {
        match self {
            Self::Available { manifest, .. } => manifest,
            Self::Prepared { barrier, .. } => &barrier.manifest,
        }
    }
    fn barrier(&self) -> Result<&PrivateSettlementPrepareBarrierV1, PrivateSettlementError> {
        match self {
            Self::Prepared { barrier, .. } => Ok(barrier),
            Self::Available { .. } => Err(PrivateSettlementError::Binding),
        }
    }
    fn phase(&self) -> usize {
        match self {
            Self::Prepared { phase, .. } => *phase,
            Self::Available { abort: Some(_), .. } => ABORT,
            Self::Available { abort: None, .. } => PREPARE,
        }
    }
}
struct SettlementDriver {
    account: AccountClient,
    request: PrivateSettlementRequest,
    phases: Arc<dyn SettlementPhases>,
    state: Arc<Mutex<Option<PublicContext>>>,
    ledger: Arc<SettlementLedger>,
    // The engine's clock: times and paces the repeated Commit collection.
    clock: Arc<dyn WorkflowClock>,
    // The current `run` or `abort` call's workflow options; `None` before the first.
    wait: Mutex<Option<WorkflowRunOptions>>,
}
impl SettlementDriver {
    fn load(&self, journal: &WorkflowJournalV1) -> std::result::Result<(), PrivateSettlementError> {
        if journal.plan() != self.request.plan() {
            return Err(PrivateSettlementError::Binding);
        }
        self.phases.forget_settled(journal)?;
        // Rebuilding the barrier already validates the availability transcript.
        // Publish the complete recovered context once, after all checks succeed.
        if journal.steps[AVAILABILITY].is_done() && !journal.steps[PREPARE].is_done() {
            let manifest = self.request.manifest_with(&transcript::<
                Vec<PrivateSettlementSidecarAvailabilityV1>,
            >(journal, AVAILABILITY)?)?;
            *lock(&self.state)? = Some(PublicContext::Available {
                manifest,
                abort: None,
            });
        }
        if journal.steps[PREPARE].is_done() {
            let barrier = self.request.barrier(journal)?;
            if journal.steps[COMMIT].is_done() {
                build_private_settlement_commit_bundle_v1(
                    &barrier,
                    &transcript::<Vec<PrivateSettlementPhaseCertificateV1>>(journal, COMMIT)?,
                )
                .map_err(PrivateSettlementError::Protocol)?;
            }
            let phase = journal
                .steps
                .iter()
                .position(|step| !step.is_done())
                .unwrap_or(FINALIZE);
            *lock(&self.state)? = Some(PublicContext::prepared(barrier, phase));
        }
        Ok(())
    }
    async fn phase(
        &self,
        context: RoundContext<'_>,
        read_only: bool,
    ) -> std::result::Result<RoundReport, StepFailure> {
        self.load(context.journal)
            .map_err(|error| self.ledger.remember_error(error))?;
        if context.step_index as usize == COMMIT {
            self.ledger
                .verify_registration(context.journal)
                .await
                .map_err(|error| self.ledger.remember_error(error))?;
        }
        let transcript = self
            .collect(context.step_index as usize, context.journal, read_only)
            .await
            .map_err(|error| self.ledger.remember_error(error))?;
        let status = RoundStatusReport {
            round_id: context.round_id,
            context_digest: self.request.0.digest,
            participants: Vec::new(),
        };
        Ok(match transcript {
            Some(transcript) => RoundReport::Completed {
                status,
                transcript,
                custody_handles: Vec::new(),
            },
            None => RoundReport::Waiting(status),
        })
    }
    // Run one round phase once, except that a failed Commit collection that started a round or
    // continues a waiting one is repeated while the collection is repeatable
    // (`PhaseRun::repeatable`: every leg that failed fell short of three verified votes only by
    // members that answered the uniform phase rejection, and every leg worker started and
    // returned). Before each repeat it waits one `poll_interval` of the call's options, and it
    // waits only while fewer than `MAX_COMMIT_COLLECTION_REPEATS` repeats have run and one more
    // `poll_interval` fits in `observation_timeout` measured from the first collection's start.
    // After the wait it compares the locally authenticated height with the Finalize inclusion
    // height, fetching no new proof: a closed window ends the wait, and a failed check ends Commit
    // collection with the local error and sends no further Commit request (the caller's normal
    // terminal observation still runs). Immediately before a repeat starts it checks that
    // `observation_timeout` has not passed, so no repeat starts later; the last collection can
    // still end later. Each repeat reuses every leg already verified and kept in this round and
    // reads every other leg under the wallet recovery rule before certifying it
    // (`PhasePass::Repeat`). Otherwise the last collection's result is returned unchanged: for a
    // refused shortfall, the typed phase quorum error that the leg fan-out selected. Nothing is
    // journaled for a failed collection, and no Abort is sent.
    async fn collect(
        &self,
        step: usize,
        journal: &WorkflowJournalV1,
        read_only: bool,
    ) -> std::result::Result<Option<Vec<u8>>, PrivateSettlementError> {
        let options = if step == COMMIT && !read_only {
            *lock(&self.wait)?
        } else {
            None
        };
        let pass = if read_only {
            PhasePass::Probe
        } else {
            PhasePass::Active
        };
        let started = self.clock.now_unix_ms();
        let mut collection = self.phases.run(step, journal.clone(), pass).await;
        let Some(options) = options else {
            return collection.result;
        };
        let timeout = u64::try_from(options.observation_timeout.as_millis()).unwrap_or(u64::MAX);
        let interval = u64::try_from(options.poll_interval.as_millis()).unwrap_or(u64::MAX);
        let mut repeats = 0;
        while repeatable(&collection)
            && repeats < MAX_COMMIT_COLLECTION_REPEATS
            && self
                .clock
                .now_unix_ms()
                .saturating_sub(started)
                .saturating_add(interval)
                <= timeout
        {
            self.clock.sleep(options.poll_interval).await;
            // Sampled after the wait. As for Register, a local failure is returned as it is.
            if self
                .ledger
                .inclusion_window_closed(FINALIZE_INCLUSION_HEIGHTS)
                .await?
            {
                break;
            }
            // Last, so that neither a late timer nor a slow height check starts a repeat past
            // the budget.
            if self.clock.now_unix_ms().saturating_sub(started) > timeout {
                break;
            }
            repeats += 1;
            collection = self
                .phases
                .run(step, journal.clone(), PhasePass::Repeat)
                .await;
        }
        collection.result
    }
}

// A failed collection that the driver may repeat.
fn repeatable(collection: &PhaseRun) -> bool {
    collection.repeatable && collection.result.is_err()
}

impl WorkflowDriver for SettlementDriver {
    fn supports_round_continuation(&self) -> bool {
        true
    }
    fn identity(&self) -> DriverIdentityV1 {
        driver_identity()
    }
    fn start_round<'a>(
        &'a self,
        context: RoundContext<'a>,
    ) -> WorkflowFuture<'a, std::result::Result<RoundReport, StepFailure>> {
        Box::pin(self.phase(context, false))
    }
    fn recover_round<'a>(
        &'a self,
        context: RoundContext<'a>,
    ) -> WorkflowFuture<'a, std::result::Result<RoundRecovery, StepFailure>> {
        Box::pin(async move { Ok(RoundRecovery::Found(self.phase(context, true).await?)) })
    }
    fn continue_round<'a>(
        &'a self,
        context: RoundContext<'a>,
        _observed: RoundStatusReport,
    ) -> WorkflowFuture<'a, std::result::Result<RoundReport, StepFailure>> {
        Box::pin(self.phase(context, false))
    }
    fn build_transaction<'a>(
        &'a self,
        context: StepContext<'a>,
    ) -> WorkflowFuture<'a, std::result::Result<BuiltStepPayload, StepFailure>> {
        Box::pin(async move {
            self.load(context.journal)
                .map_err(|error| failure(&error))?;
            let barrier = self
                .request
                .barrier(context.journal)
                .map_err(|error| failure(&error))?;
            let instruction: InstructionBox = match context.step_index as usize {
                REGISTER => {
                    // Admission refuses Register once fewer than two inclusion heights remain.
                    // An identity created then stays unresolved, so create none: the
                    // never-registered Expired close-out remains available.
                    if self
                        .ledger
                        .inclusion_window_closed(REGISTER_INCLUSION_HEIGHTS)
                        .await
                        .map_err(|error| failure(&error))?
                    {
                        return Err(failure(&PrivateSettlementError::Unresolved));
                    }
                    match &self.request.0.account_batch {
                        Some(batch) => RegisterAtomicPrivateSettlementPrepareV1::for_accounts(
                            barrier.clone(),
                            batch.clone(),
                        )
                        .map_err(|_| failure(&PrivateSettlementError::Binding))?,
                        None => RegisterAtomicPrivateSettlementPrepareV1::new(barrier.clone()),
                    }
                    .into()
                }
                FINALIZE => {
                    self.ledger
                        .verify_registration(context.journal)
                        .await
                        .map_err(|error| failure(&error))?;
                    let commits = transcript::<Vec<PrivateSettlementPhaseCertificateV1>>(
                        context.journal,
                        COMMIT,
                    )
                    .map_err(|error| failure(&error))?;
                    let bundle = build_private_settlement_commit_bundle_v1(&barrier, &commits)
                        .map_err(|error| failure(&PrivateSettlementError::Protocol(error)))?;
                    match &self.request.0.account_batch {
                        Some(batch) => {
                            FinalizeAtomicPrivateSettlementV1::for_accounts(bundle, batch.clone())
                                .map_err(|_| failure(&PrivateSettlementError::Binding))?
                        }
                        None => FinalizeAtomicPrivateSettlementV1::new(bundle),
                    }
                    .into()
                }
                _ => return Err(failure(&PrivateSettlementError::Binding)),
            };
            self.build_payload(instruction)
        })
    }
}

impl SettlementDriver {
    fn build_payload(&self, instruction: InstructionBox) -> Result<BuiltStepPayload, StepFailure> {
        let payload = self
            .account
            .prepare_transaction(AccountTransactionDraft::new(
                [instruction],
                self.request.manifest().public_fee_intent.clone(),
                Metadata::default(),
            ))
            .map_err(|error| super::super::workflow_ledger::signing_failure(&error))?;
        check_payload(
            &self.request,
            lock(&self.state).map_err(|error| failure(&error))?.as_ref(),
            &payload,
            true,
        )
        .map_err(|error| failure(&error))?;
        let unsigned_payload =
            norito::encode_canonical(&payload).map_err(|e| failure(&e.into()))?;
        Ok(BuiltStepPayload {
            intent_digest: self.request.0.digest,
            unsigned_payload,
        })
    }
}

/// The step of a round left waiting that the caller's observation window may ask again.
///
/// Only the Prepare round (pending independent audit) waits. A Commit collection that falls
/// short on refused votes is repeated by the driver (`SettlementDriver::collect`), never left
/// waiting; every other step and every other error returns to the caller at once.
fn pending_waiting_round<T>(result: &std::result::Result<T, WorkflowError>) -> Option<u32> {
    let Err(error) = result else {
        return None;
    };
    let step = error.step_index?;
    (error.code == WorkflowErrorCode::RoundPending
        && usize::try_from(step).is_ok_and(|index| index == PREPARE))
    .then_some(step)
}

fn check_payload(
    request: &PrivateSettlementRequest,
    context: Option<&PublicContext>,
    payload: &TransactionPayload,
    signing: bool,
) -> std::result::Result<usize, PrivateSettlementError> {
    let context = context.ok_or(PrivateSettlementError::Binding)?;
    verified::check_carrier_context(payload, context.manifest())?;
    let Executable::Instructions(instructions) = payload.instructions() else {
        return Err(PrivateSettlementError::Binding);
    };
    let [instruction] = instructions.as_ref() else {
        return Err(PrivateSettlementError::Binding);
    };
    let phase = if let Some(register) = instruction
        .as_any()
        .downcast_ref::<RegisterAtomicPrivateSettlementPrepareV1>()
    {
        validate_prepare_barrier_v1(&register.barrier).map_err(PrivateSettlementError::Protocol)?;
        if !register.barrier.quorum_equivalent_to(context.barrier()?)
            || register.account_batch != request.0.account_batch
            || register.account_authorization().is_err()
        {
            return Err(PrivateSettlementError::Binding);
        }
        REGISTER
    } else if let Some(finalize) = instruction
        .as_any()
        .downcast_ref::<FinalizeAtomicPrivateSettlementV1>()
    {
        let commits = finalize
            .commit_bundle
            .legs
            .iter()
            .map(|leg| leg.commit.clone())
            .collect::<Vec<_>>();
        let expected = build_private_settlement_commit_bundle_v1(context.barrier()?, &commits)
            .map_err(PrivateSettlementError::Protocol)?;
        // Exact checkpoint bytes are used for newly authorized effects. Original successful
        // recovery separately permits valid quorum-equivalent Prepare certificates.
        if finalize.commit_bundle != expected
            || finalize.account_batch != request.0.account_batch
            || finalize.account_authorization().is_err()
        {
            return Err(PrivateSettlementError::Binding);
        }
        FINALIZE
    } else if let Some(abort) = instruction
        .as_any()
        .downcast_ref::<AbortAtomicPrivateSettlementV1>()
    {
        let selected = match context {
            PublicContext::Available { abort, .. } | PublicContext::Prepared { abort, .. } => {
                *abort
            }
        };
        if &abort.manifest != context.manifest() || (signing && selected != Some(abort.reason)) {
            return Err(PrivateSettlementError::Binding);
        }
        ABORT
    } else {
        return Err(PrivateSettlementError::Binding);
    };
    if signing && context.phase() != phase {
        return Err(PrivateSettlementError::Binding);
    }
    if norito::encode_canonical(instruction)?.len() as u64 > request.carrier_limit(phase) {
        return Err(PrivateSettlementError::Binding);
    }
    Ok(phase)
}
struct SettlementAccount {
    account: Arc<dyn WorkflowAccount>,
    request: PrivateSettlementRequest,
    state: Arc<Mutex<Option<PublicContext>>>,
    ledger: Arc<SettlementLedger>,
}
impl WorkflowAccount for SettlementAccount {
    fn binding(&self) -> WorkflowBindingV1 {
        self.account.binding()
    }
    fn sign<'a>(
        &'a self,
        bytes: &'a [u8],
    ) -> WorkflowFuture<'a, std::result::Result<SignedStepTransaction, StepFailure>> {
        Box::pin(async move {
            let payload = super::super::workflow_ledger::decode_unsigned(bytes)?;
            let phase = check_payload(
                &self.request,
                lock(&self.state).map_err(|error| failure(&error))?.as_ref(),
                &payload,
                true,
            )
            .map_err(|error| failure(&error))?;
            // A Register built while the window was open stays journaled as ReadyToSign
            // and may be resumed here after the wallet authenticated a later height. The
            // build-time rule is applied again before the signer creates an identity.
            if phase == REGISTER
                && self
                    .ledger
                    .inclusion_window_closed(REGISTER_INCLUSION_HEIGHTS)
                    .await
                    .map_err(|error| failure(&error))?
            {
                return Err(failure(&PrivateSettlementError::Unresolved));
            }
            let signed = self.account.sign(bytes).await?;
            let transaction =
                super::super::workflow_ledger::decode_signed(&signed.signed_transaction)?;
            if transaction.payload() != &payload
                || !carrier_within_admission_limit_v1(
                    &transaction,
                    signed.signed_transaction.len(),
                    self.request.carrier_limit(phase),
                )
                || self.identify(&signed.signed_transaction)? != signed.identity
            {
                return Err(failure(&PrivateSettlementError::Binding));
            }
            Ok(signed)
        })
    }
    fn identify(&self, bytes: &[u8]) -> std::result::Result<TransactionIdentityV1, StepFailure> {
        let transaction = super::super::workflow_ledger::decode_signed(bytes)?;
        // Journal decoding recomputes identity before certificate checkpoints have
        // been loaded. It grants no authority to sign or dispatch: those boundaries
        // independently require the fully verified exact request and current phase.
        verified::check_carrier_context(transaction.payload(), self.request.manifest())
            .map_err(|error| failure(&error.into()))?;
        // Before the phase is known only the caller's allowance applies; signing and
        // dispatch apply the phase's own admission limit.
        if bytes.len() as u64 > self.request.0.max_carrier_bytes {
            return Err(failure(&PrivateSettlementError::Binding));
        }
        transaction
            .verify_signature()
            .map_err(|_| failure(&PrivateSettlementError::Binding))?;
        Ok(identity(&transaction))
    }
}
fn identity(transaction: &SignedTransaction) -> TransactionIdentityV1 {
    TransactionIdentityV1 {
        signed_transaction_hash: *Hash::from(transaction.hash()).as_ref(),
        entrypoint_hash: *Hash::from(transaction.hash_as_entrypoint()).as_ref(),
    }
}

#[cfg(test)]
mod tests;
