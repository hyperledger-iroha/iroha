//! Bind the shared native payment engine to the SDK's configured signer and transport.
use super::{
    AccountClient, AccountTransactionDraft, AccountWorkflowContext, FileNativePaymentFinality,
    NativePaymentError, NativePaymentObservationError, NativePaymentOperation,
    NativePaymentRequest, NativePaymentReturnOperation, NativePaymentReturnRequest,
    NativePaymentSession,
};
use crate::{
    query::QueryError,
    workflow::{StepFailure, WorkflowFuture, WorkflowId, WorkflowStorage},
};
use iroha_crypto::HashOf;
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    block::consensus::SumeragiRootScope,
    executor::ValidationFail,
    isi::{SettleAtomic, SettlementInstructionBox},
    query::{
        error::{FindError, QueryExecutionFail},
        settlement::FindSettlementReceiptById,
    },
    sumeragi_finality::SumeragiFinalityVerifier,
    transaction::{FeePaymentIntent, SignedTransaction, TransactionPayload},
};
use iroha_payment::client::{
    CarrierLocation, PaymentAccount, PaymentBackend, PaymentLocator, PaymentProof, PaymentSource,
};
use std::{num::NonZeroU64, sync::Arc};

#[cfg(test)]
mod online_tests;

impl PaymentBackend for AccountWorkflowContext {
    fn network_id(&self) -> &NetworkId {
        self.account.network_id()
    }
    fn authority(&self) -> &AccountId {
        self.account.authority()
    }
    fn chain(&self) -> &str {
        self.account.client().chain.as_ref()
    }

    fn prepare(
        &self,
        intent: &SettleAtomic,
        fee: &FeePaymentIntent,
    ) -> Result<TransactionPayload, StepFailure> {
        let draft = AccountTransactionDraft::new(
            vec![iroha_data_model::isi::InstructionBox::from(
                SettlementInstructionBox::Atomic(intent.clone()),
            )],
            fee.clone(),
            Default::default(),
        );
        self.account
            .prepare_transaction(draft)
            .map_err(|error| super::workflow_ledger::signing_failure(&error))
    }
}

impl PaymentSource for AccountWorkflowContext {
    fn settlement<'a>(
        &'a self,
        id: &'a iroha_data_model::isi::SettlementId,
    ) -> WorkflowFuture<'a, Result<Option<PaymentLocator>, NativePaymentObservationError>> {
        Box::pin(async move {
            match self
                .account
                .query_single(FindSettlementReceiptById::new(id.clone()))
                .await
            {
                Ok(receipt) => Ok(Some(PaymentLocator {
                    height: receipt.block_height,
                    block_hash: receipt.block_hash,
                })),
                Err(QueryError::Validation(ValidationFail::QueryFailed(
                    QueryExecutionFail::Find(FindError::SettlementReceipt(missing)),
                ))) if &missing == id => Ok(None),
                Err(error) => Err(error.into()),
            }
        })
    }
    fn carrier(
        &self,
        hash: HashOf<SignedTransaction>,
    ) -> WorkflowFuture<'_, Result<CarrierLocation, NativePaymentObservationError>> {
        Box::pin(async move {
            let response = self
                .account
                .client()
                .fetch_transaction_status_response_global(hash)
                .await
                .map_err(NativePaymentObservationError::Transport)?;
            let Some(response) = response else {
                return Ok(CarrierLocation::Absent);
            };
            super::validate_global_pipeline_status_response(&response, hash)
                .map_err(NativePaymentObservationError::Transport)?;
            // Every status, including Applied, Rejected and Expired, selects a candidate only.
            Ok(CarrierLocation::Observed(response.status.block_height))
        })
    }
    fn proof(
        &self,
        height: NonZeroU64,
    ) -> WorkflowFuture<'_, Result<PaymentProof, NativePaymentObservationError>> {
        Box::pin(async move {
            self.account
                .client()
                .read_sumeragi_finality_proof_response_async(height, SumeragiRootScope::Global)
                .await
                .map(|response| {
                    let deadline = response.client.clone();
                    PaymentProof::new(
                        height,
                        move || response.decode_envelope(),
                        move || deadline.ensure_activation_evidence_deadline(),
                    )
                })
                .map_err(NativePaymentObservationError::Transport)
        })
    }
}

impl AccountClient {
    fn payment_account(&self) -> Result<PaymentAccount, NativePaymentError> {
        Ok(PaymentAccount::new(AccountWorkflowContext::new(
            self.clone(),
        )?))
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
        self.payment_account()?.native_payment_workflow_id(request)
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
        self.payment_account()?
            .native_payment(request, storage, finality, verifier)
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
        self.payment_account()?
            .native_payment_with_session(request, storage, finality, session)
    }

    /// Prepare a full or partial return on a shared, independently authenticated prefix.
    /// # Errors
    /// The receiver, session, workflow storage or finality binding is invalid.
    pub fn native_payment_return_with_session(
        &self,
        request: impl Into<NativePaymentReturnRequest>,
        storage: Arc<dyn WorkflowStorage>,
        finality: Arc<FileNativePaymentFinality>,
        session: NativePaymentSession,
    ) -> Result<NativePaymentReturnOperation, NativePaymentError> {
        self.payment_account()?
            .native_payment_return_with_session(request, storage, finality, session)
    }

    /// Bind a full or partial return to the receiver's account, durable storage and independent finality root.
    /// # Errors
    /// Account is not the original receiver, trust differs, or storage/request is invalid.
    pub fn native_payment_return(
        &self,
        request: impl Into<NativePaymentReturnRequest>,
        storage: Arc<dyn WorkflowStorage>,
        finality: Arc<FileNativePaymentFinality>,
        verifier: SumeragiFinalityVerifier,
    ) -> Result<NativePaymentReturnOperation, NativePaymentError> {
        self.payment_account()?
            .native_payment_return(request, storage, finality, verifier)
    }
}
