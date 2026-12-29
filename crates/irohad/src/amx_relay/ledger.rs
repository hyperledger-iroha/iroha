//! Destination proof verification of an exact relay carrier, including rejected execution.

use std::{
    num::NonZeroU64,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use eyre::{Result, eyre};
use iroha::{
    client::{AccountClient, Client},
    workflow::{
        CommittedOutcome, DispatchOutcome, SignedStepTransaction, StepFailure,
        TransactionIdentityV1, WorkflowAccount, WorkflowBindingV1, WorkflowErrorCode,
        WorkflowFuture, WorkflowLedger,
    },
};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    block::{SignedBlock, consensus::SumeragiRootScope},
    isi::InstructionBox,
    query::CommittedTransaction,
    sumeragi_amx::{AmxDebitApprovalV1, VerifiedAmxDebitApprovalV1},
    sumeragi_finality::{SumeragiFinalityProof, SumeragiFinalityVerifier, VerifiedSumeragiBlock},
    transaction::{
        Executable, FeePaymentIntent, SignedTransaction, TransactionEntrypoint, TransactionPayload,
    },
};

use super::pending_custody::{
    LoadedProgress, PendingCustody, PendingKey, PendingKind, PendingObservationLease, Progress,
    Slot,
};
#[cfg(test)]
use iroha_version::codec::DecodeVersioned as _;

/// A prior pending classification can only reopen that exact group. Ordinary
/// fresh admission and the authenticated boundary pass may reserve a new one.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Observation {
    Admit,
    Reopen,
}

// Status selects a locator only. Its success/rejection/expiry text is never an outcome.
#[derive(Clone, Copy)]
enum Location {
    Absent,
    Observed(Option<u64>),
}
// The target is only a saved locator. The inspected prefix belongs to this exact
// signed input and starts at genesis, independently of other pending carriers.
enum CarrierSelection {
    Pending { inspected: u64, target: u64 },
    Terminal(CommittedOutcome),
}

/// Created only from the account's authenticated wire for this source. The
/// unsigned SDK/status expiration and queue residence limit are irrelevant.
#[derive(Clone, Copy)]
pub(super) struct SignedLifetime {
    identity: TransactionIdentityV1,
    expires_at_ms: u64,
}

impl SignedLifetime {
    pub(super) fn deadline(self, identity: TransactionIdentityV1) -> Option<u64> {
        (identity == self.identity).then_some(self.expires_at_ms)
    }
}

// Admission accepts equality. The next block must be strictly later than its
// certified parent. No status, wall clock or uncertified payload supplies time.
fn certified_expiry(
    inspected: u64,
    certified_time_ms: u64,
    expires_at_ms: u64,
    included: bool,
) -> bool {
    inspected >= 2
        && !included
        && if cfg!(all(test, sumeragi_daemon_mutation = "DAMX111")) {
            certified_time_ms >= expires_at_ms
        } else {
            certified_time_ms > expires_at_ms
        }
}

/// Recheck the terminal block of a locally attested contiguous negative walk.
/// A standalone proof without that walk cannot establish historical absence.
pub(super) fn verified_expiry(
    tip: &VerifiedSumeragiBlock,
    identity: TransactionIdentityV1,
    expires_at_ms: u64,
) -> Result<bool, norito::Error> {
    let Ok(ms) = u64::try_from(tip.block().header().creation_time().as_millis()) else {
        return Ok(false);
    };
    if identity.signed_transaction_hash != identity.entrypoint_hash || ms < expires_at_ms {
        return Ok(false);
    }
    let included = RelayLedger::carrier_index(tip.block(), &identity)?.is_some();
    Ok(certified_expiry(tip.height(), ms, expires_at_ms, included))
}

// A negative scan selects work only. Neither a miss nor a status hint
// acknowledges delivery, replaces a signed carrier or enables dispatch.
enum HandoffVisit {
    Workflow,
    Inspect(u64),
    Extend(u64),
}

fn handoff_visit(inspected: u64, captured: u64, reported: Result<u64>) -> Result<HandoffVisit> {
    if inspected < captured {
        // The old hint can name a successor that will never exist until we
        // deliver. Resume ordinary checks only at the exact verified prefix.
        return Ok(
            if !cfg!(all(test, sumeragi_daemon_mutation = "DAMX107"))
                && reported.is_ok_and(|tip| tip == inspected)
            {
                HandoffVisit::Workflow
            } else {
                HandoffVisit::Inspect(captured)
            },
        );
    }
    let tip = reported?;
    Ok(if tip <= captured {
        HandoffVisit::Workflow
    } else if cfg!(all(test, sumeragi_daemon_mutation = "DAMX108")) {
        HandoffVisit::Inspect(tip)
    } else {
        HandoffVisit::Extend(tip)
    })
}

enum ProofInput {
    Response(Box<iroha::client::SumeragiFinalityProofResponse>),
    #[cfg(test)]
    Fixture(Box<SumeragiFinalityProof>),
}
impl ProofInput {
    fn decode_checked(self) -> Result<SumeragiFinalityProof> {
        match self {
            Self::Response(response) => response.decode_checked(),
            #[cfg(test)]
            Self::Fixture(proof) => Ok(*proof),
        }
    }

    // Both durable walks and read-only predecessor confirmation must check the
    // exact requested height, authenticated prefix and successful native execution.
    fn verify_step(
        self,
        candidate: &mut SumeragiFinalityVerifier,
        height: u64,
        network: &NetworkId,
        handoff: Option<Hash>,
    ) -> Result<(SumeragiFinalityProof, VerifiedSumeragiBlock, bool)> {
        let proof = self.decode_checked()?;
        if proof.height() != height {
            return Err(eyre!("AMX destination proof differs from requested height"));
        }
        let block = candidate.verify(&proof)?;
        let found = handoff
            .map(|effect| successful_handoff(&block, network, effect))
            .transpose()?
            .unwrap_or(false);
        candidate.retain_recent_decisions(3);
        Ok((proof, block, found))
    }
}

trait Source: Send + Sync {
    fn locate(&self, hash: HashOf<SignedTransaction>) -> WorkflowFuture<'_, Result<Location>>;
    fn proof(&self, height: NonZeroU64) -> WorkflowFuture<'_, Result<ProofInput>>;
    // Untrusted scan bound only: successful effects require independently verified blocks.
    fn applied_height(&self) -> WorkflowFuture<'_, Result<u64>>;
    fn approval<'a>(
        &'a self,
        _approval: &'a AmxDebitApprovalV1,
        _relay: &'a AccountId,
        _schema: Hash,
        _block: &'a VerifiedSumeragiBlock,
    ) -> WorkflowFuture<'a, Result<VerifiedAmxDebitApprovalV1>> {
        Box::pin(async { Err(eyre!("exact AMX debit approval proof is unavailable")) })
    }
}
struct OnlineSource {
    client: Arc<Client>,
    scope: SumeragiRootScope,
}
impl Source for OnlineSource {
    fn approval<'a>(
        &'a self,
        approval: &'a AmxDebitApprovalV1,
        relay: &'a AccountId,
        schema: Hash,
        block: &'a VerifiedSumeragiBlock,
    ) -> WorkflowFuture<'a, Result<VerifiedAmxDebitApprovalV1>> {
        Box::pin(async move {
            self.client
                .get_amx_debit_approval_state_async(
                    approval,
                    relay,
                    iroha_core::state::State::native_world_schemas_for_anchor_v1(schema)
                        .map_err(eyre::Report::msg)?
                        .as_slice(),
                    block,
                )
                .await
        })
    }
    fn applied_height(&self) -> WorkflowFuture<'_, Result<u64>> {
        // A destination may withhold diagnostic telemetry. The header only
        // bounds the scan, and each effect still needs its original proof.
        Box::pin(async move { Ok(self.client.status().latest_ledger_height().await?) })
    }
    fn locate(&self, hash: HashOf<SignedTransaction>) -> WorkflowFuture<'_, Result<Location>> {
        Box::pin(async move {
            let response = match self.scope {
                SumeragiRootScope::Global => {
                    self.client
                        .fetch_transaction_status_response_global(hash)
                        .await?
                }
                SumeragiRootScope::Dataspace { .. } => {
                    self.client
                        .fetch_transaction_status_response_local(hash)
                        .await?
                }
            };
            Ok(response.map_or(Location::Absent, |response| {
                Location::Observed(response.status.block_height)
            }))
        })
    }
    fn proof(&self, height: NonZeroU64) -> WorkflowFuture<'_, Result<ProofInput>> {
        Box::pin(async move {
            self.client
                .read_sumeragi_finality_proof_response_async(height, self.scope)
                .await
                .map(|response| ProofInput::Response(Box::new(response)))
        })
    }
}

