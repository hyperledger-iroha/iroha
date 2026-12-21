//! Mobile account authorization and single-attempt dispatch of journaled payments.

use http::{Method, Response, StatusCode, header};
use iroha_data_model::{
    isi::{SettleAtomic, SettlementInstructionBox},
    transaction::{FeePaymentIntent, TransactionBuilder, TransactionPayload},
};
use iroha_torii_shared::route_catalog;

use super::{MobileAccount, http::Incompatible};
use crate::{
    client::{
        sign::{check_transaction_binding, sign_transaction},
        workflow_ledger::{
            decode_signed, decode_unsigned, signed_step, signing_failure, verified_identity_of,
        },
    },
    media::{ACCEPT_NORITO_PREFERRED, APPLICATION_NORITO},
    transaction_dispatch_error::{
        self, DefiniteDispatchResult, TRANSACTION_SUBMISSION_RESPONSE_MAX_BYTES,
        TransactionDispatchOutcomeUnknownIdentity as DispatchIdentity,
    },
    workflow::{
        CommittedOutcome, DispatchOutcome, SignedStepTransaction, StepFailure,
        TransactionIdentityV1, WorkflowAccount, WorkflowBindingV1, WorkflowErrorCode,
        WorkflowFuture, WorkflowLedger,
    },
};

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(in crate::mobile) use tests::{account, capabilities, intent};

impl MobileAccount {
    pub(super) fn prepare(
        &self,
        intent: &SettleAtomic,
        fee: &FeePaymentIntent,
    ) -> Result<TransactionPayload, StepFailure> {
        if intent.network_id != self.network_id || intent.settlement_id.owner() != &self.authority {
            return Err(StepFailure::new(
                WorkflowErrorCode::BindingMismatch,
                "payment intent differs from the bound network or authority",
            ));
        }
        // The SDK defaults to the model's ordinary lifetime and no nonce.
        // Only construction applies defaults. Signing consumes the journaled payload unchanged.
        TransactionBuilder::new(self.network_id, self.authority.clone(), fee.clone())
            .with_instructions([SettlementInstructionBox::Atomic(intent.clone())])
            .into_payload()
            .map_err(|error| StepFailure::new(WorkflowErrorCode::InvalidInput, error.to_string()))
    }

    fn submission_identity(
        &self,
        bytes: &[u8],
        identity: &TransactionIdentityV1,
    ) -> Result<DispatchIdentity, StepFailure> {
        let transaction = decode_signed(bytes)?;
        check_transaction_binding(
            self.network_id,
            &self.authority,
            &self.key_pair,
            transaction.payload(),
        )
        .map_err(|error| signing_failure(&error))?;
        if &verified_identity_of(&transaction)? != identity {
            return Err(StepFailure::new(
                WorkflowErrorCode::BindingMismatch,
                "payment dispatch identity differs from its signed bytes",
            ));
        }
        // The fallible identity check above has filled this transaction's hash memo.
        Ok(DispatchIdentity::for_transaction(&transaction))
    }
}

impl WorkflowAccount for MobileAccount {
    fn binding(&self) -> WorkflowBindingV1 {
        self.binding.clone()
    }

    fn sign<'a>(
        &'a self,
        unsigned_payload: &'a [u8],
    ) -> WorkflowFuture<'a, Result<SignedStepTransaction, StepFailure>> {
        Box::pin(async move {
            let payload = decode_unsigned(unsigned_payload)?;
            let transaction =
                sign_transaction(self.network_id, &self.authority, &self.key_pair, payload)
                    .map_err(|error| signing_failure(&error))?;
            signed_step(&transaction)
        })
    }

    fn identify(&self, bytes: &[u8]) -> Result<TransactionIdentityV1, StepFailure> {
        let transaction = decode_signed(bytes)?;
        verified_identity_of(&transaction)
    }
}

