//! One durable native payment over the existing signing, workflow and finality owners.

use super::VerifiedPaymentReceipt;
use crate::workflow::{
    AttemptEvidenceKindV1, BuiltStepPayload, Digest32, DriverIdentityV1, NativePaymentCompletionV1,
    StepContext, StepDescriptorV1, StepFailure, SystemWorkflowClock, TransactionIdentityV1,
    WorkflowAccount, WorkflowDriver, WorkflowEngine, WorkflowError, WorkflowErrorCode,
    WorkflowFuture, WorkflowHandle, WorkflowId, WorkflowIdentityV1, WorkflowKindV1, WorkflowPlanV1,
    WorkflowProgressV1, WorkflowRunOptions, WorkflowStage, WorkflowStorage,
    WorkflowStorageDurability, domain_digest,
};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{NetworkId, account::AccountId, transaction::TransactionPayload};
use iroha_data_model::{
    asset::AssetBalanceScope,
    block::consensus::SumeragiRootScope,
    isi::{SettleAtomic, SettlementInstructionBox},
    sumeragi_finality::SumeragiFinalityVerifier,
    transaction::{FeeChargeKind, FeePaymentIntent, SignedTransaction, TransactionEntrypoint},
};
use std::{
    num::NonZeroU16,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

mod carrier;
mod finality_custody;
pub use finality_custody::{
    FileNativePaymentFinality, MAX_NATIVE_PAYMENT_FINALITY_BYTES, NativePaymentFinalityStorageError,
};
mod observation;
mod session;
use observation::NativePaymentLedger;
pub use observation::NativePaymentObservationError;
pub use observation::{CarrierLocation, PaymentLocator, PaymentProof, PaymentSource};
pub use session::NativePaymentSession;

/// Wait before repeating a read the node refused for its parallel-query capacity. Torii
/// advertises `Retry-After: 1` for this refusal.
const QUERY_CAPACITY_RETRY_DELAY: Duration = Duration::from_secs(1);

/// Whether `error` is the node's transient refusal of a read for its parallel-query capacity:
/// HTTP 429 with the exact native `CapacityLimit` envelope. Any other refusal is final here.
fn is_query_capacity_refusal(error: &NativePaymentObservationError) -> bool {
    matches!(
        error,
        NativePaymentObservationError::Query(crate::query::QueryError::Http {
            status,
            code,
            message,
        }) if *status == http::StatusCode::TOO_MANY_REQUESTS
            && code == "query_validation_failed"
            && *message
                == iroha_data_model::query::error::QueryExecutionFail::CapacityLimit.to_string()
    )
}

/// The latest instant a call may still wait for capacity: `timeout` after `start`.
fn observation_deadline(start: Instant, timeout: Duration) -> Instant {
    start.checked_add(timeout).unwrap_or(start)
}

#[cfg(test)]
mod tests;

/// Independently retained complete native payment and exact carrier fee authorization.
#[derive(Clone, Debug)]
pub struct NativePaymentRequest {
    intent: SettleAtomic,
    fee_payment: FeePaymentIntent,
    digest: Digest32,
}

impl NativePaymentRequest {
    /// Bind one Global asset debit to its payer-scoped payment identity and exact fees.
    ///
    /// The direct account authority must equal the namespace owner and sole debit owner.
    /// An additional escrow leg makes the intent a composite settlement.
    /// The original request must be retained independently and supplied again on restart.
    /// # Errors
    /// Invalid payment or fee intent, unsupported movement scope or fee kind,
    /// or canonical encoding refusal.
    pub fn new(
        intent: SettleAtomic,
        fee_payment: FeePaymentIntent,
    ) -> Result<Self, NativePaymentError> {
        intent
            .validate()
            .map_err(NativePaymentError::InvalidRequest)?;
        // Refuse malformed authorizations before deriving an identity or opening
        // custody for an original payment or a linked full or partial return.
        fee_payment.validate().map_err(|_| {
            NativePaymentError::InvalidRequest(
                "native payment requires positive sponsor revisions and canonical positive fee limits",
            )
        })?;
        let movements = intent
            .movements
            .resolve()
            .map_err(NativePaymentError::InvalidRequest)?;
        let movements = movements.as_slice();
        if movements.len() != 1
            || !intent.escrows.as_slice().is_empty()
            || movements[0].source.scope() != &AssetBalanceScope::Global
            || movements[0].source.account() != intent.settlement_id.owner()
        {
            return Err(NativePaymentError::InvalidRequest(
                "native payment requires one Global movement owned by the payment namespace",
            ));
        }
        if fee_payment
            .charge_limits()
            .iter()
            .any(|limit| limit.kind == FeeChargeKind::PipelineGas)
        {
            return Err(NativePaymentError::InvalidRequest(
                "native payment cannot authenticate PipelineGas charges",
            ));
        }
        let bytes = norito::encode_canonical(&(intent.clone(), fee_payment.clone()))
            .map_err(NativePaymentObservationError::Encoding)?;
        let digest = domain_digest(b"iroha:native-payment:request:v1\0", &[&bytes]);
        Ok(Self {
            intent,
            fee_payment,
            digest,
        })
    }

    /// Open the encrypted finality record for these exact payment terms.
    ///
    /// Reuse the same private root and independent key after a restart. Requests
    /// with different terms or fee authorizations have separate directories.
    /// # Errors
    /// Returns a custody error for an invalid key or unsafe or inaccessible directory.
    pub fn open_finality(
        &self,
        root: impl AsRef<std::path::Path>,
        key: &[u8; 32],
    ) -> Result<Arc<FileNativePaymentFinality>, NativePaymentFinalityStorageError> {
        FileNativePaymentFinality::open(
            root.as_ref().join(hex::encode(self.digest)),
            key,
            MAX_NATIVE_PAYMENT_FINALITY_BYTES,
        )
        .map(Arc::new)
    }

    /// Complete independently selected terms, including network, payer, reference and expiry.
    #[must_use]
    pub const fn intent(&self) -> &SettleAtomic {
        &self.intent
    }

    /// Independently selected signed fee authorization; recovery requires exact equality.
    #[must_use]
    pub const fn fee_payment(&self) -> &FeePaymentIntent {
        &self.fee_payment
    }

    fn plan(&self) -> Result<WorkflowPlanV1, NativePaymentError> {
        let id = norito::encode_canonical(&self.intent.settlement_id)
            .map_err(NativePaymentObservationError::Encoding)?;
        Ok(WorkflowPlanV1 {
            kind: WorkflowKindV1::NativePayment,
            instance: hex::encode(domain_digest(b"iroha:native-payment:instance:v1\0", &[&id])),
            driver: driver_identity(),
            request_context_digest: self.digest,
            steps: vec![
                StepDescriptorV1::transaction("payment", self.digest)
                    .with_max_transaction_identities(
                        crate::workflow::contract::MAX_TRANSACTION_IDENTITIES_PER_STEP_V1,
                    ),
            ],
        })
    }
}

/// Local observation policy. These limits never change payment validity or consensus.
#[derive(Clone, Copy, Debug)]
pub struct NativePaymentRunOptions {
    /// Existing journal observation and exact-byte retransmission policy.
    pub workflow: WorkflowRunOptions,
    /// Maximum full proof reads in this call, including authenticated-prefix catch-up.
    /// Exhaustion leaves all durable transaction identities unresolved and is retryable.
    pub max_finality_proof_reads: NonZeroU16,
}
impl Default for NativePaymentRunOptions {
    fn default() -> Self {
        Self {
            workflow: WorkflowRunOptions::default(),
            max_finality_proof_reads: NonZeroU16::new(64).expect("nonzero"),
        }
    }
}

/// A verified business outcome and the independent state of this workflow's carrier.
#[derive(Debug)]
pub struct NativePaymentSettlement {
    /// Independently authenticated original successful carrier and exact payment/fee receipt.
    pub receipt: VerifiedPaymentReceipt,
    /// Carrier journal progress, which may remain rejected or unsubmitted after original recovery.
    pub carrier: WorkflowProgressV1,
}

/// Read-only recovery result. Absence of a receipt means only that success was not established.
#[derive(Debug)]
pub struct NativePaymentRecovery {
    /// Existing carrier progress, if a journal has been created.
    pub carrier: Option<WorkflowProgressV1>,
    /// Present only after fresh independent verification of the original successful block.
    pub receipt: Option<VerifiedPaymentReceipt>,
}

/// Why a payment call could not return a verified successful business outcome.
/// Original error and journal graphs move into error-owned boxes to keep the result shell small.
#[derive(Debug, thiserror::Error)]
pub enum NativePaymentError {
    /// No retained original carrier or verified successful business receipt exists.
    /// A new paid attempt requires the explicit `submit` call and reviewed exact fee intent.
    #[error("new payment attempt requires explicit submission authorization")]
    NewAttemptAuthorizationRequired {
        /// Original local progress, if a journal exists without a signed carrier.
        progress: Option<Box<WorkflowProgressV1>>,
    },
    /// The independently supplied request or account context is unsupported.
    #[error("invalid native payment request: {0}")]
    InvalidRequest(&'static str),
    /// Existing storage, signing, dispatch or journal failure, retaining carrier progress.
    #[error(transparent)]
    Workflow(#[from] WorkflowError),
    /// A read/verification failure retains its original typed cause and partial carrier state.
    #[error("native payment observation failed: {cause}")]
    Observation {
        /// Original typed transport, decoder, proof or local-resource failure.
        #[source]
        cause: Box<NativePaymentObservationError>,
        /// Current independently loaded carrier journal progress, when available.
        progress: Option<Box<WorkflowProgressV1>>,
    },
    /// The call established no successful payment; no fresh identity was authorized.
    #[error("native payment success has not yet been independently verified")]
    Unresolved {
        /// Exact durable carrier progress.
        progress: Option<Box<WorkflowProgressV1>>,
    },
}
impl From<NativePaymentObservationError> for NativePaymentError {
    fn from(cause: NativePaymentObservationError) -> Self {
        Self::Observation {
            cause: Box::new(cause),
            progress: None,
        }
    }
}

/// A resumable direct native payment using the existing durable workflow journal.
///
/// Only an independently verified receipt completes the business intent. A status,
/// replay locator or decoded journal never constructs a receipt. Recovery re-fetches
/// the certified original block from the caller's pinned genesis-rooted verifier;
/// it needs no subsequent block or unrelated traffic. Caller-key custody retains only
/// three bounded native checkpoints for this original payment.
/// A local read limit, failed read or status-only expiry cannot close a carrier.
/// Before signing or dispatch, restored carrier bytes must match the independently
/// retained complete intent and fees, with empty carrier metadata and no attachments.
pub struct NativePaymentOperation {
    handle: WorkflowHandle,
    resume_handle: WorkflowHandle,
    resume_driver: carrier::ResumePaymentDriver,
    driver: Arc<dyn WorkflowDriver>,
    ledger: Arc<NativePaymentLedger>,
    call: tokio::sync::Mutex<()>,
}
impl core::fmt::Debug for NativePaymentOperation {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("NativePaymentOperation")
            .field("workflow_id", &self.id())
            .finish_non_exhaustive()
    }
}

/// Account-bound signing, classified dispatch and untrusted candidate reads.
/// The engine alone authenticates outcomes and writes completion records.
pub trait PaymentBackend:
    WorkflowAccount + crate::workflow::WorkflowLedger + PaymentSource
{
    /// Genesis identity used for signing.
    fn network_id(&self) -> &NetworkId;
    /// Payer controlled by this account.
    fn authority(&self) -> &AccountId;
    /// Configured chain label for binding the independently supplied verifier.
    fn chain(&self) -> &str;
    /// Construct one exact unsigned carrier using this account's configured defaults.
    /// # Errors
    /// Returns the original local preparation failure without signing or sending.
    fn prepare(
        &self,
        intent: &SettleAtomic,
        fee: &FeePaymentIntent,
    ) -> Result<TransactionPayload, StepFailure>;
}

/// One immutable payment account shared by the SDK and mobile operation constructors.
#[derive(Clone)]
pub struct PaymentAccount(Arc<dyn PaymentBackend>);

impl PaymentAccount {
    /// Retain one adapter for preparation, signing, dispatch and observation.
    pub fn new(backend: impl PaymentBackend + 'static) -> Self {
        Self(Arc::new(backend))
    }

    fn native_payment_context(
        &self,
        request: &NativePaymentRequest,
    ) -> Result<Arc<dyn PaymentBackend>, NativePaymentError> {
        if *self.0.network_id() != request.intent.network_id
            || self.0.authority() != request.intent.settlement_id.owner()
            || self.0.binding()
                != super::workflow_ledger::binding_for(self.0.network_id(), self.0.authority())?
        {
            return Err(NativePaymentError::InvalidRequest(
                "account and retained payment network or payer differ",
            ));
        }
        Ok(self.0.clone())
    }

    /// Derive the exact payment journal ID from the account, original intent and fees.
    ///
    /// This is an offline calculation. It does not sign, contact a node, or open
    /// journal or finality storage. The ID conveys no evidence of an outcome.
    /// # Errors
    /// The account or network differs from the request, or canonical binding fails.
    pub fn native_payment_workflow_id(
        &self,
        request: &NativePaymentRequest,
    ) -> Result<WorkflowId, NativePaymentError> {
        let context = self.native_payment_context(request)?;
        Ok(WorkflowIdentityV1::new(&request.plan()?, &context.binding())?.workflow_id()?)
    }

    /// Prepare a durable direct payment with independently selected genesis trust.
    ///
    /// Recreate this handle with the same request, durable storage and original finality
    /// directory/key after restart.
    /// This cold operation retains up to 64 authenticated decisions, independently
    /// of the per-call proof-read limit. Use [`Self::native_payment_with_session`] for
    /// sequential payments sharing an explicitly bounded original prefix.
    /// The verifier must come from independently authenticated signed genesis (or
    /// an independently retained authenticated checkpoint), never the queried node.
    /// # Errors
    /// Wrong payer/network/root, volatile storage, or invalid workflow binding.
    pub fn native_payment(
        &self,
        request: NativePaymentRequest,
        storage: Arc<dyn WorkflowStorage>,
        finality: Arc<FileNativePaymentFinality>,
        verifier: SumeragiFinalityVerifier,
    ) -> Result<NativePaymentOperation, NativePaymentError> {
        // The cold operation uses the existing short-history observation scale.
        // Retained decisions and each call's proof reads remain independent budgets.
        let session = NativePaymentSession::new(
            verifier,
            std::num::NonZeroUsize::new(64).expect("nonzero local history capacity"),
        )?;
        self.native_payment_with_session(request, storage, finality, session)
    }

    /// Prepare a durable payment sharing an independently authenticated local prefix.
    ///
    /// The session retains no endpoint or signer. Every operation binds this exact
    /// account/network/chain to the original Global genesis owner before creating a
    /// journal; per-operation transport deadlines and proof-read limits remain intact.
    /// Each original payment retains authenticated pending progress independently of
    /// warm-cache pruning. Corrected locators replay under the same original genesis.
    /// # Errors
    /// Wrong payer/network/chain/root, unavailable local owner, volatile storage, or
    /// invalid workflow binding. No signing, observation or journal creation precedes
    /// these original binding checks.
    pub fn native_payment_with_session(
        &self,
        request: NativePaymentRequest,
        storage: Arc<dyn WorkflowStorage>,
        finality: Arc<FileNativePaymentFinality>,
        session: NativePaymentSession,
    ) -> Result<NativePaymentOperation, NativePaymentError> {
        let context = self.native_payment_context(&request)?;
        let selected = session.verifier()?;
        if selected.initial_epoch().network_id != request.intent.network_id
            || selected.root_scope() != SumeragiRootScope::Global
            || selected.chain_id() != self.0.chain()
        {
            return Err(NativePaymentError::InvalidRequest(
                "account, payment and independently selected Global trust root differ",
            ));
        }
        drop(selected);
        let driver = Arc::new(NativePaymentDriver {
            account: context.clone(),
            request: request.clone(),
        });
        NativePaymentOperation::create(
            request,
            storage,
            finality,
            session,
            context.clone(),
            context.clone(),
            context,
            driver,
        )
    }
}

impl NativePaymentOperation {
    #[expect(
        clippy::too_many_arguments,
        reason = "one constructor for the online path and unit tests, which inject account, dispatch, source and driver independently"
    )]
    fn create(
        request: NativePaymentRequest,
        storage: Arc<dyn WorkflowStorage>,
        finality: Arc<FileNativePaymentFinality>,
        session: NativePaymentSession,
        account: Arc<dyn WorkflowAccount>,
        dispatch: Arc<dyn crate::workflow::WorkflowLedger>,
        source: Arc<dyn PaymentSource>,
        driver: Arc<dyn WorkflowDriver>,
    ) -> Result<Self, NativePaymentError> {
        if storage.durability() != WorkflowStorageDurability::Durable {
            return Err(NativePaymentError::InvalidRequest(
                "native payment requires durable workflow storage",
            ));
        }
        let plan = request.plan()?;
        let account = Arc::new(carrier::NativePaymentAccount::new(account, request.clone()));
        let workflow = WorkflowIdentityV1::new(&plan, &account.binding())?.workflow_id()?;
        let bound = finality
            .bind(workflow, request.digest, &*session.verifier()?)
            .map_err(NativePaymentObservationError::FinalityCustody)?;
        let ledger = Arc::new(NativePaymentLedger::new(
            request,
            session,
            dispatch,
            source,
            storage.clone(),
            bound,
        ));
        let resume_account = Arc::new(carrier::ResumePaymentAccount::new(
            account.binding(),
            ledger.request.clone(),
        ));
        let resume_driver = carrier::ResumePaymentDriver::new(driver.identity());
        let resume_engine = WorkflowEngine::new(
            storage.clone(),
            resume_account,
            ledger.clone(),
            Arc::new(SystemWorkflowClock::new()),
        );
        let resume_handle = resume_engine.workflow(plan.clone())?;
        let engine = WorkflowEngine::new(
            storage,
            account,
            ledger.clone(),
            Arc::new(SystemWorkflowClock::new()),
        );
        Ok(Self {
            handle: engine.workflow(plan)?,
            resume_handle,
            resume_driver,
            driver,
            ledger,
            call: tokio::sync::Mutex::new(()),
        })
    }

    /// Stable identity of the exact journal plan and account binding.
    #[must_use]
    pub fn id(&self) -> WorkflowId {
        self.handle.id()
    }

    fn observation_error(&self, cause: NativePaymentObservationError) -> NativePaymentError {
        NativePaymentError::Observation {
            cause: Box::new(cause),
            progress: self.handle.progress().ok().flatten().map(Box::new),
        }
    }

    fn finish_verified(
        &self,
        receipt: VerifiedPaymentReceipt,
    ) -> Result<NativePaymentSettlement, NativePaymentError> {
        let completion = completion(&receipt, self.ledger.request.digest)
            .map_err(|e| self.observation_error(e))?;
        let carrier = self.handle.record_native_payment_completion(&completion)?;
        Ok(NativePaymentSettlement { receipt, carrier })
    }

    /// Recover an independently verified business receipt. A read the node refuses for its
    /// parallel-query capacity is repeated after the advertised delay until `deadline`, the
    /// caller's own observation bound; reads never authorize a new submission.
    async fn existing_receipt(
        &self,
        deadline: Instant,
    ) -> Result<Option<VerifiedPaymentReceipt>, NativePaymentError> {
        let journal = self.handle.journal_snapshot()?;
        let marker = journal
            .as_ref()
            .and_then(|journal| journal.native_payment_completion.as_ref());
        let receipt = loop {
            match self.ledger.recover_business(marker).await {
                Err(error)
                    if is_query_capacity_refusal(&error)
                        && Instant::now()
                            .checked_add(QUERY_CAPACITY_RETRY_DELAY)
                            .is_some_and(|retry| retry < deadline) =>
                {
                    tokio::time::sleep(QUERY_CAPACITY_RETRY_DELAY).await;
                }
                result => break result.map_err(|e| self.observation_error(e))?,
            }
        };
        if let Some(marker) = marker {
            let Some(receipt) = &receipt else {
                return Err(
                    self.observation_error(NativePaymentObservationError::CompletionMismatch)
                );
            };
            if &completion(receipt, self.ledger.request.digest)
                .map_err(|e| self.observation_error(e))?
                != marker
            {
                return Err(
                    self.observation_error(NativePaymentObservationError::CompletionMismatch)
                );
            }
        }
        Ok(receipt)
    }

    /// Explicitly authorize submission of a paid attempt using the exact retained fee intent.
    ///
    /// This may create and sign a new carrier when this gateway has no original journal.
    /// An earlier rejected attempt can already have paid a fee. Replacing a known rejected
    /// local carrier additionally requires `retry_rejected_step`; its default remains false.
    /// One call can sign at most one new carrier. The journal retains at most eight
    /// identities, including the original. Each replacement requires a fresh explicit
    /// submit and a verified ledger rejection of the preceding identity.
    /// If another runner changes the selected attempt before submission, the
    /// call reports a journal conflict without signing or sending that new attempt.
    /// Existing successful business settlement is independently recovered before any signing.
    /// Use `resume` for unknown-outcome recovery with no new carrier authorization.
    /// # Errors
    /// Original typed read/verification failures, journal errors or unresolved success.
    pub async fn submit(
        &self,
        options: &NativePaymentRunOptions,
    ) -> Result<NativePaymentSettlement, NativePaymentError> {
        self.advance(options, true).await
    }

    /// Resume only an original retained signed carrier, without building or signing a new one.
    ///
    /// A fresh gateway may recover an independently verified original success. Otherwise an
    /// absent/unsigned journal requires explicit `submit` authorization. Rejected identities
    /// are never replaced here, even if options request replacement. Exact-byte retransmission
    /// keeps the existing exact-absence and unknown-outcome reconciliation rules.
    /// # Errors
    /// `NewAttemptAuthorizationRequired` without an original carrier or verified success;
    /// otherwise the original typed journal, observation or terminal rejection failure.
    pub async fn resume(
        &self,
        options: &NativePaymentRunOptions,
    ) -> Result<NativePaymentSettlement, NativePaymentError> {
        self.advance(options, false).await
    }

    // A restored journal cannot prove that an earlier carrier failed. Verify
    // its exact execution again. A replay rejection may itself reveal success.
    async fn before_replacement(
        &self,
        identity: &TransactionIdentityV1,
        deadline: Instant,
    ) -> Result<Option<VerifiedPaymentReceipt>, NativePaymentError> {
        use crate::workflow::CommittedOutcome;
        let outcome = self
            .ledger
            .read_carrier(identity)
            .await
            .map_err(|e| self.observation_error(e))?;
        match outcome {
            CommittedOutcome::Rejected { .. } => self.existing_receipt(deadline).await,
            CommittedOutcome::Applied { .. } => {
                self.ledger.take_receipt()?.map(Some).ok_or_else(|| {
                    self.observation_error(NativePaymentObservationError::CandidateMismatch)
                })
            }
            _ => Err(self.observation_error(NativePaymentObservationError::CandidateMismatch)),
        }
    }

    async fn advance(
        &self,
        options: &NativePaymentRunOptions,
        authorize_submission: bool,
    ) -> Result<NativePaymentSettlement, NativePaymentError> {
        let _call = self.call.lock().await;
        let deadline = observation_deadline(Instant::now(), options.workflow.observation_timeout);
        let _observation = self
            .ledger
            .begin_call(options.max_finality_proof_reads.get() as usize)
            .map_err(|error| self.observation_error(error))?;
        if let Some(receipt) = self.existing_receipt(deadline).await? {
            return self.finish_verified(receipt);
        }
        let progress = self.handle.progress()?;
        let attempts = progress
            .as_ref()
            .and_then(|progress| progress.steps.first())
            .map_or(&[][..], |step| step.identities.as_slice());
        let original = attempts.last().and_then(|attempt| attempt.identity);
        let mut policy = options.workflow;
        // First reconcile the retained identity without granting a replacement.
        // A freshly signed identity cannot consume another fee authorization here.
        policy.retry_rejected_step = false;
        let mut result = if authorize_submission {
            // A restart may find an unsigned replacement in preparation. Its
            // predecessor must still be verified, and retry authority is per call.
            if original.is_none() && attempts.len() > 1 {
                let previous = &attempts[attempts.len() - 2];
                let Some(identity) = previous.identity.filter(|_| {
                    options.workflow.retry_rejected_step
                        && previous.evidence.as_ref().is_some_and(|evidence| {
                            evidence.kind == AttemptEvidenceKindV1::LedgerRejected
                        })
                }) else {
                    return Err(NativePaymentError::NewAttemptAuthorizationRequired {
                        progress: progress.map(Box::new),
                    });
                };
                if let Some(receipt) = self.before_replacement(&identity, deadline).await? {
                    return self.finish_verified(receipt);
                }
            }
            self.handle
                .run_at_progress(self.driver.as_ref(), &policy, progress.as_ref())
                .await
        } else {
            if original.is_none() {
                return Err(NativePaymentError::NewAttemptAuthorizationRequired {
                    progress: progress.map(Box::new),
                });
            }
            self.resume_handle
                .run_at_progress(&self.resume_driver, &policy, progress.as_ref())
                .await
        };
        if authorize_submission
            && options.workflow.retry_rejected_step
            && let Some(identity) = original
            && let Err(error) = &result
            && error.code == WorkflowErrorCode::Rejected
            && error.stage == WorkflowStage::Reconcile
            && error.transaction.as_deref() == Some(&identity)
            && error.is_resumable()
            && let Some(rejected) = error.progress.as_deref()
        {
            if let Some(receipt) = self.before_replacement(&identity, deadline).await? {
                return self.finish_verified(receipt);
            }
            // Retransmission authority applied to the original signed bytes.
            policy.retry_rejected_step = true;
            policy.retransmit_identical_bytes = false;
            result = self
                .handle
                .run_at_progress(self.driver.as_ref(), &policy, Some(rejected))
                .await;
        }
        let original_error = self.ledger.take_error()?;
        if let Some(receipt) = self.ledger.take_receipt()? {
            return self.finish_verified(receipt);
        }
        let recovery = self.existing_receipt(deadline).await;
        if let Ok(Some(receipt)) = recovery {
            return self.finish_verified(receipt);
        }
        if let Some(cause) = original_error {
            return Err(self.observation_error(cause));
        }
        recovery?;
        match result {
            Err(error) => Err(error.into()),
            Ok(progress) => Err(NativePaymentError::Unresolved {
                progress: Some(Box::new(progress)),
            }),
        }
    }

    /// Recover without building, signing or dispatching and verify any stored completion again.
    /// An authenticated rejection resolves earlier failed reads of that carrier.
    /// A failed business receipt lookup remains an error.
    /// # Errors
    /// Journal or original typed read/verification failures. No failure authorizes another identity.
    pub async fn recover(
        &self,
        options: &NativePaymentRunOptions,
    ) -> Result<NativePaymentRecovery, NativePaymentError> {
        let _call = self.call.lock().await;
        let deadline = observation_deadline(Instant::now(), options.workflow.observation_timeout);
        let _observation = self
            .ledger
            .begin_call(options.max_finality_proof_reads.get() as usize)
            .map_err(|error| self.observation_error(error))?;
        if let Some(receipt) = self.existing_receipt(deadline).await? {
            let settled = self.finish_verified(receipt)?;
            return Ok(NativePaymentRecovery {
                carrier: Some(settled.carrier),
                receipt: Some(settled.receipt),
            });
        }
        let carrier_result = if self.handle.progress()?.is_some() {
            self.handle
                .recover(Some(self.driver.as_ref()), &options.workflow)
                .await
                .map(Some)
        } else {
            Ok(None)
        };
        let original_error = self.ledger.take_error()?;
        let recovery = match self.ledger.take_receipt()? {
            Some(receipt) => Ok(Some(receipt)),
            None => self.existing_receipt(deadline).await,
        };
        if let Ok(Some(receipt)) = recovery {
            let settled = self.finish_verified(receipt)?;
            return Ok(NativePaymentRecovery {
                carrier: Some(settled.carrier),
                receipt: Some(settled.receipt),
            });
        }
        if let Some(cause) = original_error {
            return Err(self.observation_error(cause));
        }
        recovery?;
        carrier_result?;
        Ok(NativePaymentRecovery {
            carrier: self.handle.progress()?,
            receipt: None,
        })
    }
}

