//! Payment account bindings, durable operations and verified business outcomes.
use eyre::Result;
use iroha_data_model::sumeragi_finality::SumeragiFinalityCheckpoint;
use std::{sync::Arc, time::Duration};
use thiserror::Error;
mod native_payment;
mod native_worker;
pub mod sign;
pub mod workflow_ledger;
pub use native_worker::{
    NativeWorkerCommand, NativeWorkerCommandDrain, NativeWorkerError, native_worker_command_scope,
    run_native_worker,
};
mod payment_inbox;
mod payment_return;
mod verified_payment;
pub use native_payment::{
    CarrierLocation, PaymentAccount, PaymentBackend, PaymentLocator, PaymentProof, PaymentSource,
};
pub use native_payment::{
    FileNativePaymentFinality, MAX_NATIVE_PAYMENT_FINALITY_BYTES, NativePaymentError,
    NativePaymentFinalityStorageError, NativePaymentObservationError, NativePaymentOperation,
    NativePaymentRecovery, NativePaymentRequest, NativePaymentRunOptions, NativePaymentSession,
    NativePaymentSettlement,
};
pub use payment_inbox::{PaymentCreditEntry, PaymentCreditStatus, PaymentInbox, PaymentInboxError};
pub use payment_return::{
    NativePaymentFullReturnRequest, NativePaymentPartialReturnLink,
    NativePaymentPartialReturnRequest, NativePaymentReturnLink, NativePaymentReturnOperation,
    NativePaymentReturnRecovery, NativePaymentReturnRequest, NativePaymentReturnSettlement,
    VerifiedPaymentReturn,
};
pub use verified_payment::{PaymentReceiptVerificationError, VerifiedPaymentReceipt};
/// Default timeout used by the explicit transaction-wait helper.
pub const DEFAULT_TRANSACTION_WAIT_TIMEOUT: Duration = Duration::from_secs(30);
/// Default poll interval used by the explicit transaction-wait helper.
pub const DEFAULT_TRANSACTION_WAIT_POLL_INTERVAL: Duration = Duration::from_millis(500);

/// Failure to bind an immutable authority context to a client configuration.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum AuthorityContextError {
    /// A default HTTP header name is not syntactically valid.
    #[error("client configuration contains an invalid HTTP header name")]
    InvalidHeaderName,
    /// A default HTTP header value is not syntactically valid.
    #[error("client configuration contains an invalid value for HTTP header `{name}`")]
    InvalidHeaderValue {
        /// Validated header name; values are never included in diagnostics.
        name: String,
    },
    /// Case-equivalent header names would create ambiguous HTTP credentials.
    #[error("client configuration repeats HTTP header `{name}`")]
    DuplicateHeader {
        /// Canonical lowercase header name.
        name: String,
    },
    /// Zero is not a valid address-formatting discriminant.
    #[error("account address discriminant must be nonzero")]
    InvalidAddressDiscriminant,
    /// Torii endpoints must use HTTP or HTTPS.
    #[error("Torii endpoint scheme `{scheme}` is not supported")]
    UnsupportedEndpointScheme {
        /// Rejected URL scheme.
        scheme: String,
    },
    /// The Torii endpoint omitted its network host.
    #[error("Torii endpoint must include a host")]
    MissingEndpointHost,
    /// User information in a URL could escape the SDK's explicit authentication boundary.
    #[error("Torii endpoint must not contain embedded credentials")]
    EmbeddedEndpointCredentials,
    /// Query and fragment components do not belong in a reusable API base URL.
    #[error("Torii endpoint must not contain a query or fragment")]
    EndpointHasQueryOrFragment,
    /// The selected local HTTP transport policy rejects this endpoint.
    #[error(
        "direct_loopback HTTP policy requires cleartext localhost, 127/8, or ::1 without URL credentials or fragments"
    )]
    DirectLoopbackEndpoint,
    /// The configured signing key must control the configured account.
    #[error("account authority does not match the configured signing key")]
    AccountSigningKeyMismatch,
    /// A multisignature account context must be bound by one of its members.
    #[error("configured signing key is not a member of the account multisignature policy")]
    AccountSigningKeyNotMultisigMember,
    /// The configured multisig policy is missing for a multisig account, present for a
    /// single-key account, or does not bind the account.
    #[error("configured multisignature policy does not bind the account authority")]
    AccountMultisigPolicyMismatch,
}

// Advance only a private candidate. Both payment observers keep the cursor
// unpublished until durable custody accepts this exact checkpoint. A fresh
// successor supplies both results from its own authenticated graph. A same-height
// replacement must verify its own certificate. An enclosing decoder keeps both
// original verification passes, including cumulative charges and refusals.
/// Verify a decision and export its checkpoint using the same authenticated evidence.
///
/// # Errors
/// Returns the verifier or export error. Discard the private candidate on failure.
pub fn verify_and_checkpoint(
    candidate: &mut iroha_data_model::sumeragi_finality::SumeragiFinalityVerifier,
    proof: iroha_data_model::sumeragi_finality::SumeragiFinalityProof,
) -> Result<
    (
        iroha_data_model::sumeragi_finality::VerifiedSumeragiBlock,
        SumeragiFinalityCheckpoint,
    ),
    iroha_data_model::sumeragi_finality::FinalityReadError,
> {
    let retained = candidate.authenticated_height() == Some(proof.height());
    if retained || norito::core::decode_limits_active() {
        let block = if retained {
            candidate.verify_retained_decision(&proof)?
        } else {
            candidate.verify(&proof)?
        };
        return Ok((block, candidate.export_checkpoint(&proof)?));
    }

    let witness = candidate.verify_checkpoint_witness(&proof)?;
    drop(proof);
    // Export must borrow this witness's original proof while it is alive.
    // The verifier retains only a weak reference, so the graph can move out.
    let checkpoint = candidate.export_checkpoint(witness.proof())?;
    Ok((Arc::unwrap_or_clone(witness).into_verified(), checkpoint))
}
