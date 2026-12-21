//! Original operation/outcome/receipt/inbox ownership shared by C and JNI projections.

use super::{
    context::{self, ContextError, Operation, OperationKind},
    receiver::ReceiverFailure,
    runtime::{PaymentCall, Recovery, WaitError, WaitOutcome},
};
use iroha_allocation::AllocationBudget;
use iroha_data_model::{account::address::ChainDiscriminantGuard, asset::AssetId};
use iroha_model_base::name::Name;
use iroha_payment::{
    client::{
        NativePaymentError, NativePaymentRecovery, NativePaymentReturnRecovery,
        NativePaymentRunOptions, PaymentCreditStatus, PaymentInbox, PaymentInboxError,
        VerifiedPaymentReceipt, VerifiedPaymentReturn,
    },
    workflow::{
        FileWorkflowStorage, WorkflowBytes, WorkflowBytesError, WorkflowProgressV1,
        WorkflowRunOptions,
    },
};
use norito::json;
use std::{num::NonZeroU16, sync::Arc, time::Duration};

const MAX_OUTPUT_BYTES: usize = 36 * 1024 * 1024;
#[derive(Debug)]
pub(crate) enum Error {
    Context(ContextError),
    Wait(WaitError),
    Bytes(WorkflowBytesError),
    Inbox(PaymentInboxError),
    Json(json::Error),
    Invalid,
}
#[derive(Clone, Copy)]
pub(super) enum Action {
    Submit,
    Resume,
    Recover,
}
#[derive(norito::derive::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct RunOptions {
    observation_timeout_ms: u32,
    poll_interval_ms: u32,
    max_finality_proof_reads: u16,
    retransmit_identical_bytes: bool,
    retry_rejected_step: bool,
}
/// Accepted call keeps the concrete signer/request and original funding context alive.
pub(super) struct Call {
    pub(super) native: Arc<PaymentCall>,
    operation: Arc<Operation>,
}
/// Immutable original receipt; only Rust verification can create it.
pub(super) struct Receipt {
    pub(super) original: Arc<VerifiedPaymentReceipt>,
    pub(super) pool: AllocationBudget,
    pub(super) discriminant: u16,
}
/// Closed failure categories are projections; original errors remain in this owner.
pub(super) enum Failure {
    Payment(NativePaymentError),
    Receiver(ReceiverFailure),
    Cancelled,
}
pub(super) struct LinkedReturn {
    pub(super) original: Arc<VerifiedPaymentReturn>,
    pub(super) pool: AllocationBudget,
    pub(super) discriminant: u16,
}
pub(super) struct Outcome {
    pub(super) linked_return: Option<Arc<LinkedReturn>>,
    pub(super) receipt: Option<Arc<Receipt>>,
    pub(super) carrier: Option<WorkflowProgressV1>,
    pub(super) failure: Option<Box<Failure>>,
    pub(super) pool: AllocationBudget,
}