fn driver_identity() -> DriverIdentityV1 {
    DriverIdentityV1 {
        id: "native_payment".into(),
        schema_version: 1,
    }
}
struct NativePaymentDriver {
    account: Arc<dyn PaymentBackend>,
    request: NativePaymentRequest,
}
impl WorkflowDriver for NativePaymentDriver {
    fn identity(&self) -> DriverIdentityV1 {
        driver_identity()
    }
    fn build_transaction<'a>(
        &'a self,
        context: StepContext<'a>,
    ) -> WorkflowFuture<'a, Result<BuiltStepPayload, StepFailure>> {
        Box::pin(async move {
            if context.descriptor.intent_digest != self.request.digest {
                return Err(StepFailure::new(
                    WorkflowErrorCode::BindingMismatch,
                    "native payment request changed",
                ));
            }
            let payload = self
                .account
                .prepare(&self.request.intent, &self.request.fee_payment)?;
            let unsigned_payload = norito::encode_canonical(&payload).map_err(|error| {
                StepFailure::new(
                    if matches!(error, norito::Error::AllocationFailed { .. }) {
                        WorkflowErrorCode::LocalResourceUnavailable
                    } else {
                        WorkflowErrorCode::InvalidInput
                    },
                    error.to_string(),
                )
            })?;
            Ok(BuiltStepPayload {
                intent_digest: self.request.digest,
                unsigned_payload,
            })
        })
    }
}

fn completion(
    receipt: &VerifiedPaymentReceipt,
    request_digest: Digest32,
) -> Result<NativePaymentCompletionV1, NativePaymentObservationError> {
    let bytes = norito::encode_canonical(&(
        receipt.settlement().clone(),
        receipt.nexus_fee_receipt().cloned(),
    ))
    .map_err(NativePaymentObservationError::Encoding)?;
    Ok(NativePaymentCompletionV1 {
        network: *receipt.network().as_bytes(),
        request_digest,
        transaction_hash: *Hash::from(receipt.transaction_hash()).as_ref(),
        block_height: receipt.settlement().block_height,
        block_hash: *Hash::from(receipt.settlement().block_hash).as_ref(),
        context_id: *receipt.context_id().as_ref(),
        receipt_digest: domain_digest(b"iroha:native-payment:receipt:v1\0", &[&bytes]),
    })
}