#[derive(Clone)]
pub(super) struct RelayLedger {
    source: Arc<dyn Source>,
    dispatch: Arc<dyn WorkflowLedger>,
    original: SumeragiFinalityVerifier,
    custody: Arc<PendingCustody>,
    network: NetworkId,
    authority: AccountId,
    fee_payment: FeePaymentIntent,
    instruction: Arc<Mutex<Option<Hash>>>,
    approval: Arc<Mutex<Option<AmxDebitApprovalV1>>>,
    source_plan: Arc<Mutex<Option<[u8; 32]>>>,
    handoff: Arc<Mutex<Option<(PendingKey, bool)>>>,
    max_reads: usize,
    reads: Arc<AtomicUsize>,
    #[cfg(test)]
    test_lease: Arc<Mutex<Option<PendingObservationLease>>>,
}
// Cold restart can find the sole handoff group occupied by a later, still
// unsigned reservation. The earlier effect must be reauthenticated without
// competing for that group. One route retains one prefix, never a block or proof.
#[derive(Default)]
pub(super) struct HistoricalHandoff(Option<Box<HistoricalPrefix>>);

struct HistoricalPrefix {
    key: PendingKey,
    through: u64,
    verifier: SumeragiFinalityVerifier,
}

impl HistoricalHandoff {
    // Only a scheduling answer. Never installs an observation in the ledger,
    // signs, transmits, acknowledges a carrier or publishes a checkpoint.
    pub(super) async fn applied(
        &mut self,
        ledger: &RelayLedger,
        source_plan: [u8; 32],
        expected: &InstructionBox,
    ) -> Result<bool> {
        if cfg!(all(test, sumeragi_daemon_mutation = "DAMX102")) {
            return Ok(false);
        }
        let instruction = instruction_digest(expected)?;
        let effect = handoff_effect(expected)?
            .ok_or_else(|| eyre!("AMX historical observation requires a boundary"))?;
        let key = PendingKey {
            source_plan,
            instruction,
            kind: PendingKind::Handoff(effect),
        };
        let lease = ledger
            .custody
            .acquire_observation(source_plan, instruction, Some(effect))?;
        // Recheck after admission refusal and lock acquisition. If another owner
        // admitted this original, its durable workflow is again the only reader.
        if ledger.has_pending(source_plan, instruction, Some(effect))? {
            self.0 = None;
            return Ok(false);
        }
        if self.0.as_ref().is_none_or(|walk| {
            walk.key != key
                || walk.verifier.instance() != ledger.original.instance()
                || walk.verifier.root_scope() != ledger.original.root_scope()
                || walk.verifier.chain_id() != ledger.original.chain_id()
        }) {
            self.0 = Some(Box::new(HistoricalPrefix {
                key,
                through: 0,
                verifier: ledger.original.clone().into_genesis_verifier(),
            }));
        }
        let walk = self
            .0
            .as_mut()
            .ok_or_else(|| eyre!("historical handoff prefix unavailable"))?;
        let inspected = walk.verifier.authenticated_height().unwrap_or(0);
        if inspected >= walk.through {
            // A remote tip is only a finite upper bound. Absence grants nothing.
            walk.through = inspected.max(ledger.source.applied_height().await?);
        }
        for _ in 0..ledger.max_reads {
            let walk = self
                .0
                .as_ref()
                .ok_or_else(|| eyre!("historical handoff prefix unavailable"))?;
            let next = walk
                .verifier
                .authenticated_height()
                .unwrap_or(0)
                .checked_add(1)
                .and_then(NonZeroU64::new)
                .ok_or_else(|| eyre!("historical handoff height overflow"))?;
            if next.get() > walk.through {
                return Ok(false);
            }
            let response = ledger.source.proof(next).await?;
            let (permit, custody) = ledger.custody.native_custody()?;
            if custody.source_plan != source_plan
                || custody.instruction != instruction
                || custody.handoff_effect != Some(effect)
            {
                return Err(eyre!("historical handoff observation changed"));
            }
            let network = ledger.network;
            let mut walk = self
                .0
                .take()
                .ok_or_else(|| eyre!("historical handoff prefix unavailable"))?;
            // Move the only verifier into the existing bounded worker. Its original
            // native lease survives cancellation. Never reuse a partially checked step.
            let (verified, _guard) = Box::pin(iroha::client::run_native_worker(
                permit,
                custody,
                move || {
                    let (_, _, found) = response.verify_step(
                        &mut walk.verifier,
                        next.get(),
                        &network,
                        (next.get() >= 2).then_some(effect),
                    )?;
                    Ok::<_, eyre::Report>((walk, found))
                },
            ))
            .await?;
            let (walk, found) = verified?;
            ledger.custody.check_observation(&lease)?;
            if found {
                return Ok(true);
            }
            self.0 = Some(walk);
        }
        Ok(false)
    }
}

fn locked<T>(owner: &Mutex<T>) -> Result<std::sync::MutexGuard<'_, T>> {
    owner
        .lock()
        .map_err(|_| eyre!("AMX destination verifier owner poisoned"))
}
// Classify the original typed source, never its display string. These are
// operational failures at an evidence gate, not authoritative monetary outcomes.
#[expect(
    clippy::needless_pass_by_value,
    reason = "Used point-free as a `map_err` adapter, which passes each error by value."
)]
fn approval_evidence_failure(error: eyre::Report) -> StepFailure {
    use iroha_data_model::sumeragi::finality::NativeFinalityDecodeError;
    use iroha_torii_shared::amx_approval_read::{
        AmxApprovalReadFailureV1, AmxApprovalReadReasonV1,
    };
    let http_code = |status| match status {
        401 | 403 => WorkflowErrorCode::AuthorizationDenied,
        404 | 405 | 501 => WorkflowErrorCode::UnsupportedOperation,
        _ => WorkflowErrorCode::EvidenceUnavailable,
    };
    let decode_code = |source: &norito::core::DecodeAttemptError| match source.kind() {
        norito::core::DecodeAttemptErrorKind::Invalid => WorkflowErrorCode::NonCanonicalEncoding,
        norito::core::DecodeAttemptErrorKind::Allocator
        | norito::core::DecodeAttemptErrorKind::EnclosingLimit => {
            WorkflowErrorCode::LocalResourceUnavailable
        }
    };
    let native_decode_code = |error: &NativeFinalityDecodeError| match error {
        NativeFinalityDecodeError::Resource(source) => decode_code(source),
        NativeFinalityDecodeError::Invalid(_) | NativeFinalityDecodeError::Malformed(_) => {
            WorkflowErrorCode::ProofInvalid
        }
    };
    let finality_read_code = |failure: &iroha_data_model::sumeragi_finality::FinalityReadError| {
        use iroha_data_model::sumeragi_finality::{FinalityReadError, GenesisReadError};
        match failure {
            FinalityReadError::Invalid(_)
            | FinalityReadError::Genesis(
                GenesisReadError::Invalid(_)
                | GenesisReadError::MessageUnencoded(
                    iroha_data_model::transaction::signed::EncodeRefusal::NoCanonicalEncoding,
                ),
            ) => WorkflowErrorCode::ProofInvalid,
            FinalityReadError::DecodeResource(source) => decode_code(source),
            FinalityReadError::ScratchLimit(_) | FinalityReadError::Allocator(_) => {
                WorkflowErrorCode::LocalResourceUnavailable
            }
            // This build lacks the key parser or verifier the genesis signer needs, or this
            // node could not encode a signed genesis message (a local allocation or encode-work
            // refusal). That is not a verdict on the genesis: a fully built node with the memory
            // authenticates the same bytes, so the relay keeps custody and reports a local
            // refusal, never an invalid proof.
            FinalityReadError::Genesis(
                GenesisReadError::CryptoImplementationUnavailable(_)
                | GenesisReadError::MessageUnencoded(_),
            ) => WorkflowErrorCode::LocalResourceUnavailable,
            FinalityReadError::Genesis(GenesisReadError::Json(source)) => {
                // This JSON bound does not retain a classified
                // original decoder attempt. Do not guess capacity from its label.
                if source.is_decode_resource_limit() {
                    WorkflowErrorCode::EvidenceUnavailable
                } else {
                    WorkflowErrorCode::ProofInvalid
                }
            }
        }
    };
    let code = if error
        .downcast_ref::<iroha::client::NativeWorkerError>()
        .is_some()
    {
        WorkflowErrorCode::LocalResourceUnavailable
    } else if let Some(failure) = error.downcast_ref::<super::pending_custody::CustodyError>() {
        use super::pending_custody::CustodyError;
        match failure {
            CustodyError::Binding => WorkflowErrorCode::BindingMismatch,
            CustodyError::Capacity | CustodyError::Io(_) => {
                WorkflowErrorCode::LocalResourceUnavailable
            }
            CustodyError::Busy | CustodyError::Conflict => WorkflowErrorCode::JournalConflict,
            CustodyError::Signing(_) => WorkflowErrorCode::AuthorizationDenied,
            CustodyError::Codec(source) if source.is_decode_resource_limit() => {
                // A raw codec limit retains no classified decoder attempt. It proves neither
                // malformed custody nor an authenticated local-capacity refusal.
                WorkflowErrorCode::EvidenceUnavailable
            }
            CustodyError::Codec(_) => WorkflowErrorCode::NonCanonicalEncoding,
            CustodyError::Finality(source) => finality_read_code(source),
            CustodyError::Execution(_) => WorkflowErrorCode::ProofInvalid,
        }
    } else if let Some(failure) = error.downcast_ref::<AmxApprovalReadFailureV1>() {
        if failure.is_valid() {
            match failure.reason {
                AmxApprovalReadReasonV1::Capacity => WorkflowErrorCode::LocalResourceUnavailable,
                AmxApprovalReadReasonV1::CutChanged => WorkflowErrorCode::EvidenceUnavailable,
            }
        } else {
            WorkflowErrorCode::ProofInvalid
        }
    } else if let Some(failure) = error.downcast_ref::<iroha::Error>() {
        match failure {
            iroha::Error::Api { error, .. } => http_code(error.status()),
            iroha::Error::Http { status, .. } => http_code(*status),
            iroha::Error::RequestSigning { .. } | iroha::Error::TransactionSigning(_) => {
                WorkflowErrorCode::AuthorizationDenied
            }
            iroha::Error::Context(_) | iroha::Error::ResponseBinding { .. } => {
                WorkflowErrorCode::BindingMismatch
            }
            iroha::Error::InvalidRequest { .. } => WorkflowErrorCode::InvalidInput,
            iroha::Error::Decode { .. } => WorkflowErrorCode::ProofInvalid,
            iroha::Error::ResponseTooLarge { .. } => WorkflowErrorCode::ResourceLimitExceeded,
            iroha::Error::CanonicalDecode(failure) => decode_code(&failure.source),
            iroha::Error::NativeFinalityDecode(failure) => native_decode_code(&failure.source),
            _ => WorkflowErrorCode::EvidenceUnavailable,
        }
    } else if let Some(failure) = error.downcast_ref::<NativeFinalityDecodeError>() {
        native_decode_code(failure)
    } else if let Some(failure) =
        error.downcast_ref::<iroha_data_model::sumeragi_finality::FinalityReadError>()
    {
        finality_read_code(failure)
    } else if error
        .downcast_ref::<iroha_data_model::sumeragi_finality::FinalityError>()
        .is_some()
    {
        WorkflowErrorCode::ProofInvalid
    } else {
        WorkflowErrorCode::EvidenceUnavailable
    };
    StepFailure::new(code, error.to_string())
}

