//! Linked full and partial returns through the existing native payment operation.

use super::{
    FileNativePaymentFinality, NativePaymentError, NativePaymentObservationError,
    NativePaymentOperation, NativePaymentRequest, NativePaymentRunOptions, PaymentAccount,
    VerifiedPaymentReceipt,
};
use crate::workflow::{WorkflowProgressV1, WorkflowStorage};
pub use iroha_data_model::isi::{NativePaymentPartialReturnLink, NativePaymentReturnLink};
use iroha_data_model::{
    asset::AssetBalanceScope,
    isi::{
        AtomicSettlementEscrows, AtomicSettlementMovement, AtomicSettlementMovements, SettleAtomic,
        SettlementDetails, SettlementId,
    },
    sumeragi_finality::SumeragiFinalityVerifier,
    transaction::{FeePaymentIntent, TransactionEntrypoint},
};
use iroha_model_base::metadata::Metadata;
use iroha_primitives::{json::Json, numeric::Quantity};
use std::{num::NonZeroU64, sync::Arc};

/// A full reverse payment derived from an independently verified original.
#[derive(Clone, Debug)]
pub struct NativePaymentFullReturnRequest(NativePaymentReturnRequest);

impl NativePaymentFullReturnRequest {
    /// Reverse the exact original Global bucket direction and full principal.
    /// The return has its own expiry and exact fee authorization.
    /// # Errors
    /// Original is not one Global payment, encoding fails, or return fees are unsupported.
    pub fn new(
        original: VerifiedPaymentReceipt,
        expiry_height: NonZeroU64,
        fee_payment: FeePaymentIntent,
    ) -> Result<Self, NativePaymentError> {
        NativePaymentReturnRequest::prepare(original, None, expiry_height, fee_payment).map(Self)
    }
}

/// One separately authorized partial reverse payment.
///
/// Persist the part number with the original receipt and the reviewed terms. Gateways
/// must reuse that number for the same return, even after an uncertain submission.
#[derive(Clone, Debug)]
pub struct NativePaymentPartialReturnRequest(NativePaymentReturnRequest);

impl NativePaymentPartialReturnRequest {
    /// Return a positive amount smaller than the original principal.
    ///
    /// The receiver's signed instruction commits to the part number and exact quantity.
    /// Consensus checks the remaining principal when the transaction executes.
    /// # Errors
    /// Invalid original, amount, fee authorization or canonical encoding.
    pub fn new(
        original: VerifiedPaymentReceipt,
        part: NonZeroU64,
        quantity: Quantity,
        expiry_height: NonZeroU64,
        fee_payment: FeePaymentIntent,
    ) -> Result<Self, NativePaymentError> {
        NativePaymentReturnRequest::prepare(
            original,
            Some((part, quantity)),
            expiry_height,
            fee_payment,
        )
        .map(Self)
    }
}