impl WorkflowLedger for MobileAccount {
    fn prepare_dispatch<'a>(
        &'a self,
        signed_transaction: &'a [u8],
        identity: &'a TransactionIdentityV1,
    ) -> WorkflowFuture<'a, Result<WorkflowFuture<'a, DispatchOutcome>, StepFailure>> {
        Box::pin(async move {
            let expected = self.submission_identity(signed_transaction, identity)?;
            self.http.ensure_compatible(true).await.map_err(|error| {
                let code = if error.downcast_ref::<Incompatible>().is_some() {
                    WorkflowErrorCode::UnsupportedOperation
                } else {
                    WorkflowErrorCode::LocalResourceUnavailable
                };
                StepFailure::new(code, format!("{error:#}"))
            })?;
            let request = self
                .http
                .request(Method::POST, route_catalog::pipeline::TRANSACTION.path())
                .and_then(|request| {
                    Ok(request
                        .header(header::CONTENT_TYPE, APPLICATION_NORITO)
                        .header(header::ACCEPT, ACCEPT_NORITO_PREFERRED)
                        .body(signed_transaction.to_vec())
                        .build()?)
                })
                .map_err(|error| {
                    StepFailure::new(WorkflowErrorCode::InvalidInput, error.to_string())
                })?;

            // A lost journal compare-and-swap drops this future without sending.
            // Once polled, a transport or body-read failure cannot prove refusal.
            let send: WorkflowFuture<'a, DispatchOutcome> = Box::pin(async move {
                match self
                    .http
                    .send(request, TRANSACTION_SUBMISSION_RESPONSE_MAX_BYTES)
                    .await
                {
                    Ok(response) => submission_outcome(&response, &expected),
                    Err(error) => DispatchOutcome::Ambiguous {
                        detail: format!("{error:#}"),
                    },
                }
            });
            Ok(send)
        })
    }

    fn dispatch<'a>(
        &'a self,
        signed_transaction: &'a [u8],
        identity: &'a TransactionIdentityV1,
    ) -> WorkflowFuture<'a, DispatchOutcome> {
        Box::pin(async move {
            match self.prepare_dispatch(signed_transaction, identity).await {
                Ok(send) => send.await,
                Err(StepFailure { code, detail }) => DispatchOutcome::NotAdmitted { code, detail },
            }
        })
    }

    fn committed_outcome<'a>(
        &'a self,
        _: &'a TransactionIdentityV1,
    ) -> WorkflowFuture<'a, CommittedOutcome> {
        Box::pin(async {
            CommittedOutcome::ReadFailed {
                detail: "payment finality requires the native payment verifier".into(),
            }
        })
    }
}

fn submission_outcome(
    response: &Response<Vec<u8>>,
    expected: &DispatchIdentity,
) -> DispatchOutcome {
    if response.body().len() > TRANSACTION_SUBMISSION_RESPONSE_MAX_BYTES {
        return DispatchOutcome::Ambiguous {
            detail: "transaction response exceeds the submission limit".into(),
        };
    }
    match transaction_dispatch_error::classify(response, expected) {
        Ok(Some(_)) => {
            return DispatchOutcome::Ambiguous {
                detail: "Torii reported an unknown transaction admission outcome".into(),
            };
        }
        Err(detail) => return DispatchOutcome::Ambiguous { detail },
        Ok(None) => {}
    }
    if matches!(response.status(), StatusCode::OK | StatusCode::ACCEPTED) {
        return DispatchOutcome::Accepted;
    }
    let detail = format!("transaction submission returned HTTP {}", response.status());
    match transaction_dispatch_error::classify_definite(response) {
        Some(DefiniteDispatchResult::AlreadyKnown) => DispatchOutcome::AlreadyKnown,
        Some(DefiniteDispatchResult::Refused) => DispatchOutcome::Refused { detail },
        Some(DefiniteDispatchResult::Deferred) => DispatchOutcome::NotAdmitted {
            code: WorkflowErrorCode::LocalResourceUnavailable,
            detail,
        },
        None => DispatchOutcome::Ambiguous { detail },
    }
}