// Preserve local writer refusal before the workflow classifies a bad binding.
fn carrier_payload_error(error: eyre::Report) -> StepFailure {
    use iroha_data_model::transaction::signed::EncodeRefusal;
    let code = if error
        .downcast_ref::<norito::Error>()
        .is_some_and(|source| EncodeRefusal::classify(source).is_local())
    {
        WorkflowErrorCode::LocalResourceUnavailable
    } else {
        WorkflowErrorCode::BindingMismatch
    };
    StepFailure::new(code, error.to_string())
}

impl RelayLedger {
    #[expect(
        clippy::too_many_arguments,
        reason = "The relay receives its client, account, dispatch, verifier, scope, fee intent, read budget and custody explicitly."
    )]
    pub(super) fn new(
        client: Arc<Client>,
        account: &AccountClient,
        dispatch: Arc<dyn WorkflowLedger>,
        verifier: SumeragiFinalityVerifier,
        scope: SumeragiRootScope,
        fee_payment: FeePaymentIntent,
        max_reads: usize,
        custody: Arc<PendingCustody>,
    ) -> Self {
        Self {
            network: verifier.initial_epoch().network_id,
            authority: account.authority().clone(),
            fee_payment,
            instruction: Arc::new(Mutex::new(None)),
            approval: Arc::new(Mutex::new(None)),
            source_plan: Arc::new(Mutex::new(None)),
            handoff: Arc::new(Mutex::new(None)),
            source: Arc::new(OnlineSource { client, scope }),
            dispatch,
            original: verifier.into_genesis_verifier(),
            custody,
            max_reads,
            reads: Arc::new(AtomicUsize::new(max_reads)),
            #[cfg(test)]
            test_lease: Arc::new(Mutex::new(None)),
        }
    }
    pub(super) fn begin_observation(
        &self,
        source_plan: [u8; 32],
        instruction: Hash,
        approval: Option<AmxDebitApprovalV1>,
        handoff_effect: Option<Hash>,
        observation: Observation,
    ) -> Result<PendingObservationLease> {
        let lease = self
            .custody
            .acquire_observation(source_plan, instruction, handoff_effect)?;
        // A different owner can retire this exact group after discovery and
        // before the lease is acquired. Do not turn stale presence into fresh
        // admission. Keep repair of interrupted handoff pairs under the lease.
        if observation == Observation::Reopen
            && !self.has_pending(source_plan, instruction, handoff_effect)?
        {
            return Err(super::pending_custody::CustodyError::Conflict.into());
        }
        let carrier = PendingKey {
            source_plan,
            instruction,
            kind: handoff_effect.map_or(PendingKind::Carrier, PendingKind::HandoffCarrier),
        };
        let handoff = handoff_effect.map(|effect| PendingKey {
            source_plan,
            instruction,
            kind: PendingKind::Handoff(effect),
        });
        let mut group = vec![carrier];
        group.extend(handoff.clone());
        self.custody.reserve_group(&group)?;
        *locked(&self.source_plan)? = Some(source_plan);
        *locked(&self.instruction)? = Some(instruction);
        *locked(&self.approval)? = approval;
        *locked(&self.handoff)? = handoff.map(|key| (key, false));
        self.reads.store(self.max_reads, Ordering::Relaxed);
        Ok(lease)
    }

    // Native proof work shares one bounded route worker. Only this already admitted
    // observation's original native lock is passed outside the closure, so cancellation
    // cannot release it while a worker or its thread-local destructors remain alive.
    async fn native<T: Send + 'static>(
        &self,
        work: impl FnOnce(Self) -> T + Send + 'static,
    ) -> Result<T> {
        let (permit, custody) = self.custody.native_custody()?;
        self.check_observation(
            &custody,
            custody.source_plan,
            custody.instruction,
            custody.handoff_effect,
        )?;
        let ledger = self.clone();
        // The worker future owns the native custody; keep it on the heap so every
        // caller's future carries a pointer instead of the custody state.
        let (output, _custody) = Box::pin(iroha::client::run_native_worker(
            permit,
            custody,
            move || work(ledger),
        ))
        .await?;
        Ok(output)
    }

    async fn load_native(
        &self,
        slot: Slot,
    ) -> Result<Option<Box<super::pending_custody::LoadedProgress>>> {
        Ok(self
            .native(move |ledger| ledger.custody.load(&slot).map(|saved| saved.map(Box::new)))
            .await??)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "One native step receives its slot, expected digest, progress, candidate verifier, proof, height and handoff explicitly."
    )]
    async fn advance_native(
        &self,
        slot: Slot,
        expected: Option<[u8; 32]>,
        progress: Progress,
        mut candidate: SumeragiFinalityVerifier,
        response: ProofInput,
        height: u64,
        handoff: Option<Hash>,
    ) -> Result<(
        SumeragiFinalityVerifier,
        VerifiedSumeragiBlock,
        [u8; 32],
        bool,
    )> {
        self.native(move |ledger| {
            let (proof, block, found) =
                response.verify_step(&mut candidate, height, &ledger.network, handoff)?;
            // Inspect every original input before advancing the exact cursor,
            // including at a locator's target. An inflated hint must not walk
            // past either the first inclusion or a conclusive negative prefix.
            let (progress, found) = match progress {
                Progress::Carrier {
                    identity,
                    target_height,
                } if height >= 2 => {
                    if Self::carrier_index(block.block(), &identity)?.is_some() {
                        if height < target_height
                            && !cfg!(all(test, sumeragi_daemon_mutation = "HC868"))
                        {
                            (
                                Progress::Carrier {
                                    identity,
                                    target_height: height,
                                },
                                true,
                            )
                        } else {
                            (progress, found)
                        }
                    } else if let Some(expires_at_ms) = ledger.custody.carrier_deadline(identity)?
                        && let Ok(ms) =
                            u64::try_from(block.block().header().creation_time().as_millis())
                        && certified_expiry(block.height(), ms, expires_at_ms, false)
                    {
                        (
                            Progress::ExpiredCarrier {
                                identity,
                                expires_at_ms,
                            },
                            true,
                        )
                    } else {
                        (progress, found)
                    }
                }
                _ => (progress, found),
            };
            let digest = ledger.custody.compare_and_publish(
                &slot,
                expected.as_ref(),
                progress,
                &candidate,
                &proof,
            )?;
            Ok((candidate, block, digest, found))
        })
        .await?
    }

    /// Signed local presence selects pending scheduling only, never execution or signing.
    pub(super) fn has_pending(
        &self,
        source_plan: [u8; 32],
        instruction: Hash,
        handoff_effect: Option<Hash>,
    ) -> Result<bool> {
        let carrier = PendingKey {
            source_plan,
            instruction,
            kind: handoff_effect.map_or(PendingKind::Carrier, PendingKind::HandoffCarrier),
        };
        let carrier_present = self.custody.contains(&Slot::Pending(carrier))?;
        let handoff_present = if let Some(effect) = handoff_effect {
            self.custody.contains(&Slot::Pending(PendingKey {
                source_plan,
                instruction,
                kind: PendingKind::Handoff(effect),
            }))?
        } else {
            false
        };
        Ok(carrier_present || handoff_present)
    }

    /// Require the original native lease and the exact independently selected route visit.
    pub(super) fn check_observation(
        &self,
        lease: &PendingObservationLease,
        source_plan: [u8; 32],
        instruction: Hash,
        handoff_effect: Option<Hash>,
    ) -> Result<()> {
        self.custody.check_observation(lease)?;
        let actual_handoff = locked(&self.handoff)?
            .as_ref()
            .map(|(key, _)| match key.kind {
                PendingKind::Handoff(effect) => Ok(effect),
                _ => Err(eyre!("AMX observation has a foreign handoff kind")),
            })
            .transpose()?;
        if lease.source_plan != source_plan
            || lease.instruction != instruction
            || lease.handoff_effect != handoff_effect
            || *locked(&self.source_plan)? != Some(source_plan)
            || *locked(&self.instruction)? != Some(instruction)
            || actual_handoff != handoff_effect
        {
            return Err(eyre!("AMX observation differs from its original custody"));
        }
        Ok(())
    }

    #[cfg(test)]
    fn with_test_observation(self) -> Self {
        let instruction = *self.instruction.lock().unwrap();
        let approval = self.approval.lock().unwrap().clone();
        if let Some(instruction) = instruction {
            self.begin_test_observation(instruction, approval).unwrap();
        }
        self
    }

    #[cfg(test)]
    fn begin_test_observation(
        &self,
        instruction: Hash,
        approval: Option<AmxDebitApprovalV1>,
    ) -> Result<()> {
        self.begin_test_bound_observation(*instruction.as_ref(), instruction, approval, None)
    }

    #[cfg(test)]
    fn begin_test_handoff(&self, expected: &InstructionBox) -> Result<()> {
        let instruction = instruction_digest(expected)?;
        self.begin_test_bound_observation(
            *instruction.as_ref(),
            instruction,
            None,
            handoff_effect(expected)?,
        )
    }

    #[cfg(test)]
    fn begin_test_bound_observation(
        &self,
        source_plan: [u8; 32],
        instruction: Hash,
        approval: Option<AmxDebitApprovalV1>,
        handoff: Option<Hash>,
    ) -> Result<()> {
        *self.test_lease.lock().unwrap() = None;
        let lease = self.begin_observation(
            source_plan,
            instruction,
            approval,
            handoff,
            Observation::Admit,
        )?;
        *self.test_lease.lock().unwrap() = Some(lease);
        Ok(())
    }
    fn carrier_key(&self) -> Result<PendingKey> {
        let kind = match locked(&self.handoff)?.as_ref() {
            Some((
                PendingKey {
                    kind: PendingKind::Handoff(effect),
                    ..
                },
                _,
            )) => PendingKind::HandoffCarrier(*effect),
            Some(_) => return Err(eyre!("AMX observation has a foreign handoff kind")),
            None => PendingKind::Carrier,
        };
        Ok(PendingKey {
            source_plan: locked(&self.source_plan)?
                .ok_or_else(|| eyre!("AMX observation is not admitted"))?,
            instruction: locked(&self.instruction)?
                .ok_or_else(|| eyre!("AMX original instruction unavailable"))?,
            kind,
        })
    }

    /// Only the authority barrier can advance on independent success. The original
    /// workflow and its fee identity remain pending until their own verified outcome.
    pub(super) fn handoff_applied(
        &self,
        lease: &PendingObservationLease,
        result: &Result<()>,
    ) -> bool {
        lease.handoff_effect.is_some()
            && self
                .check_observation(
                    lease,
                    lease.source_plan,
                    lease.instruction,
                    lease.handoff_effect,
                )
                .is_ok()
            && (result.is_ok()
                || (!cfg!(all(test, sumeragi_daemon_mutation = "DAMX106"))
                    && locked(&self.handoff)
                        .is_ok_and(|state| matches!(state.as_ref(), Some((_, true))))))
    }

    async fn extend_handoff(
        &self,
        slot: Slot,
        mut saved: Box<LoadedProgress>,
        inspected_height: u64,
        next_tip: u64,
    ) -> Result<Box<LoadedProgress>> {
        // Freeze the new finite window before giving the exact
        // carrier a turn. Even with one proof per visit, restart
        // or a failed carrier read leaves the next turn to the
        // effect walk. Both walks share the original budget.
        let (extended, carrier) = self
            .native(move |ledger| {
                let carrier = ledger
                    .custody
                    .load(&Slot::Pending(ledger.carrier_key()?))?
                    .ok_or_else(|| eyre!("AMX admitted carrier is missing"))?;
                let identity = match carrier.progress {
                    Progress::Reserved | Progress::ExpiredCarrier { .. } => {
                        return Ok((saved, None));
                    }
                    Progress::SignedCarrier { identity } | Progress::Carrier { identity, .. } => {
                        identity
                    }
                    _ => return Err(eyre!("AMX saved carrier kind differs")),
                };
                drop(carrier);
                saved.digest = ledger.custody.compare_and_publish(
                    &slot,
                    Some(&saved.digest),
                    Progress::Handoff {
                        inspected_height,
                        captured_tip: next_tip,
                    },
                    saved
                        .verifier
                        .as_ref()
                        .ok_or_else(|| eyre!("AMX handoff prefix is missing"))?,
                    saved
                        .proof
                        .as_ref()
                        .ok_or_else(|| eyre!("AMX handoff proof is missing"))?,
                )?;
                Ok::<_, eyre::Report>((saved, Some(identity)))
            })
            .await??;
        if let Some(identity) = carrier {
            // Read-only. Only the workflow owner may act on this outcome.
            Box::pin(self.outcome(&identity)).await?;
        }
        Ok(extended)
    }

    /// Recover this original effect through its own contiguous inspected prefix.
    pub(super) async fn recover_handoff(&self, expected: &InstructionBox) -> Result<bool> {
        if cfg!(all(test, sumeragi_daemon_mutation = "HC331")) {
            return Ok(false);
        }
        let effect = handoff_effect(expected)?
            .ok_or_else(|| eyre!("original boundary intent has no handoff"))?;
        let key = locked(&self.handoff)?
            .as_ref()
            .map(|(key, _)| key.clone())
            .ok_or_else(|| eyre!("AMX handoff group was not admitted before observation"))?;
        if key.kind != PendingKind::Handoff(effect) {
            return Err(eyre!("AMX handoff differs from admitted source"));
        }
        let slot = Slot::Pending(key.clone());
        let load_slot = slot.clone();
        let (mut saved, recovered) = self
            .native(move |ledger| {
                let saved = ledger
                    .custody
                    .load(&load_slot)?
                    .ok_or_else(|| eyre!("AMX admitted handoff is missing"))?;
                let recovered = saved
                    .tip
                    .as_ref()
                    .map(|tip| successful_handoff(tip, &ledger.network, effect))
                    .transpose()?
                    .unwrap_or(false);
                Ok::<_, eyre::Report>((Box::new(saved), recovered))
            })
            .await??;
        let captured_tip = match saved.progress {
            Progress::Reserved => self.source.applied_height().await?,
            Progress::Handoff {
                inspected_height,
                captured_tip,
            } => {
                if recovered {
                    *locked(&self.handoff)? = Some((key, true));
                    return Ok(true);
                }
                let reported = self.source.applied_height().await;
                match handoff_visit(inspected_height, captured_tip, reported)? {
                    HandoffVisit::Workflow => return Ok(false),
                    HandoffVisit::Inspect(tip) => tip,
                    HandoffVisit::Extend(tip) => {
                        saved = self
                            .extend_handoff(slot.clone(), saved, inspected_height, tip)
                            .await?;
                        tip
                    }
                }
            }
            _ => return Err(eyre!("AMX saved handoff kind differs")),
        };
        if captured_tip < 2 {
            return Ok(false);
        }
        let mut digest = saved.digest;
        let mut verifier = saved.verifier.unwrap_or_else(|| self.original.clone());
        drop(saved.proof);
        drop(saved.tip);
        loop {
            let next = verifier
                .authenticated_height()
                .unwrap_or(0)
                .checked_add(1)
                .ok_or_else(|| eyre!("AMX handoff height overflow"))?;
            if next > captured_tip {
                return Ok(false);
            }
            let response = self.proof(next).await?;
            let (candidate, _, published, found) = self
                .advance_native(
                    slot.clone(),
                    Some(digest),
                    Progress::Handoff {
                        inspected_height: next,
                        captured_tip,
                    },
                    verifier,
                    response,
                    next,
                    (next >= 2).then_some(effect),
                )
                .await?;
            digest = published;
            verifier = candidate;
            if found {
                *locked(&self.handoff)? = Some((key, true));
                return Ok(true);
            }
        }
    }

    /// Called only at the original durable route boundary, while its outer lease remains held.
    /// Business handoff success alone never retires this relayer's unknown exact carrier.
    pub(super) async fn finish_observation(&self, lease: &PendingObservationLease) -> Result<()> {
        let lease = lease.clone();
        self.native(move |ledger| ledger.finish_observation_native(&lease))
            .await?
    }

    fn finish_observation_native(&self, lease: &PendingObservationLease) -> Result<()> {
        self.check_observation(
            lease,
            lease.source_plan,
            lease.instruction,
            lease.handoff_effect,
        )?;
        let key = self.carrier_key()?;
        if key.source_plan != lease.source_plan || key.instruction != lease.instruction {
            return Err(eyre!(
                "AMX completion differs from its original observation lease"
            ));
        }
        let saved = self
            .custody
            .load(&Slot::Pending(key.clone()))?
            .ok_or_else(|| eyre!("AMX admitted carrier custody is missing"))?;
        let carrier_block = match &saved.progress {
            Progress::Reserved | Progress::ExpiredCarrier { .. } => None,
            Progress::Carrier {
                identity,
                target_height,
            } => {
                let tip = saved
                    .tip
                    .as_ref()
                    .ok_or_else(|| eyre!("AMX exact carrier still unresolved"))?;
                if tip.height() != *target_height {
                    return Err(eyre!("AMX exact carrier prefix is unfinished"));
                }
                self.carrier_evidence(tip, identity)?;
                Some(tip)
            }
            _ => return Err(eyre!("AMX exact signed carrier still unresolved")),
        };
        let handoff = locked(&self.handoff)?.clone();
        let handoff_saved = if let Some((handoff, _)) = handoff {
            let PendingKind::Handoff(effect) = handoff.kind else {
                return Err(eyre!("AMX handoff kind changed"));
            };
            let saved_handoff = self
                .custody
                .load(&Slot::Pending(handoff.clone()))?
                .ok_or_else(|| eyre!("AMX handoff custody missing"))?;
            let found = saved_handoff
                .tip
                .as_ref()
                .map(|tip| successful_handoff(tip, &self.network, effect))
                .transpose()?
                .unwrap_or(false)
                || carrier_block
                    .map(|tip| successful_handoff(tip, &self.network, effect))
                    .transpose()?
                    .unwrap_or(false);
            if !found {
                return Err(eyre!("AMX handoff effect still unresolved"));
            }
            Some((handoff, saved_handoff.digest))
        } else {
            None
        };
        self.custody
            .retire_after_durable_route_result(&key, &saved.digest)?;
        if let Some((key, digest)) = handoff_saved {
            self.custody
                .retire_after_durable_route_result(&key, &digest)?;
        }
        self.custody.check_observation(lease)?;
        Ok(())
    }

    // Journal labels and checksums are not authorization. Inspect the actual payload
    // against the independently reconstructed source before signing or dispatching.
    fn check_payload(&self, payload: &TransactionPayload) -> Result<()> {
        let expected = locked(&self.instruction)?
            .ok_or_else(|| eyre!("AMX carrier requires a freshly authenticated source intent"))?;
        let Executable::Instructions(instructions) = payload.instructions() else {
            return Err(eyre!("AMX carrier is not the exact native instruction"));
        };
        let [instruction] = instructions.as_ref() else {
            return Err(eyre!(
                "AMX carrier must contain exactly the original relay instruction"
            ));
        };
        if payload.network_id() != Some(&self.network)
            || payload.authority() != &self.authority
            || instruction_digest(instruction)? != expected
            || !payload.metadata.is_empty()
            || payload.attachments.is_some()
        {
            return Err(eyre!(
                "AMX carrier differs from authenticated source, route authority or fee intent"
            ));
        }
        Ok(())
    }
    fn check_authorized_payload(&self, payload: &TransactionPayload) -> Result<()> {
        self.check_payload(payload)?;
        if payload.fee_payment_intent() != &self.fee_payment {
            return Err(eyre!(
                "AMX carrier fee intent differs from current explicit route authorization"
            ));
        }
        Ok(())
    }
    async fn authorize_debit(&self, payload: &TransactionPayload) -> Result<(), StepFailure> {
        use iroha_data_model::isi::sumeragi_amx::PrepareAmxV1;
        self.check_authorized_payload(payload).map_err(|error| {
            StepFailure::new(WorkflowErrorCode::BindingMismatch, error.to_string())
        })?;
        let key = self.carrier_key().map_err(approval_evidence_failure)?;
        if !self
            .custody
            .contains(&Slot::Pending(key))
            .map_err(|error| approval_evidence_failure(error.into()))?
        {
            return Err(StepFailure::new(
                WorkflowErrorCode::LocalResourceUnavailable,
                "AMX original admission is missing",
            ));
        }
        let Executable::Instructions(instructions) = payload.instructions() else {
            unreachable!("checked native payload")
        };
        if instructions[0]
            .as_any()
            .downcast_ref::<PrepareAmxV1>()
            .is_none()
        {
            return Ok(());
        }
        let approval = locked(&self.approval)
            .map_err(approval_evidence_failure)?
            .clone()
            .ok_or_else(|| {
                StepFailure::new(
                    WorkflowErrorCode::BindingMismatch,
                    "native AMX Prepare has no independently selected debit approval",
                )
            })?;
        // Status is only a locator. Once this route has authenticated a later cut, a
        // stale/Byzantine status reply cannot roll consent verification back to an old
        // grant. A fresh process still establishes a historical fact, not proof that
        // no later revoke exists; native execution always rechecks current permission.
        let height = self
            .source
            .applied_height()
            .await
            .map_err(approval_evidence_failure)?;
        let block = self
            .verified_block(height)
            .await
            .map_err(approval_evidence_failure)?;
        let schema = iroha_core::state::State::native_world_schema_hash_v1()
            .map_err(|error| StepFailure::new(WorkflowErrorCode::BindingMismatch, error))?;
        let verified = self
            .source
            .approval(&approval, &self.authority, schema, &block)
            .await
            .map_err(approval_evidence_failure)?;
        if verified.approval() != &approval
            || verified.relay() != &self.authority
            || verified.height() != block.height()
        {
            return Err(StepFailure::new(
                WorkflowErrorCode::BindingMismatch,
                "native AMX debit approval proof differs from its original intent and relay",
            ));
        }
        Ok(())
    }
    // Called only by the original runner before invoking the signer. A refused
    // Prepare owns its durable unsigned payload but has no finality walk yet.
    // Return just its unused slot, under the native observation lease and CAS,
    // so even a one-slot destination can admit an earlier transfer's Settle.
    fn defer_unsigned_prepare_native(&self) -> Result<()> {
        if locked(&self.approval)?.is_none() {
            return Ok(());
        }
        let key = self.carrier_key()?;
        let saved = self
            .custody
            .load(&Slot::Pending(key.clone()))?
            .ok_or_else(|| eyre!("AMX original Prepare reservation is missing"))?;
        if key.can_defer_unsigned_prepare(&saved.progress) {
            self.custody
                .retire_after_durable_route_result(&key, &saved.digest)?;
        }
        Ok(())
    }

    fn check_signed(
        &self,
        bytes: &[u8],
        identity: &TransactionIdentityV1,
    ) -> Result<SignedTransaction, StepFailure> {
        let (transaction, actual) =
            iroha::client::verified_account_transaction(bytes, &self.network, &self.authority)?;
        self.check_authorized_payload(transaction.payload())
            .map_err(carrier_payload_error)?;
        if TransactionIdentityV1::from(actual) != *identity
            || identity.signed_transaction_hash != identity.entrypoint_hash
        {
            return Err(StepFailure::new(
                WorkflowErrorCode::BindingMismatch,
                "AMX signed bytes differ from journal transaction identity",
            ));
        }
        Ok(transaction)
    }
    async fn proof(&self, height: u64) -> Result<ProofInput> {
        self.reads.try_update(Ordering::Relaxed, Ordering::Relaxed, |remaining| remaining.checked_sub(1))
            .map_err(|_| eyre!("AMX destination proof-read budget exhausted; retained verifier remains resumable"))?;
        self.source
            .proof(NonZeroU64::new(height).ok_or_else(|| eyre!("zero AMX destination locator"))?)
            .await
    }
    /// The live approval cursor is independent of all replayed carrier/handoff walks.
    async fn verified_block(&self, height: u64) -> Result<VerifiedSumeragiBlock> {
        if height < 2 {
            return Err(eyre!("AMX approval must select a non-genesis block"));
        }
        let saved = self.load_native(Slot::LiveApproval).await?;
        let mut digest = saved.as_ref().map(|saved| saved.digest);
        let target = height.max(saved.as_ref().and_then(|saved| saved.tip.as_ref()).map_or(
            0,
            iroha_data_model::sumeragi_finality::VerifiedSumeragiBlock::height,
        ));
        if let Some(tip) = saved.as_ref().and_then(|saved| saved.tip.as_ref())
            && tip.height() == target
        {
            return Ok(tip.clone());
        }
        let mut verifier = saved
            .and_then(|saved| saved.verifier)
            .unwrap_or_else(|| self.original.clone());
        loop {
            let next = verifier
                .authenticated_height()
                .unwrap_or(0)
                .checked_add(1)
                .ok_or_else(|| eyre!("AMX approval height overflow"))?;
            let response = self.proof(next).await?;
            let (candidate, block, published, _) = self
                .advance_native(
                    Slot::LiveApproval,
                    digest,
                    Progress::LiveApproval,
                    verifier,
                    response,
                    next,
                    None,
                )
                .await?;
            digest = Some(published);
            verifier = candidate;
            if next == target {
                return Ok(block);
            }
        }
    }

    async fn select_carrier_identity(
        &self,
        identity: &TransactionIdentityV1,
    ) -> Result<CarrierSelection> {
        let identity = *identity;
        self.native(move |ledger| ledger.select_carrier_identity_native(&identity))
            .await?
    }

    fn select_carrier_identity_native(
        &self,
        identity: &TransactionIdentityV1,
    ) -> Result<CarrierSelection> {
        // External transaction V1 uses the same intent hash in both domains.
        if identity.signed_transaction_hash != identity.entrypoint_hash {
            return Err(eyre!("AMX carrier identity differs from its entrypoint"));
        }
        let key = self.carrier_key()?;
        let saved = self
            .custody
            .load(&Slot::Pending(key.clone()))?
            .ok_or_else(|| eyre!("AMX carrier was not admitted before signing"))?;
        match &saved.progress {
            Progress::Reserved => {
                self.custody
                    .bind_signed_identity(&key, &saved.digest, *identity)?;
            }
            Progress::SignedCarrier { identity: original } if original == identity => (),
            Progress::ExpiredCarrier {
                identity: original, ..
            } if original == identity => {
                return Ok(CarrierSelection::Terminal(CommittedOutcome::Expired));
            }
            Progress::ExpiredCarrier { .. } => {
                self.custody
                    .rebind_after_durable_expiry(&key, &saved.digest, *identity)?;
            }
            Progress::Carrier {
                identity: original,
                target_height,
            } if original == identity => {
                // Publication of the last native checkpoint can precede the workflow's
                // durable outcome. Recover that exact execution before an untrusted
                // locator can rewind it or prompt another dispatch. A completed walk to
                // a wrong height is still eligible for a corrected locator.
                let tip = saved
                    .tip
                    .as_ref()
                    .ok_or_else(|| eyre!("AMX original carrier prefix is missing"))?;
                if !cfg!(all(test, sumeragi_daemon_mutation = "HC867"))
                    && tip.height() == *target_height
                    && Self::carrier_index(tip.block(), identity)?.is_some()
                {
                    return self
                        .verified_outcome(tip, identity)
                        .map(CarrierSelection::Terminal);
                }
                // A handoff may have lent this walk a read before the workflow
                // reopened the original wire. Seal the already inspected cut
                // without another proof read, locator or successor transaction.
                if let Some(expires_at_ms) = self.custody.carrier_deadline(*identity)?
                    && verified_expiry(tip, *identity, expires_at_ms)?
                {
                    self.custody.compare_and_publish(
                        &Slot::Pending(key),
                        Some(&saved.digest),
                        Progress::ExpiredCarrier {
                            identity: *identity,
                            expires_at_ms,
                        },
                        saved
                            .verifier
                            .as_ref()
                            .ok_or_else(|| eyre!("missing carrier prefix"))?,
                        saved
                            .proof
                            .as_ref()
                            .ok_or_else(|| eyre!("missing carrier proof"))?,
                    )?;
                    return Ok(CarrierSelection::Terminal(CommittedOutcome::Expired));
                }
                return Ok(CarrierSelection::Pending {
                    inspected: tip.height(),
                    target: *target_height,
                });
            }
            Progress::Carrier {
                identity: original,
                target_height,
            } => {
                let tip = saved
                    .tip
                    .as_ref()
                    .ok_or_else(|| eyre!("AMX original carrier remains unresolved"))?;
                if tip.height() != *target_height {
                    return Err(eyre!("AMX original carrier prefix is unfinished"));
                }
                let evidence = self.carrier_evidence(tip, original)?;
                self.custody.rebind_after_durable_rejected_attempt(
                    &key,
                    &saved.digest,
                    *identity,
                    &evidence,
                )?;
            }
            _ => return Err(eyre!("AMX unknown signed identity cannot be replaced")),
        }
        Ok(CarrierSelection::Pending {
            inspected: 0,
            target: 0,
        })
    }

    /// A decoded journal reset cannot mint another identity while original signed
    /// custody remains unresolved. Existing bytes still use dispatch/recovery directly.
    async fn authorize_new_identity(&self) -> Result<(), StepFailure> {
        self.native(move |ledger| ledger.authorize_new_identity_native())
            .await
            .map_err(approval_evidence_failure)?
    }

    fn authorize_new_identity_native(&self) -> Result<(), StepFailure> {
        let key = self.carrier_key().map_err(approval_evidence_failure)?;
        let saved = self
            .custody
            .load(&Slot::Pending(key))
            .map_err(|error| approval_evidence_failure(error.into()))?
            .ok_or_else(|| {
                StepFailure::new(
                    WorkflowErrorCode::LocalResourceUnavailable,
                    "AMX original admission is missing",
                )
            })?;
        if matches!(
            saved.progress,
            Progress::Reserved | Progress::ExpiredCarrier { .. }
        ) {
            return Ok(());
        }
        if let Progress::Carrier {
            identity,
            target_height,
        } = saved.progress
            && let Some(tip) = saved.tip
            && tip.height() == target_height
        {
            let evidence = self
                .carrier_evidence(&tip, &identity)
                .map_err(approval_evidence_failure)?;
            if !evidence.result().is_ok() {
                // Only the engine's explicit next ordinal invokes signing after this
                // native gate; current source, fee, consent and retry caps still apply.
                return Ok(());
            }
        }
        Err(StepFailure::new(
            WorkflowErrorCode::EvidenceUnavailable,
            "AMX original identity lacks certified rejection or expiry; recover or retransmit its exact bytes",
        ))
    }

    async fn carrier_block(
        &self,
        identity: &TransactionIdentityV1,
        height: u64,
    ) -> Result<VerifiedSumeragiBlock> {
        if height < 2 {
            return Err(eyre!("AMX carrier must select a non-genesis block"));
        }
        let slot = Slot::Pending(self.carrier_key()?);
        let saved = self
            .load_native(slot.clone())
            .await?
            .ok_or_else(|| eyre!("AMX carrier custody is missing"))?;
        if !matches!(saved.progress,
            Progress::SignedCarrier { identity: original } | Progress::Carrier { identity: original, .. }
                if original == *identity)
        {
            return Err(eyre!("AMX walk differs from its selected carrier"));
        }
        let mut digest = saved.digest;
        let progress = Progress::Carrier {
            identity: *identity,
            target_height: height,
        };
        if saved.tip.as_ref().is_some_and(|tip| tip.height() == height) {
            return self
                .native(move |ledger| {
                    if saved.progress != progress {
                        ledger.custody.compare_and_publish(
                            &slot,
                            Some(&digest),
                            progress,
                            saved
                                .verifier
                                .as_ref()
                                .ok_or_else(|| eyre!("AMX missing native prefix"))?,
                            saved
                                .proof
                                .as_ref()
                                .ok_or_else(|| eyre!("AMX missing native tip"))?,
                        )?;
                    }
                    saved.tip.ok_or_else(|| eyre!("AMX missing native tip"))
                })
                .await?;
        }
        let mut verifier = saved
            .verifier
            .filter(|verifier| {
                verifier
                    .authenticated_height()
                    .is_none_or(|tip| tip < height)
            })
            .unwrap_or_else(|| self.original.clone());
        loop {
            let next = verifier
                .authenticated_height()
                .unwrap_or(0)
                .checked_add(1)
                .ok_or_else(|| eyre!("AMX carrier height overflow"))?;
            let response = self.proof(next).await?;
            let (candidate, block, published, found) = self
                .advance_native(
                    slot.clone(),
                    Some(digest),
                    progress,
                    verifier,
                    response,
                    next,
                    None,
                )
                .await?;
            digest = published;
            verifier = candidate;
            if found || next == height {
                return Ok(block);
            }
        }
    }

    fn carrier_index(
        block: &SignedBlock,
        identity: &TransactionIdentityV1,
    ) -> Result<Option<usize>, norito::Error> {
        for (index, entry) in block.network_entrypoints().enumerate() {
            let transaction = match entry {
                TransactionEntrypoint::External(tx) => tx,
                // A nested signed replay alias prevents a negative proof. Only
                // a verified external input can prove this relay's execution.
                TransactionEntrypoint::SealedReveal(reveal) => reveal.signed_transaction(),
                _ => continue,
            };
            let hash = Hash::from(transaction.try_hash_as_entrypoint()?);
            if hash.as_ref() == &identity.signed_transaction_hash
                && hash.as_ref() == &identity.entrypoint_hash
            {
                return Ok(Some(index));
            }
        }
        Ok(None)
    }

    fn carrier_evidence(
        &self,
        verified: &VerifiedSumeragiBlock,
        identity: &TransactionIdentityV1,
    ) -> Result<CommittedTransaction> {
        let block = verified.block();
        let index = Self::carrier_index(block, identity)?
            .ok_or_else(|| eyre!("AMX destination block lacks the exact signed input"))?;
        let TransactionEntrypoint::External(transaction) = block
            .network_entrypoint_at(index)
            .ok_or_else(|| eyre!("AMX carrier missing"))?
        else {
            return Err(eyre!("AMX carrier is not externally signed"));
        };
        if !cfg!(all(test, sumeragi_daemon_mutation = "HC266")) {
            self.check_payload(transaction.payload())?;
        }
        let evidence = evidence(
            block,
            u32::try_from(index).map_err(|_| eyre!("AMX input index exceeds proof format"))?,
        )?;
        verified.verify_transaction_execution(&self.network, &evidence)?;
        Ok(evidence)
    }

    fn verified_outcome(
        &self,
        verified: &VerifiedSumeragiBlock,
        identity: &TransactionIdentityV1,
    ) -> Result<CommittedOutcome> {
        let evidence = self.carrier_evidence(verified, identity)?;
        if evidence.result().is_ok() {
            Ok(CommittedOutcome::Applied {
                block_height: Some(verified.height()),
            })
        } else {
            Ok(CommittedOutcome::Rejected {
                detail: "authenticated execution rejected this exact AMX carrier".into(),
            })
        }
    }

    async fn outcome(&self, identity: &TransactionIdentityV1) -> Result<CommittedOutcome> {
        let (inspected, target) = match self.select_carrier_identity(identity).await? {
            CarrierSelection::Terminal(outcome) => return Ok(outcome),
            CarrierSelection::Pending { inspected, target } => (inspected, target),
        };
        let hash =
            HashOf::from_untyped_unchecked(Hash::prehashed(identity.signed_transaction_hash));
        let location = self.source.locate(hash).await;
        let pending = matches!(location, Ok(Location::Observed(None)));
        let absent = matches!(location, Ok(Location::Absent));
        let (height, retry_on_miss) = match location {
            Ok(Location::Observed(Some(height))) if height >= 2 && height > inspected => {
                (height, false)
            }
            Ok(Location::Absent) if cfg!(all(test, sumeragi_daemon_mutation = "HC880")) => {
                return Ok(CommittedOutcome::ExactAbsence);
            }
            // Finish an existing walk despite a stale, pending or failed locator.
            _ if !absent && target > inspected => (target, false),
            // A status index can be pruned before even the first checkpoint. Search
            // up to the applied tip even if the locator never becomes usable. Only
            // canonical absence can permit an identical retransmission on a miss.
            other => match self.source.applied_height().await {
                Ok(tip)
                    if tip > inspected
                        && tip >= 2
                        && (absent || !cfg!(all(test, sumeragi_daemon_mutation = "HC897"))) =>
                {
                    (tip, absent)
                }
                Ok(_) if absent => return Ok(CommittedOutcome::ExactAbsence),
                Err(_) if target > inspected => (target, false),
                _ if pending => return Ok(CommittedOutcome::ObservedNotFinal),
                Err(error) => return Err(error),
                Ok(_) => {
                    other?;
                    return Err(eyre!("AMX locator supplies no uninspected carrier height"));
                }
            },
        };
        // Box the verified block so the native closure, and every future awaiting it,
        // carries a pointer instead of the complete block.
        let verified = Box::new(self.carrier_block(identity, height).await?);
        let identity = *identity;
        self.native(move |ledger| {
            if let Some(expires_at_ms) = ledger.custody.carrier_deadline(identity)?
                && verified_expiry(&verified, identity, expires_at_ms)?
            {
                // The workflow may drop its signed bytes after this return.
                // Require the matching durable record before it can do so.
                return match ledger.select_carrier_identity_native(&identity)? {
                    CarrierSelection::Terminal(CommittedOutcome::Expired) => {
                        Ok(CommittedOutcome::Expired)
                    }
                    _ => Err(eyre!("AMX expired carrier checkpoint missing")),
                };
            }
            if (retry_on_miss || pending)
                && Self::carrier_index(verified.block(), &identity)?.is_none()
            {
                return Ok(if retry_on_miss {
                    CommittedOutcome::ExactAbsence
                } else {
                    CommittedOutcome::ObservedNotFinal
                });
            }
            ledger.verified_outcome(&verified, &identity)
        })
        .await?
    }
}

