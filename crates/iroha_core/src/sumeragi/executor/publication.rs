//! Preserve the State publisher's original unfinished resource owner across the worker boundary.
use super::PublicationError;
use crate::state::storage_transactions::{MembershipAdmissionError, TransactionsBlockError};
use crate::sumeragi::driver::traits::PublicationDeferral;

pub(crate) fn original_refusal(error: TransactionsBlockError) -> PublicationError {
    if cfg!(all(test, sumeragi_core_mutation = "HC63")) {
        return PublicationError::Retryable(error.to_string());
    }
    let original = match error {
        TransactionsBlockError::ExecutionDeferred(original) => {
            PublicationDeferral::Execution(original)
        }
        TransactionsBlockError::CaptureDeferred(original) => {
            PublicationDeferral::StateCapture(original)
        }
        TransactionsBlockError::CheckpointDeferred(original) => {
            PublicationDeferral::Checkpoint(original)
        }
        TransactionsBlockError::CheckpointReadDeferred(original) => {
            PublicationDeferral::CheckpointRead(original)
        }
        TransactionsBlockError::BlockHashesBusy(wait) => PublicationDeferral::BlockHashesBusy(wait),
        TransactionsBlockError::PublicationBusy(wait) => PublicationDeferral::PublicationBusy(wait),
        TransactionsBlockError::MembershipAdmission(MembershipAdmissionError::Busy(wait)) => {
            PublicationDeferral::MembershipBusy(wait)
        }
        error => return original_recovery(error),
    };
    PublicationError::Deferred(original)
}

/// Keep the State publisher's terminal outcome and its original diagnostic.
pub(super) fn original_recovery(error: TransactionsBlockError) -> PublicationError {
    let diagnostic = match error {
        TransactionsBlockError::CheckpointIntegrity(original) => original,
        original => original.to_string(),
    };
    PublicationError::RecoveryRequired(diagnostic)
}

#[cfg(test)]
mod capture_refusal_tests;
#[cfg(test)]
mod checkpoint_refusal_tests;
#[cfg(test)]
mod tests;
