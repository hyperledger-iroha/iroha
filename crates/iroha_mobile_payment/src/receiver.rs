//! Receiver-only proof continuity and exact successful receipt verification.

use super::{
    context::{self, ContextError},
    outcomes::{Failure, Outcome, Receipt},
};
use iroha_allocation::AllocationBudget;
use iroha_crypto::HashOf;
use iroha_data_model::{
    account::address::ChainDiscriminantGuard,
    block::consensus::SumeragiRootScope,
    isi::SettleAtomic,
    sumeragi_finality::{
        FinalityReadError, MAX_SIGNED_GENESIS_BYTES_V1, SumeragiFinalityProof,
        SumeragiFinalityVerifier, VerifiedSumeragiBlock, authenticate_signed_genesis_v1,
    },
    transaction::SignedTransaction,
};
use iroha_payment::{
    client::{PaymentReceiptVerificationError, VerifiedPaymentReceipt},
    workflow::{WorkflowBytes, WorkflowBytesError},
};
use std::sync::{Arc, Mutex, TryLockError};

const MAX_PROOF_BYTES: usize = 36 * 1024 * 1024;
#[derive(Debug)]
pub(super) enum ReceiverFailure {
    Finality(FinalityReadError),
    Receipt(PaymentReceiptVerificationError),
    Bytes(WorkflowBytesError),
    NoAuthenticatedBlock,
    Busy,
    Poisoned,
    InvalidSize,
}
impl ReceiverFailure {
    pub(super) fn kind(&self) -> &'static str {
        match self {
            Self::Finality(
                FinalityReadError::DecodeResource(_)
                | FinalityReadError::ScratchLimit(_)
                | FinalityReadError::Allocator(_),
            ) => "local_unavailable",
            Self::Finality(_) => "finality_rejected",
            Self::Receipt(PaymentReceiptVerificationError::IntentEncoding(_)) => {
                "local_unavailable"
            }
            Self::Receipt(_) => "receipt_verification_failed",
            Self::Bytes(original) => {
                let _ = original;
                "local_unavailable"
            }
            Self::NoAuthenticatedBlock => "no_authenticated_block",
            Self::Busy | Self::Poisoned => "local_unavailable",
            Self::InvalidSize => "invalid_input_size",
        }
    }
}
struct State {
    verifier: SumeragiFinalityVerifier,
    latest: Option<VerifiedSumeragiBlock>,
}
pub(super) struct Receiver {
    state: Mutex<State>,
    intent: SettleAtomic,
    expected: Option<HashOf<SignedTransaction>>,
    pool: AllocationBudget,
    discriminant: u16,
}
#[derive(norito::derive::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct Options {
    expected_transaction_hash: Option<HashOf<SignedTransaction>>,
    allocation_budget_bytes: u32,
    account_chain_discriminant: u16,
}
impl Receiver {
    pub(super) fn open(
        options: &[u8],
        genesis: &[u8],
        pins: &[u8],
        intent: &[u8],
    ) -> Result<Arc<Self>, ContextError> {
        let options: Options = context::bounded_json(options)?;
        if options.allocation_budget_bytes == 0
            || options.account_chain_discriminant == 0
            || genesis.is_empty()
            || genesis.len() > MAX_SIGNED_GENESIS_BYTES_V1
        {
            return Err(ContextError::Invalid);
        }
        let _guard = ChainDiscriminantGuard::enter(options.account_chain_discriminant);
        let pins = context::original_pins(pins)?;
        let intent: SettleAtomic = context::bounded_json(intent)?;
        intent.validate().map_err(|_| ContextError::Invalid)?;
        if intent.network_id != pins.network_id {
            return Err(ContextError::Invalid);
        }
        let genesis = authenticate_signed_genesis_v1(genesis, &pins)
            .map_err(|original| ContextError::Finality(Box::new(original)))?;
        let mut verifier = SumeragiFinalityVerifier::new(
            genesis.block(),
            &pins.chain_id,
            genesis.validators().to_vec(),
        )
        .map_err(|_| ContextError::Invalid)?;
        if verifier.root_scope() != SumeragiRootScope::Global {
            return Err(ContextError::Invalid);
        }
        verifier.retain_recent_decisions(3);
        Ok(Arc::new(Self {
            state: Mutex::new(State {
                verifier,
                latest: None,
            }),
            intent,
            expected: options.expected_transaction_hash,
            pool: AllocationBudget::new(options.allocation_budget_bytes as usize),
            discriminant: options.account_chain_discriminant,
        }))
    }
    fn snapshot(&self, bytes: &[u8]) -> Result<WorkflowBytes, ReceiverFailure> {
        if bytes.is_empty() || bytes.len() > MAX_PROOF_BYTES {
            return Err(ReceiverFailure::InvalidSize);
        }
        WorkflowBytes::copy_from(bytes, MAX_PROOF_BYTES, &self.pool).map_err(ReceiverFailure::Bytes)
    }
    fn outcome(&self, result: Result<Option<Arc<Receipt>>, ReceiverFailure>) -> Arc<Outcome> {
        let (receipt, failure) = match result {
            Ok(receipt) => (receipt, None),
            Err(original) => (None, Some(Box::new(Failure::Receiver(original)))),
        };
        Arc::new(Outcome {
            linked_return: None,
            receipt,
            carrier: None,
            failure,
            pool: self.pool.clone(),
        })
    }
    /// One exact proof per awaited caller invocation; progress never resets after a local refusal.
    pub(super) fn verify_next(&self, bytes: &[u8]) -> Arc<Outcome> {
        self.outcome((|| {
            let bytes = self.snapshot(bytes)?;
            let mut state = self.state.try_lock().map_err(|error| match error {
                TryLockError::WouldBlock => ReceiverFailure::Busy,
                TryLockError::Poisoned(_) => ReceiverFailure::Poisoned,
            })?;
            let proof: SumeragiFinalityProof =
                norito::core::classify_decode_attempt(|| norito::decode_canonical(bytes.as_ref()))
                    .map_err(FinalityReadError::from)
                    .map_err(ReceiverFailure::Finality)?;
            state.latest = Some(
                state
                    .verifier
                    .verify(&proof)
                    .map_err(ReceiverFailure::Finality)?,
            );
            state.verifier.retain_recent_decisions(3);
            Ok(None)
        })())
    }
    pub(super) fn receipt(&self, bytes: &[u8]) -> Arc<Outcome> {
        self.outcome((|| {
            let bytes = self.snapshot(bytes)?;
            let state = self.state.try_lock().map_err(|error| match error {
                TryLockError::WouldBlock => ReceiverFailure::Busy,
                TryLockError::Poisoned(_) => ReceiverFailure::Poisoned,
            })?;
            let block = state
                .latest
                .as_ref()
                .ok_or(ReceiverFailure::NoAuthenticatedBlock)?;
            let evidence =
                norito::core::classify_decode_attempt(|| norito::decode_canonical(bytes.as_ref()))
                    .map_err(FinalityReadError::from)
                    .map_err(ReceiverFailure::Finality)?;
            let receipt = match self.expected {
                Some(hash) => VerifiedPaymentReceipt::verify(
                    block,
                    self.intent.network_id,
                    hash,
                    &self.intent,
                    evidence,
                ),
                None => VerifiedPaymentReceipt::verify_recovered(
                    block,
                    self.intent.network_id,
                    &self.intent,
                    evidence,
                ),
            }
            .map_err(ReceiverFailure::Receipt)?;
            Ok(Some(Arc::new(Receipt {
                original: Arc::new(receipt),
                pool: self.pool.clone(),
                discriminant: self.discriminant,
            })))
        })())
    }
}

#[cfg(test)]
mod tests;