pub(super) struct RelayAccount {
    pub(super) account: Arc<dyn WorkflowAccount>,
    pub(super) ledger: Arc<RelayLedger>,
}
impl WorkflowAccount for RelayAccount {
    fn binding(&self) -> WorkflowBindingV1 {
        self.account.binding()
    }
    fn sign<'a>(
        &'a self,
        unsigned_payload: &'a [u8],
    ) -> WorkflowFuture<'a, Result<SignedStepTransaction, StepFailure>> {
        Box::pin(async move {
            let payload: TransactionPayload = norito::core::classify_decode_attempt(|| {
                norito::decode_canonical(unsigned_payload)
            })
            .map_err(|error| {
                let code = match error.kind() {
                    norito::core::DecodeAttemptErrorKind::Allocator
                    | norito::core::DecodeAttemptErrorKind::EnclosingLimit => {
                        WorkflowErrorCode::LocalResourceUnavailable
                    }
                    norito::core::DecodeAttemptErrorKind::Invalid => {
                        WorkflowErrorCode::NonCanonicalEncoding
                    }
                };
                StepFailure::new(code, error.to_string())
            })?;
            self.ledger
                .check_authorized_payload(&payload)
                .map_err(|error| {
                    StepFailure::new(WorkflowErrorCode::BindingMismatch, error.to_string())
                })?;
            // Any operational refusal retains the exact unsigned reservation;
            // its original category cannot become a monetary rejection or capacity.
            if !cfg!(all(test, sumeragi_daemon_mutation = "HC489")) {
                self.ledger.authorize_new_identity().await?;
            }
            if let Err(refusal) = self.ledger.authorize_debit(&payload).await {
                // A later retry must reacquire capacity before checking the grant
                // again. Never infer an unsigned attempt from a generic Sign error.
                if !cfg!(all(test, sumeragi_daemon_mutation = "HC882"))
                    && let Err(error) = self
                        .ledger
                        .native(|ledger| ledger.defer_unsigned_prepare_native())
                        .await
                        .and_then(|result| result)
                {
                    iroha_logger::warn!(%error, "AMX unused Prepare reservation needs reconciliation");
                }
                return Err(refusal);
            }
            self.account.sign(unsigned_payload).await
        })
    }
    fn identify(&self, signed_transaction: &[u8]) -> Result<TransactionIdentityV1, StepFailure> {
        // The workflow authenticates the exact wire after signing and on reload.
        // Capture its original deadline before the journal can discard the wire.
        let (tx, actual) = iroha::client::verified_account_transaction(
            signed_transaction,
            &self.ledger.network,
            &self.ledger.authority,
        )?;
        let identity = TransactionIdentityV1::from(actual);
        // Past signed fees may legitimately differ from current dispatch policy.
        self.ledger
            .check_payload(tx.payload())
            .map_err(carrier_payload_error)?;
        if let Some(ttl) = tx.time_to_live()
            && let Some(end) = tx.creation_time().checked_add(ttl)
            && let Ok(expires_at_ms) = u64::try_from(end.as_millis())
        {
            // A failed lease acquisition can leave the original signed journal
            // readable but its observation unavailable. Fail closed, preserving
            // the journal for a fresh visit instead of reporting damaged wire.
            let key = self.ledger.carrier_key().map_err(|error| {
                StepFailure::new(
                    WorkflowErrorCode::LocalResourceUnavailable,
                    error.to_string(),
                )
            })?;
            self.ledger
                .custody
                .remember_lifetime(
                    &key,
                    SignedLifetime {
                        identity,
                        expires_at_ms,
                    },
                )
                .map_err(|error| {
                    StepFailure::new(
                        WorkflowErrorCode::LocalResourceUnavailable,
                        error.to_string(),
                    )
                })?;
        }
        Ok(identity)
    }
}