pub(super) fn start(
    operation: Arc<Operation>,
    action: Action,
    bytes: &[u8],
) -> Result<Arc<Call>, Error> {
    let options: RunOptions = context::bounded_json(bytes).map_err(Error::Context)?;
    if options.observation_timeout_ms == 0
        || options.poll_interval_ms == 0
        || options.max_finality_proof_reads == 0
        || (matches!(action, Action::Resume | Action::Recover) && options.retry_rejected_step)
        || (matches!(action, Action::Recover) && options.retransmit_identical_bytes)
    {
        return Err(Error::Invalid);
    }
    let options = NativePaymentRunOptions {
        workflow: WorkflowRunOptions {
            observation_timeout: Duration::from_millis(options.observation_timeout_ms.into()),
            poll_interval: Duration::from_millis(options.poll_interval_ms.into()),
            retransmit_identical_bytes: options.retransmit_identical_bytes,
            retry_rejected_step: options.retry_rejected_step,
        },
        max_finality_proof_reads: NonZeroU16::new(options.max_finality_proof_reads)
            .expect("checked positive"),
    };
    let original = operation.original.clone();
    let future = Box::pin(async move {
        Ok(match original {
            OperationKind::Payment(original) => {
                let settled = match action {
                    Action::Submit => original.submit(&options).await?,
                    Action::Resume => original.resume(&options).await?,
                    Action::Recover => {
                        return original.recover(&options).await.map(Recovery::from);
                    }
                };
                Recovery::from(NativePaymentRecovery {
                    carrier: Some(settled.carrier),
                    receipt: Some(settled.receipt),
                })
            }
            OperationKind::FullReturn(original) => {
                let settled = match action {
                    Action::Submit => original.submit(&options).await?,
                    Action::Resume => original.resume(&options).await?,
                    Action::Recover => {
                        return original.recover(&options).await.map(Recovery::from);
                    }
                };
                Recovery::from(NativePaymentReturnRecovery {
                    carrier: Some(settled.carrier),
                    receipt: Some(settled.receipt),
                })
            }
        })
    });
    let native = PaymentCall::new(
        future,
        &operation.session.waits,
        operation.session.pool.clone(),
        operation.session.blocking_workers,
    )
    .map_err(Error::Wait)?;
    Ok(Arc::new(Call { native, operation }))
}
pub(super) fn wait(call: &Arc<Call>) -> Result<Arc<Outcome>, Error> {
    let pool = call.operation.session.pool.clone();
    let discriminant = call.operation.session.discriminant;
    let mut linked_return = None;
    let (receipt, carrier, failure) = match call.native.wait().map_err(Error::Wait)? {
        WaitOutcome::Native(Ok(Recovery::Payment { receipt, carrier })) => (
            receipt.map(|original| {
                Arc::new(Receipt {
                    original,
                    pool: pool.clone(),
                    discriminant,
                })
            }),
            carrier,
            None,
        ),
        WaitOutcome::Native(Ok(Recovery::FullReturn { receipt, carrier })) => {
            linked_return = receipt.map(|original| {
                Arc::new(LinkedReturn {
                    original,
                    pool: pool.clone(),
                    discriminant,
                })
            });
            (
                linked_return.as_ref().map(|linked| linked.receipt(false)),
                carrier,
                None,
            )
        }
        WaitOutcome::Native(Err(original)) => {
            (None, None, Some(Box::new(Failure::Payment(original))))
        }
        WaitOutcome::Cancelled => (None, None, Some(Box::new(Failure::Cancelled))),
    };
    Ok(Arc::new(Outcome {
        linked_return,
        receipt,
        carrier,
        failure,
        pool,
    }))
}
impl Outcome {
    pub(super) fn kind(&self) -> Option<&'static str> {
        Some(match self.failure.as_deref()? {
            Failure::Cancelled => "observation_cancelled",
            Failure::Receiver(original) => original.kind(),
            Failure::Payment(NativePaymentError::NewAttemptAuthorizationRequired { .. }) => {
                "new_attempt_authorization_required"
            }
            Failure::Payment(NativePaymentError::InvalidRequest(_)) => "invalid_request",
            Failure::Payment(NativePaymentError::Workflow(_)) => "workflow",
            Failure::Payment(NativePaymentError::Observation { .. }) => "observation",
            Failure::Payment(NativePaymentError::Unresolved { .. }) => "unresolved",
        })
    }
    fn progress(&self) -> Option<&WorkflowProgressV1> {
        match self.failure.as_deref() {
            Some(Failure::Payment(
                NativePaymentError::NewAttemptAuthorizationRequired { progress }
                | NativePaymentError::Observation { progress, .. }
                | NativePaymentError::Unresolved { progress },
            )) => progress.as_deref(),
            Some(Failure::Payment(NativePaymentError::Workflow(original))) => {
                original.progress.as_deref()
            }
            None => self.carrier.as_ref(),
            _ => None,
        }
    }
    pub(super) fn info(&self) -> Result<WorkflowBytes, Error> {
        let value = norito::json!({"failure_kind": (self.kind()), "has_receipt": (self.receipt.is_some()),
            "carrier": (self.progress().map(WorkflowProgressV1::to_json))});
        json_bytes(&value, &self.pool)
    }
}
pub(super) fn json_bytes(
    value: &impl json::JsonSerialize,
    pool: &AllocationBudget,
) -> Result<WorkflowBytes, Error> {
    // This funds the immutable exported backing; model/JSON scratch remains its own
    // bounded constructor obligation, not a whole-process RSS guarantee.
    let bytes = json::to_vec(value).map_err(Error::Json)?;
    WorkflowBytes::copy_from(&bytes, MAX_OUTPUT_BYTES, pool).map_err(Error::Bytes)
}
impl LinkedReturn {
    pub(super) fn receipt(&self, original: bool) -> Arc<Receipt> {
        let receipt = if original {
            self.original.original()
        } else {
            self.original.reverse()
        };
        Arc::new(Receipt {
            original: Arc::new(receipt.clone()),
            pool: self.pool.clone(),
            discriminant: self.discriminant,
        })
    }
    pub(super) fn link(&self) -> Result<WorkflowBytes, Error> {
        let _guard = ChainDiscriminantGuard::enter(self.discriminant);
        json_bytes(self.original.link(), &self.pool)
    }
}
impl Receipt {
    pub(super) fn bytes(&self, projection: u8) -> Result<WorkflowBytes, Error> {
        let _guard = ChainDiscriminantGuard::enter(self.discriminant);
        match projection {
            0 => WorkflowBytes::copy_from(
                self.original.transaction_hash().to_string().as_bytes(),
                128,
                &self.pool,
            )
            .map_err(Error::Bytes),
            1 => json_bytes(self.original.settlement(), &self.pool),
            2 => json_bytes(&self.original.nexus_fee_receipt(), &self.pool),
            3 => WorkflowBytes::encode(self.original.evidence(), MAX_OUTPUT_BYTES, &self.pool)
                .map_err(Error::Bytes),
            _ => Err(Error::Invalid),
        }
    }
}
/// Original receiver-owned durable uniqueness transaction; no managed balance increment follows it.
pub(super) struct Inbox {
    original: PaymentInbox,
    pool: AllocationBudget,
    discriminant: u16,
}
#[derive(norito::derive::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct InboxOptions {
    path: String,
    allocation_budget_bytes: u32,
    account_chain_discriminant: u16,
}
impl Inbox {
    pub(super) fn open(bytes: &[u8]) -> Result<Arc<Self>, Error> {
        let options: InboxOptions = context::bounded_json(bytes).map_err(Error::Context)?;
        if options.path.is_empty()
            || options.path.len() > 4096
            || options.allocation_budget_bytes == 0
            || options.account_chain_discriminant == 0
        {
            return Err(Error::Invalid);
        }
        let pool = AllocationBudget::new(options.allocation_budget_bytes as usize);
        let storage = FileWorkflowStorage::open_or_create(options.path)
            .map_err(|_| Error::Context(ContextError::Unavailable))?;
        let original = PaymentInbox::new(Arc::new(storage)).map_err(Error::Inbox)?;
        Ok(Arc::new(Self {
            original,
            pool,
            discriminant: options.account_chain_discriminant,
        }))
    }
    fn mapping(&self, customer: &[u8], destination: &[u8]) -> Result<(Name, AssetId), Error> {
        if customer.len() > 1024 || destination.len() > 16384 {
            return Err(Error::Invalid);
        }
        let _guard = ChainDiscriminantGuard::enter(self.discriminant);
        Ok((
            std::str::from_utf8(customer)
                .map_err(|_| Error::Invalid)?
                .parse()
                .map_err(|_| Error::Invalid)?,
            std::str::from_utf8(destination)
                .map_err(|_| Error::Invalid)?
                .parse()
                .map_err(|_| Error::Invalid)?,
        ))
    }
    pub(super) fn credit(
        &self,
        receipt: &Receipt,
        customer: &[u8],
        destination: &[u8],
    ) -> Result<u8, Error> {
        let (customer, destination) = self.mapping(customer, destination)?;
        Ok(
            match self
                .original
                .credit(&receipt.original, &customer, &destination)
                .map_err(Error::Inbox)?
            {
                PaymentCreditStatus::Recorded => 0,
                PaymentCreditStatus::AlreadyRecorded {
                    notification_pending: true,
                } => 1,
                PaymentCreditStatus::AlreadyRecorded {
                    notification_pending: false,
                } => 2,
            },
        )
    }
    pub(super) fn notification(
        &self,
        receipt: &Receipt,
        customer: &[u8],
        destination: &[u8],
    ) -> Result<Option<WorkflowBytes>, Error> {
        let (customer, destination) = self.mapping(customer, destination)?;
        self.original
            .pending_notification(&receipt.original, &customer, &destination)
            .map_err(Error::Inbox)?
            .as_ref()
            .map(|entry| {
                WorkflowBytes::encode(entry, MAX_OUTPUT_BYTES, &self.pool).map_err(Error::Bytes)
            })
            .transpose()
    }
    pub(super) fn acknowledge(
        &self,
        receipt: &Receipt,
        customer: &[u8],
        destination: &[u8],
    ) -> Result<(), Error> {
        let (customer, destination) = self.mapping(customer, destination)?;
        self.original
            .acknowledge_notification(&receipt.original, &customer, &destination)
            .map_err(Error::Inbox)
    }
}

/// Exercise the original wait and projection with a local result and no transport.
#[cfg(test)]
pub(super) fn wait_recovered(operation: Arc<Operation>, result: Recovery) -> Arc<Outcome> {
    let native = PaymentCall::new(
        Box::pin(async move { Ok(result) }),
        &operation.session.waits,
        operation.session.pool.clone(),
        operation.session.blocking_workers,
    )
    .unwrap();
    let call = Arc::new(Call { native, operation });
    let outcome = wait(&call).unwrap();
    assert!(matches!(wait(&call), Err(Error::Wait(WaitError::Consumed))));
    outcome
}
