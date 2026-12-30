//! Proof-gated carrier reads and original business receipt recovery.

use super::finality_custody::BoundNativePaymentFinality;
use super::*;
use crate::workflow::{WorkflowRunnerLease, WorkflowStorageError};
use crate::{
    query::QueryError,
    workflow::{CommittedOutcome, DispatchOutcome, TransactionIdentityV1, WorkflowLedger},
};
use iroha_data_model::{
    block::{BlockHeader, SignedBlock},
    query::CommittedTransaction,
    sumeragi_finality::{
        FinalityError, FinalityReadError, SumeragiCheckpointAdvanceError,
        SumeragiFinalityCheckpoint, SumeragiFinalityProof, VerifiedSumeragiBlock,
    },
    transaction::error::TransactionRejectionReason,
};
use std::{num::NonZeroU64, sync::Weak};
mod finality;

pub(super) struct ObservationCustody {
    _lease: Mutex<Box<dyn WorkflowRunnerLease>>,
}

type ProofDeadline = Box<dyn Fn() -> eyre::Result<()> + Send>;

/// A deferred, untrusted proof response. Only the native worker decodes it.
/// The requested height, Global root and operation deadline are checked before publication.
pub struct PaymentProof {
    height: NonZeroU64,
    decode: Box<dyn FnOnce() -> eyre::Result<SumeragiFinalityProof> + Send>,
    check_deadline: ProofDeadline,
}

impl PaymentProof {
    /// Retain a bounded HTTP envelope and the deadline of the original request.
    pub fn new(
        height: NonZeroU64,
        decode: impl FnOnce() -> eyre::Result<SumeragiFinalityProof> + Send + 'static,
        check_deadline: impl Fn() -> eyre::Result<()> + Send + 'static,
    ) -> Self {
        Self {
            height,
            decode: Box::new(decode),
            check_deadline: Box::new(check_deadline),
        }
    }

    /// Authenticate one successor or retained decision on a private verifier candidate.
    /// # Errors
    /// Refuses a different height, scope, expired read, or failed proof or checkpoint.
    pub fn advance(
        self,
        next: u64,
        mut cursor: SumeragiFinalityVerifier,
    ) -> Result<
        (
            SumeragiFinalityVerifier,
            SumeragiFinalityCheckpoint,
            VerifiedSumeragiBlock,
        ),
        NativePaymentObservationError,
    > {
        use NativePaymentObservationError as Error;
        if self.height.get() != next || cursor.root_scope() != SumeragiRootScope::Global {
            return Err(Error::CandidateMismatch);
        }
        if cursor.authenticated_height().unwrap_or(0).checked_add(1) == Some(next)
            && !norito::core::decode_limits_active()
        {
            let (proof, deadline) = self.envelope()?;
            let prepared = proof
                .prepare(SumeragiRootScope::Global)
                .map_err(|err| Error::Transport(err.into()))?;
            deadline().map_err(Error::Transport)?;
            let advanced =
                cursor
                    .advance_prepared_checkpoint(prepared)
                    .map_err(|error| match error {
                        SumeragiCheckpointAdvanceError::Verify(cause)
                        | SumeragiCheckpointAdvanceError::Export(cause) => Error::Finality(cause),
                    })?;
            deadline().map_err(Error::Transport)?;
            return Ok(advanced);
        }
        // Retained decisions need their own certificate check. Enclosing
        // decoders must observe both original structural and trusted passes.
        let (proof, deadline) = self.checked_envelope()?;
        let (block, checkpoint) = crate::client::verify_and_checkpoint(&mut cursor, proof)?;
        // Keep the candidate private if verification or checkpoint export exhausted the read.
        deadline().map_err(Error::Transport)?;
        Ok((cursor, checkpoint, block))
    }

    fn envelope(
        self,
    ) -> Result<(SumeragiFinalityProof, ProofDeadline), NativePaymentObservationError> {
        use NativePaymentObservationError as Error;
        (self.check_deadline)().map_err(Error::Transport)?;
        let proof = (self.decode)().map_err(Error::Transport)?;
        if proof.height() != self.height.get() {
            return Err(Error::CandidateMismatch);
        }
        Ok((proof, self.check_deadline))
    }