// Only the SDK's closed, validated backpressure classification proves that
// this particular send could not have been admitted. The workflow keeps the
// signed bytes and releases its ordinal only without an earlier possible send.
// No transport refusal may close a carrier or authorize a replacement.
fn conservative_dispatch(outcome: DispatchOutcome) -> DispatchOutcome {
    match outcome {
        deferred @ DispatchOutcome::NotAdmitted {
            code: WorkflowErrorCode::LocalResourceUnavailable,
            ..
        } if !cfg!(all(test, sumeragi_daemon_mutation = "DAMX110")) => deferred,
        DispatchOutcome::Refused { detail } | DispatchOutcome::NotAdmitted { detail, .. } => {
            DispatchOutcome::Ambiguous { detail }
        }
        other => other,
    }
}
impl WorkflowLedger for RelayLedger {
    fn certified_undispatched_expiry<'a>(
        &'a self,
        identity: &'a TransactionIdentityV1,
    ) -> WorkflowFuture<'a, Result<bool, StepFailure>> {
        Box::pin(async move {
            // A signed request can return from queue refusal with no possible
            // admission. Never fabricate an admission just to reconcile it.
            // The same native cursor and proof budget serve this visit. A
            // failed search grants nothing. Any actual send still goes through
            // prepare_dispatch, including its independent custody check.
            if cfg!(all(test, sumeragi_daemon_mutation = "DAMX112"))
                || self
                    .custody
                    .carrier_deadline(*identity)
                    .map_err(|error| approval_evidence_failure(error.into()))?
                    .is_none()
            {
                return Ok(false);
            }
            Ok(matches!(
                self.outcome(identity)
                    .await
                    .map_err(approval_evidence_failure)?,
                CommittedOutcome::Expired
            ))
        })
    }

    fn dispatch<'a>(
        &'a self,
        bytes: &'a [u8],
        identity: &'a TransactionIdentityV1,
    ) -> WorkflowFuture<'a, DispatchOutcome> {
        Box::pin(async move {
            match self.prepare_dispatch(bytes, identity).await {
                Ok(send) => send.await,
                Err(StepFailure { code, detail }) => DispatchOutcome::NotAdmitted { code, detail },
            }
        })
    }

    fn prepare_dispatch<'a>(
        &'a self,
        bytes: &'a [u8],
        identity: &'a TransactionIdentityV1,
    ) -> WorkflowFuture<'a, Result<WorkflowFuture<'a, DispatchOutcome>, StepFailure>> {
        Box::pin(async move {
            let transaction = self.check_signed(bytes, identity)?;
            if let CarrierSelection::Terminal(outcome) = self
                .select_carrier_identity(identity)
                .await
                .map_err(approval_evidence_failure)?
            {
                if matches!(outcome, CommittedOutcome::Expired) {
                    return Err(StepFailure::new(
                        WorkflowErrorCode::EvidenceUnavailable,
                        "AMX certified expiry must be reconciled before dispatch",
                    ));
                }
                let known: WorkflowFuture<'a, DispatchOutcome> =
                    Box::pin(async { DispatchOutcome::AlreadyKnown });
                return Ok(known);
            }
            // SDK preflight may await a compatibility probe. It cannot send the
            // transaction until its returned future is polled. Select the current
            // grant after that await, then let the journal release the request.
            if cfg!(all(test, sumeragi_daemon_mutation = "HC881")) {
                self.authorize_debit(transaction.payload()).await?;
            }
            // An SDK refusal produced no request. Preserve its category and leave
            // the signed reservation untouched, including the last retry ordinal.
            let prepared = self.dispatch.prepare_dispatch(bytes, identity).await;
            #[cfg(all(test, sumeragi_daemon_mutation = "HC996"))]
            if let Err(StepFailure { detail, .. }) = prepared {
                let unsent: WorkflowFuture<'a, DispatchOutcome> =
                    Box::pin(async move { DispatchOutcome::Ambiguous { detail } });
                return Ok(unsent);
            }
            let request = prepared?;
            if !cfg!(all(test, sumeragi_daemon_mutation = "HC881")) {
                self.authorize_debit(transaction.payload()).await?;
            }
            let send: WorkflowFuture<'a, DispatchOutcome> =
                Box::pin(async move { conservative_dispatch(request.await) });
            Ok(send)
        })
    }

    fn committed_outcome<'a>(
        &'a self,
        identity: &'a TransactionIdentityV1,
    ) -> WorkflowFuture<'a, CommittedOutcome> {
        Box::pin(async move {
            self.outcome(identity)
                .await
                .unwrap_or_else(|error| CommittedOutcome::ReadFailed {
                    detail: error.to_string(),
                })
        })
    }
}