impl std::ops::Deref for NativePaymentFullReturnRequest {
    type Target = NativePaymentReturnRequest;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::Deref for NativePaymentPartialReturnRequest {
    type Target = NativePaymentReturnRequest;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl From<NativePaymentFullReturnRequest> for NativePaymentReturnRequest {
    fn from(request: NativePaymentFullReturnRequest) -> Self {
        request.0
    }
}

impl From<NativePaymentPartialReturnRequest> for NativePaymentReturnRequest {
    fn from(request: NativePaymentPartialReturnRequest) -> Self {
        request.0
    }
}

/// Reviewed reverse terms built by a full or partial return request.
#[derive(Clone, Debug)]
pub struct NativePaymentReturnRequest {
    original: VerifiedPaymentReceipt,
    payment: NativePaymentRequest,
    link: NativePaymentReturnLink,
}

impl NativePaymentReturnRequest {
    fn prepare(
        original: VerifiedPaymentReceipt,
        partial: Option<(NonZeroU64, Quantity)>,
        expiry_height: NonZeroU64,
        fee_payment: FeePaymentIntent,
    ) -> Result<Self, NativePaymentError> {
        let SettlementDetails::Atomic(details) = &original.settlement().details else {
            return Err(NativePaymentError::InvalidRequest(
                "linked return requires an atomic original",
            ));
        };
        let [movement] = details.movements.as_slice() else {
            return Err(NativePaymentError::InvalidRequest(
                "linked return requires one original movement",
            ));
        };
        if !details.escrow_ids.is_empty()
            || original.settlement().authority != *original.settlement_id().owner()
            || original.settlement().metadata.iter().any(|(key, _)| {
                matches!(
                    key.as_ref(),
                    "native_payment_full_return" | "native_payment_partial_return"
                )
            })
            || movement.source.account() != original.settlement_id().owner()
            || movement.source.scope() != &AssetBalanceScope::Global
            || movement.destination.scope() != &AssetBalanceScope::Global
        {
            return Err(NativePaymentError::InvalidRequest(
                "linked return requires a directly authorized original Global payment",
            ));
        }
        let link = NativePaymentReturnLink {
            network: original.network(),
            original_settlement_id: original.settlement_id().clone(),
            original_transaction: original.transaction_hash(),
            original_intent_hash: details.intent_hash,
        };
        let mut metadata = Metadata::default();
        let (part, quantity) = if let Some((part, quantity)) = partial {
            if quantity.is_zero() || quantity >= movement.quantity {
                return Err(NativePaymentError::InvalidRequest(
                    "partial return must be positive and smaller than the original payment",
                ));
            }
            metadata.insert(
                "native_payment_partial_return"
                    .parse()
                    .expect("fixed metadata name"),
                Json::new(NativePaymentPartialReturnLink {
                    original: link.clone(),
                    part,
                }),
            );
            (Some(part), quantity)
        } else {
            metadata.insert(
                "native_payment_full_return"
                    .parse()
                    .expect("fixed metadata name"),
                Json::new(link.clone()),
            );
            (None, movement.quantity.clone())
        };
        let settlement_id = link
            .settlement_id(movement.destination.account().clone(), part)
            .map_err(NativePaymentObservationError::Encoding)?;
        let intent = SettleAtomic::new(
            original.network(),
            settlement_id,
            AtomicSettlementMovements::try_from(vec![AtomicSettlementMovement {
                source: movement.destination.clone(),
                recipient: movement.source.account().clone(),
                quantity,
            }])
            .map_err(NativePaymentError::InvalidRequest)?,
            AtomicSettlementEscrows::empty(),
            expiry_height,
            metadata,
        );
        let payment = NativePaymentRequest::new(intent, fee_payment)?;
        Ok(Self {
            original,
            payment,
            link,
        })
    }

    /// Open the reverse payment's dedicated encrypted finality record.
    /// # Errors
    /// See [`NativePaymentRequest::open_finality`].
    pub fn open_finality(
        &self,
        root: impl AsRef<std::path::Path>,
        key: &[u8; 32],
    ) -> Result<Arc<FileNativePaymentFinality>, super::NativePaymentFinalityStorageError> {
        self.payment.open_finality(root, key)
    }

    /// Canonical receiver-owned identity to review before authorization or submission.
    #[must_use]
    pub fn settlement_id(&self) -> &SettlementId {
        &self.payment.intent().settlement_id
    }
    /// Exact reverse payment terms and fee authorization.
    #[must_use]
    pub const fn payment(&self) -> &NativePaymentRequest {
        &self.payment
    }
    /// Exact signed relationship with the original successful payment.
    #[must_use]
    pub const fn link(&self) -> &NativePaymentReturnLink {
        &self.link
    }
    /// Original verified settlement, unchanged by the reverse lifecycle.
    #[must_use]
    pub const fn original(&self) -> &VerifiedPaymentReceipt {
        &self.original
    }

    /// Bind an independently verified reverse receipt to this exact return request.
    /// # Errors
    /// Changed original link, principal, buckets, identity, signed terms or fee authorization.
    pub fn verify_return(
        &self,
        reverse: VerifiedPaymentReceipt,
    ) -> Result<VerifiedPaymentReturn, NativePaymentError> {
        let SettlementDetails::Atomic(details) = &reverse.settlement().details else {
            return Err(NativePaymentError::InvalidRequest(
                "reverse receipt is not atomic",
            ));
        };
        let expected_hash = self
            .payment
            .intent()
            .intent_hash()
            .map_err(NativePaymentObservationError::Encoding)?;
        let TransactionEntrypoint::External(transaction) = reverse.evidence().entrypoint() else {
            return Err(NativePaymentError::InvalidRequest(
                "reverse receipt has no signed carrier",
            ));
        };
        if reverse.network() != self.original.network()
            || reverse.settlement_id() != self.settlement_id()
            || details.intent_hash != expected_hash
            || transaction.authority() != self.settlement_id().owner()
            || transaction.fee_payment_intent() != self.payment.fee_payment()
        {
            return Err(NativePaymentError::InvalidRequest(
                "verified reverse differs from the exact return request",
            ));
        }
        Ok(VerifiedPaymentReturn {
            original: self.original.clone(),
            reverse,
            link: self.link.clone(),
        })
    }
}

/// Two independently verified payments joined by exact signed return terms.
/// The original receipt remains successful and unchanged; no status or ISO report constructs this.
/// ```compile_fail
/// use iroha_payment::client::VerifiedPaymentReturn;
/// let _ = norito::decode_canonical::<VerifiedPaymentReturn>(&[]);
/// ```
#[derive(Clone, Debug)]
pub struct VerifiedPaymentReturn {
    original: VerifiedPaymentReceipt,
    reverse: VerifiedPaymentReceipt,
    link: NativePaymentReturnLink,
}
impl VerifiedPaymentReturn {
    /// Unchanged original successful settlement.
    #[must_use]
    pub const fn original(&self) -> &VerifiedPaymentReceipt {
        &self.original
    }
    /// Independently verified successful reverse settlement and its own fee outcome.
    #[must_use]
    pub const fn reverse(&self) -> &VerifiedPaymentReceipt {
        &self.reverse
    }
    /// Signed original-to-return relationship.
    #[must_use]
    pub const fn link(&self) -> &NativePaymentReturnLink {
        &self.link
    }
}

/// Verified linked return and separate current carrier progress.
#[derive(Debug)]
pub struct NativePaymentReturnSettlement {
    /// Original and exact verified reverse receipts.
    pub receipt: VerifiedPaymentReturn,
    /// Existing workflow carrier progress, including possible rejected retry.
    pub carrier: WorkflowProgressV1,
}
/// Read-only linked-return recovery; no receipt means success was not established.
#[derive(Debug)]
pub struct NativePaymentReturnRecovery {
    /// Verified original and exact reverse, if freshly established.
    pub receipt: Option<VerifiedPaymentReturn>,
    /// Existing carrier journal progress, if present.
    pub carrier: Option<WorkflowProgressV1>,
}
/// Linked return using the same native-payment signing, journal, dispatch and proof owners.
#[derive(Debug)]
pub struct NativePaymentReturnOperation {
    request: NativePaymentReturnRequest,
    payment: NativePaymentOperation,
}
impl PaymentAccount {
    /// Prepare a full or partial return on a shared, independently authenticated prefix.
    /// # Errors
    /// The receiver, session, workflow storage or finality binding is invalid.
    pub fn native_payment_return_with_session(
        &self,
        request: impl Into<NativePaymentReturnRequest>,
        storage: Arc<dyn WorkflowStorage>,
        finality: Arc<FileNativePaymentFinality>,
        session: super::NativePaymentSession,
    ) -> Result<NativePaymentReturnOperation, NativePaymentError> {
        let request = request.into();
        let payment =
            self.native_payment_with_session(request.payment.clone(), storage, finality, session)?;
        Ok(NativePaymentReturnOperation { request, payment })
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
        let request = request.into();
        let payment = self.native_payment(request.payment.clone(), storage, finality, verifier)?;
        Ok(NativePaymentReturnOperation { request, payment })
    }
}
impl NativePaymentReturnOperation {
    /// Exact reverse terms and verified original used for this return.
    #[must_use]
    pub fn request(&self) -> &NativePaymentReturnRequest {
        &self.request
    }

    /// Stable workflow identity of the reverse payment.
    #[must_use]
    pub fn id(&self) -> crate::workflow::WorkflowId {
        self.payment.id()
    }

    /// Canonical return identity, stable across gateways and restarts.
    #[must_use]
    pub fn settlement_id(&self) -> &SettlementId {
        self.request.settlement_id()
    }
    /// Explicitly authorize a paid return attempt with the exact reviewed return fee intent.
    /// # Errors
    /// Original native submission or exact link verification failure.
    pub async fn submit(
        &self,
        options: &NativePaymentRunOptions,
    ) -> Result<NativePaymentReturnSettlement, NativePaymentError> {
        let settled = self.payment.submit(options).await?;
        Ok(NativePaymentReturnSettlement {
            receipt: self.request.verify_return(settled.receipt)?,
            carrier: settled.carrier,
        })
    }
    /// Resume the original return carrier without creating or signing another identity.
    /// A fresh gateway may recover verified reverse success; otherwise explicit submission is required.
    /// # Errors
    /// Original native resume or exact link verification failure.
    pub async fn resume(
        &self,
        options: &NativePaymentRunOptions,
    ) -> Result<NativePaymentReturnSettlement, NativePaymentError> {
        let settled = self.payment.resume(options).await?;
        Ok(NativePaymentReturnSettlement {
            receipt: self.request.verify_return(settled.receipt)?,
            carrier: settled.carrier,
        })
    }
    /// Recover without signing or dispatching and reverify the original reverse block.
    /// # Errors
    /// Original native payment or exact link verification failure.
    pub async fn recover(
        &self,
        options: &NativePaymentRunOptions,
    ) -> Result<NativePaymentReturnRecovery, NativePaymentError> {
        let recovered = self.payment.recover(options).await?;
        Ok(NativePaymentReturnRecovery {
            receipt: recovered
                .receipt
                .map(|receipt| self.request.verify_return(receipt))
                .transpose()?,
            carrier: recovered.carrier,
        })
    }
}

#[cfg(test)]
mod tests;