    fn checked_envelope(
        self,
    ) -> Result<(SumeragiFinalityProof, ProofDeadline), NativePaymentObservationError> {
        use NativePaymentObservationError as Error;
        let (proof, deadline) = self.envelope()?;
        proof
            .decode_checked(SumeragiRootScope::Global.into())
            .map_err(|err| Error::Transport(err.into()))?;
        deadline().map_err(Error::Transport)?;
        Ok((proof, deadline))
    }

    /// Check the bounded response structure. Finality still requires a trusted verifier.
    /// # Errors
    /// Returns the original deadline, decode or shape failure.
    pub fn decode_checked(self) -> Result<SumeragiFinalityProof, NativePaymentObservationError> {
        self.checked_envelope().map(|(proof, _)| proof)
    }
}

/// Original observation/verification failure. Local resource errors are not ledger rejection.
#[derive(Debug, thiserror::Error)]
pub enum NativePaymentObservationError {
    /// Existing typed singular-query failure.
    #[error(transparent)]
    Query(#[from] QueryError),
    /// Existing finality transport/codec failure, preserving the original error chain.
    #[error("finality/status transport failed: {0}")]
    Transport(#[source] eyre::Report),
    /// The native finality verifier's original typed error, including resource custody.
    #[error(transparent)]
    Finality(#[from] FinalityReadError),
    /// Exact transaction input/output membership authentication failed.
    #[error(transparent)]
    Execution(#[from] FinalityError),
    /// Complete payment, network or authenticated fee verification failed.
    #[error(transparent)]
    Receipt(#[from] super::super::PaymentReceiptVerificationError),
    /// Original canonical encoder failure.
    #[error("native payment encoding failed: {0}")]
    Encoding(#[source] norito::Error),
    /// Local bounded proof-read budget; retry with the retained verifier or a larger local budget.
    #[error("native payment proof-read budget exhausted; verification remains resumable")]
    ReadBudgetExhausted,
    /// No exact candidate is present at the selected locator.
    #[error("payment locator differs from its authenticated block or carrier")]
    CandidateMismatch,
    /// Authenticated original fees differ from the caller's exact independent authorization.
    #[error("original payment fee authorization differs from the retained request")]
    FeeAuthorizationMismatch,
    /// Stored completion changed or no longer matches the independently reverified original.
    #[error("stored payment completion differs from fresh verified evidence")]
    CompletionMismatch,
    /// A local worker or synchronization owner failed; no consensus conclusion was made.
    #[error(transparent)]
    Worker(#[from] super::super::NativeWorkerError),
    /// Original operation lease failure; no monetary outcome or retry authority is granted.
    #[error(transparent)]
    Custody(#[from] WorkflowStorageError),
    /// Original authenticated pending-checkpoint custody failure.
    #[error(transparent)]
    FinalityCustody(#[from] NativePaymentFinalityStorageError),
    /// The original synchronous in-memory owner became poisoned.
    #[error("payment observation synchronization owner failed")]
    Synchronization,
    /// The single admitted native worker for this operation is still occupied.
    #[error("payment observation worker capacity unavailable")]
    Capacity,
}

#[derive(Clone, Copy)]
/// Untrusted location of a settlement pending independent authentication.
pub struct PaymentLocator {
    /// Candidate block height.
    pub height: u64,
    /// Candidate block identity.
    pub block_hash: HashOf<BlockHeader>,
}
/// A status read can locate a carrier but cannot establish finality.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CarrierLocation {
    /// No status was available for the exact carrier.
    Absent,
    /// The carrier was observed with an optional block hint.
    Observed(Option<u64>),
}

/// Candidate lookups used by payment recovery. The engine authenticates each result.
pub trait PaymentSource: Send + Sync {
    /// Read a locator for the exact settlement.
    fn settlement<'a>(
        &'a self,
        id: &'a iroha_data_model::isi::SettlementId,
    ) -> WorkflowFuture<'a, Result<Option<PaymentLocator>, NativePaymentObservationError>>;
    /// Read a candidate height bound to a signed transaction.
    fn carrier(
        &self,
        hash: HashOf<SignedTransaction>,
    ) -> WorkflowFuture<'_, Result<CarrierLocation, NativePaymentObservationError>>;
    /// Acquire an untrusted proof for one height.
    fn proof(
        &self,
        height: NonZeroU64,
    ) -> WorkflowFuture<'_, Result<PaymentProof, NativePaymentObservationError>>;
}

pub(super) struct NativePaymentLedger {
    pub request: NativePaymentRequest,
    session: NativePaymentSession,
    dispatch: Arc<dyn WorkflowLedger>,
    source: Arc<dyn PaymentSource>,
    reads_remaining: AtomicUsize,
    receipt: Mutex<Option<VerifiedPaymentReceipt>>,
    error: Mutex<Option<(TransactionIdentityV1, NativePaymentObservationError)>>,
    storage: Arc<dyn WorkflowStorage>,
    finality: BoundNativePaymentFinality,
    observation_lease: WorkflowId,
    observation: Mutex<Weak<ObservationCustody>>,
    worker: Arc<tokio::sync::Semaphore>,
}
fn lock<T>(
    value: &Mutex<T>,
) -> Result<std::sync::MutexGuard<'_, T>, NativePaymentObservationError> {
    value
        .lock()
        .map_err(|_| NativePaymentObservationError::Synchronization)
}
impl NativePaymentLedger {
    pub fn new(
        request: NativePaymentRequest,
        session: NativePaymentSession,
        dispatch: Arc<dyn WorkflowLedger>,
        source: Arc<dyn PaymentSource>,
        storage: Arc<dyn WorkflowStorage>,
        finality: BoundNativePaymentFinality,
    ) -> Self {
        let observation_lease = WorkflowId::from_bytes(domain_digest(
            b"iroha:native-payment:observation-worker:v1\0",
            &[request.intent.network_id.as_bytes(), &request.digest],
        ));
        Self {
            request,
            session,
            dispatch,
            source,
            reads_remaining: AtomicUsize::new(0),
            receipt: Mutex::new(None),
            error: Mutex::new(None),
            storage,
            finality,
            observation_lease,
            observation: Mutex::new(Weak::new()),
            worker: Arc::new(tokio::sync::Semaphore::new(1)),
        }
    }
    pub fn begin_call(
        &self,
        reads: usize,
    ) -> Result<Arc<ObservationCustody>, NativePaymentObservationError> {
        let custody = Arc::new(ObservationCustody {
            _lease: Mutex::new(self.storage.acquire_runner(&self.observation_lease)?),
        });
        *lock(&self.observation)? = Arc::downgrade(&custody);
        self.reads_remaining.store(reads, Ordering::Relaxed);
        *lock(&self.error)? = None;
        *lock(&self.receipt)? = None;
        Ok(custody)
    }
    pub fn take_receipt(
        &self,
    ) -> Result<Option<VerifiedPaymentReceipt>, NativePaymentObservationError> {
        Ok(lock(&self.receipt)?.take())
    }
    pub fn take_error(
        &self,
    ) -> Result<Option<NativePaymentObservationError>, NativePaymentObservationError> {
        Ok(lock(&self.error)?.take().map(|(_, cause)| cause))
    }

    async fn read_proof(&self, height: u64) -> Result<PaymentProof, NativePaymentObservationError> {
        let height =
            NonZeroU64::new(height).ok_or(NativePaymentObservationError::CandidateMismatch)?;
        self.reads_remaining
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1))
            .map_err(|_| NativePaymentObservationError::ReadBudgetExhausted)?;
        self.source.proof(height).await
    }
    fn check_fees(
        request: &NativePaymentRequest,
        receipt: &VerifiedPaymentReceipt,
    ) -> Result<(), NativePaymentObservationError> {
        let TransactionEntrypoint::External(transaction) = receipt.evidence().entrypoint() else {
            return Err(NativePaymentObservationError::CandidateMismatch);
        };
        if transaction.fee_payment_intent() != &request.fee_payment
            || transaction.authority() != request.intent.settlement_id.owner()
        {
            return Err(NativePaymentObservationError::FeeAuthorizationMismatch);
        }
        request
            .validate_payload(transaction.payload())
            .map_err(|_| NativePaymentObservationError::CandidateMismatch)?;
        Ok(())
    }
    pub async fn recover_business(
        &self,
        marker: Option<&NativePaymentCompletionV1>,
    ) -> Result<Option<VerifiedPaymentReceipt>, NativePaymentObservationError> {
        self.finality_business(marker).await
    }
    pub(super) async fn read_carrier(
        &self,
        identity: &TransactionIdentityV1,
    ) -> Result<CommittedOutcome, NativePaymentObservationError> {
        let (outcome, receipt) = self.finality_carrier(*identity).await?;
        // The verifier has authenticated and durably pinned this exact execution.
        // Retire its earlier failed read here, before a replacement can record its
        // own failure. Status, absence and admission refusal never enter this path.
        if matches!(outcome, CommittedOutcome::Rejected { .. }) {
            let mut slot = lock(&self.error)?;
            if slot.as_ref().is_some_and(|(failed, _)| failed == identity) {
                *slot = None;
            }
        }
        if let Some(receipt) = receipt {
            *lock(&self.receipt)? = Some(receipt);
        }
        Ok(outcome)
    }
}
impl WorkflowLedger for NativePaymentLedger {
    fn prepare_dispatch<'a>(
        &'a self,
        bytes: &'a [u8],
        identity: &'a TransactionIdentityV1,
    ) -> WorkflowFuture<'a, Result<WorkflowFuture<'a, DispatchOutcome>, StepFailure>> {
        Box::pin(async move {
            let (_, actual) = self.request.checked_signed_carrier(bytes)?;
            if &actual != identity {
                return Err(StepFailure::new(
                    WorkflowErrorCode::BindingMismatch,
                    "native payment dispatch identity differs from its signed bytes",
                ));
            }
            // Bind and preflight before the journal enters Submitting. Only
            // the returned future can send, after the durable write succeeds.
            self.dispatch.prepare_dispatch(bytes, identity).await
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
    fn committed_outcome<'a>(
        &'a self,
        identity: &'a TransactionIdentityV1,
    ) -> WorkflowFuture<'a, CommittedOutcome> {
        Box::pin(async move {
            match self.read_carrier(identity).await {
                Ok(outcome) => outcome,
                Err(error) => {
                    let detail = error.to_string();
                    if let Ok(mut slot) = lock(&self.error)
                        && slot.is_none()
                    {
                        *slot = Some((*identity, error));
                    }
                    CommittedOutcome::ReadFailed { detail }
                }
            }
        })
    }
}

fn evidence(
    block: &SignedBlock,
    index: u32,
) -> Result<CommittedTransaction, NativePaymentObservationError> {
    let entrypoint = block
        .network_entrypoint_at(index as usize)
        .ok_or(NativePaymentObservationError::CandidateMismatch)?
        .clone();
    let (output_index, _) = block
        .network_execution_output_at(index)
        .ok_or(NativePaymentObservationError::CandidateMismatch)?;
    let output = block
        .execution_outputs()
        .get(output_index as usize)
        .ok_or(NativePaymentObservationError::CandidateMismatch)?
        .clone();
    Ok(CommittedTransaction {
        block_hash: block.hash(),
        entrypoint_hash: entrypoint.hash(),
        entrypoint_proof: block
            .network_input_proof(index)
            .ok_or(NativePaymentObservationError::CandidateMismatch)?,
        entrypoint,
        output_hash: HashOf::new(&output),
        output_proof: block
            .output_proof(output_index)
            .ok_or(NativePaymentObservationError::CandidateMismatch)?,
        output,
    })
}