// Local equality key for a verified handoff scan, never a proof or dispatch authority.
// Both expected and observed handoffs use this sole nominal frame; the borrowed
// original header and result are streamed without copying their private preimages.
#[derive(norito::SerializePayload, norito::NoritoSchema)]
#[norito_schema(name = "irohad::amx_relay::HandoffEffect")]
struct HandoffEffect<'a> {
    direction: u8,
    dataspace: iroha_model_base::topology::DataSpaceId,
    consensus_header: &'a [u8],
    result_preimage: &'a [u8],
}

pub(super) fn handoff_effect(instruction: &InstructionBox) -> Result<Option<Hash>> {
    use iroha_data_model::isi::sumeragi_amx::{RelayAmxHandoffV1, RelayGlobalAmxHandoffV1};
    let (direction, dataspace, proof) =
        if let Some(value) = instruction.as_any().downcast_ref::<RelayAmxHandoffV1>() {
            (0u8, value.dataspace, &value.proof)
        } else if let Some(value) = instruction
            .as_any()
            .downcast_ref::<RelayGlobalAmxHandoffV1>()
        {
            (1u8, value.dataspace, &value.proof)
        } else {
            return Ok(None);
        };
    // A different valid exact-quorum QC may certify the same original boundary.
    // Both its source header and certified result remain byte-exact; destination
    // successful execution authenticates the candidate's own QC and authorization.
    let original = HandoffEffect {
        direction,
        dataspace,
        consensus_header: proof.block.consensus_header.as_slice(),
        result_preimage: proof.block.result_preimage.as_slice(),
    };
    let mut cause = None;
    let hash = Hash::new_from_writer(|writer| {
        norito::core::write_canonical_to_writer(&original, writer).map_err(|error| {
            cause = Some(error);
            std::io::Error::from(std::io::ErrorKind::InvalidData)
        })
    });
    if let Some(cause) = cause {
        return Err(cause.into());
    }
    Ok(Some(hash?))
}

fn successful_handoff(
    verified: &VerifiedSumeragiBlock,
    network: &NetworkId,
    expected: Hash,
) -> Result<bool> {
    for (index, entry) in verified.block().network_entrypoints().enumerate() {
        let TransactionEntrypoint::External(transaction) = entry else {
            continue;
        };
        let Executable::Instructions(instructions) = transaction.instructions() else {
            continue;
        };
        let mut matches = false;
        for instruction in instructions {
            if handoff_effect(instruction)? == Some(expected) {
                matches = true;
                break;
            }
        }
        if !matches {
            continue;
        }
        let index = u32::try_from(index).map_err(|_| eyre!("handoff input index overflow"))?;
        let evidence = evidence(verified.block(), index)?;
        verified.verify_transaction_execution(network, &evidence)?;
        if evidence.result().is_ok() {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn instruction_digest(instruction: &InstructionBox) -> Result<Hash> {
    let mut cause = None;
    let hash = Hash::new_from_writer(|writer| {
        norito::core::write_canonical_to_writer(instruction, writer).map_err(|error| {
            cause = Some(error);
            std::io::Error::from(std::io::ErrorKind::InvalidData)
        })
    });
    if let Some(cause) = cause {
        return Err(cause.into());
    }
    Ok(hash?)
}

fn evidence(block: &SignedBlock, index: u32) -> Result<CommittedTransaction> {
    let entrypoint = block
        .network_entrypoint_at(index as usize)
        .ok_or_else(|| eyre!("AMX carrier input missing"))?
        .clone();
    let (output_index, _) = block
        .network_execution_output_at(index)
        .ok_or_else(|| eyre!("AMX carrier execution missing"))?;
    let output = block
        .execution_outputs()
        .get(output_index as usize)
        .ok_or_else(|| eyre!("AMX output missing"))?
        .clone();
    Ok(CommittedTransaction {
        block_hash: block.hash(),
        entrypoint_hash: entrypoint.hash(),
        entrypoint_proof: block
            .network_input_proof(index)
            .ok_or_else(|| eyre!("AMX input witness missing"))?,
        entrypoint,
        output_hash: HashOf::new(&output),
        output_proof: block
            .output_proof(output_index)
            .ok_or_else(|| eyre!("AMX output witness missing"))?,
        output,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha::workflow::WorkflowErrorCode;

    #[test]
    fn transport_refusal_cannot_close_an_amx_identity() {
        for outcome in [
            DispatchOutcome::Refused {
                detail: "rejected".into(),
            },
            DispatchOutcome::NotAdmitted {
                code: WorkflowErrorCode::InvalidInput,
                detail: "not authenticated queue backpressure".into(),
            },
        ] {
            assert!(matches!(
                conservative_dispatch(outcome),
                DispatchOutcome::Ambiguous { .. }
            ));
        }
        assert_eq!(
            conservative_dispatch(DispatchOutcome::Accepted),
            DispatchOutcome::Accepted
        );
        assert_eq!(
            conservative_dispatch(DispatchOutcome::AlreadyKnown),
            DispatchOutcome::AlreadyKnown
        );
        let deferred = DispatchOutcome::NotAdmitted {
            code: WorkflowErrorCode::LocalResourceUnavailable,
            detail: "busy".into(),
        };
        assert_eq!(conservative_dispatch(deferred.clone()), deferred);
    }
}

#[cfg(test)]
#[path = "ledger_tests.rs"]
mod proof_tests;

#[cfg(test)]
#[path = "retry_tests.rs"]
mod retry_tests;

#[cfg(test)]
#[path = "handoff_recovery_tests.rs"]
mod handoff_recovery_tests;

#[cfg(test)]
#[path = "online_tests.rs"]
mod online_tests;

#[cfg(test)]
#[path = "handoff_effect_tests.rs"]
mod handoff_effect_tests;

#[cfg(test)]
#[path = "approval_tests.rs"]
mod approval_tests;

#[cfg(test)]
#[path = "expiry_recovery_tests.rs"]
mod expiry_recovery_tests;

#[cfg(test)]
#[path = "ledger_pending_progress_tests.rs"]
mod pending_progress_tests;
