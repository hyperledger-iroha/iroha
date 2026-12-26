//! One-pass original-pool custody for the closed canonical native AMX leg.
//!
//! Each concrete allocation is admitted where canonical traversal reaches it.
//! There is no whole-frame preview, quota reset or unfunded token bank. Original
//! input and diagnostic Strings remain enclosing-owner obligations. The completed
//! owner keeps the actual canonical counter controls and graph for a Worker borrow.
//! Partial destinations retain their exact backing across original Worker retry.
//! The source and destination accounts are 50-byte IDs read by `AccountId`'s own
//! decoder; they retain no allocation. Ordinary codec errors and final Core
//! diagnostics remain separate.
//! TODO: fund remaining diagnostic Strings without changing canonical error ordering.

use super::AmxTransferLegV1;
use crate::{
    account::AccountId,
    asset::{AssetBalanceScope, AssetDefinitionId, AssetId},
    sumeragi_finality::MAX_RESULT_PREIMAGE_BYTES,
    validation_fee::RetailFeeAssessmentV1,
};
use iroha_allocation::{AllocationBudget, AllocationCharge, ChargedBufferError};
use iroha_crypto::Hash;
use iroha_model_base::topology::DataSpaceId;
use iroha_primitives::numeric::{
    ChargedQuantity, PreparedQuantityDecode, Quantity, QuantityDecodeAdmissionError,
};
use norito::core::{
    self as ncore, CanonicalField, DecodeField, DecodeIntoError, DecodeRecordFields,
    FieldDestination, PreparedDecodeError, PreparedDecodeScopeError, PreparedDecodeWorkspace,
    PreparedRecordDestination,
};
use std::fmt;

/// Original parser cause or local original-pool refusal, never a protocol vote.
#[derive(Debug, thiserror::Error)]
pub enum AmxLegDecodeErrorV1 {
    /// The original fixed transfer payload bound was exceeded.
    #[error("{0}")]
    Record(&'static str),
    /// Original canonical field, cumulative work or scalar validation cause.
    #[error(transparent)]
    Codec(#[from] norito::Error),
    /// Canonical attempt cause captured before its original scopes retired.
    #[error(transparent)]
    Decode(ncore::DecodeAttemptError),
    /// Original physically prepared counter-control failure.
    #[error(transparent)]
    Scope(#[from] PreparedDecodeScopeError),
    /// Original pool admission/release cause or genuine allocator refusal.
    #[error(transparent)]
    Allocation(#[from] ChargedBufferError),
    /// A closed source/destination invariant changed without a protocol rejection.
    #[error("native AMX leg destination: {0}")]
    Invariant(&'static str),
}
use AmxLegDecodeErrorV1 as Error;
impl From<DecodeIntoError<Error>> for Error {
    fn from(error: DecodeIntoError<Error>) -> Self {
        match error {
            DecodeIntoError::Codec(error) => Self::Codec(error),
            DecodeIntoError::Destination(error) => error,
        }
    }
}
impl From<QuantityDecodeAdmissionError> for Error {
    fn from(error: QuantityDecodeAdmissionError) -> Self {
        match error {
            QuantityDecodeAdmissionError::Codec(error) => Self::Codec(error),
            QuantityDecodeAdmissionError::Allocation(error) => Self::Allocation(error),
            QuantityDecodeAdmissionError::Incomplete => {
                Self::Invariant("unfinished native Quantity")
            }
        }
    }
}
fn destination(error: Error) -> DecodeIntoError<Error> {
    match error {
        Error::Codec(error) => DecodeIntoError::Codec(error),
        error => DecodeIntoError::Destination(error),
    }
}

/// One complete immutable leg whose canonical values are destroyed before all refunds.
///
/// The native Quantity digits retain their actual original-pool charge. Transient
/// span scratch is already reclaimed on return. This is an inline move-only owner;
/// no shared shell, mutation, replacement or extraction API can detach that graph.
/// Ordinary clones made from the borrow are separate unfunded graphs.
pub struct AllocatedAmxTransferLegV1 {
    value: AmxTransferLegV1,
    amount: AllocationCharge,
}
impl fmt::Debug for AllocatedAmxTransferLegV1 {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        output
            .debug_tuple("AllocatedAmxTransferLegV1")
            .field(self.canonical())
            .finish()
    }
}
impl AllocatedAmxTransferLegV1 {
    /// Borrow the exact canonical transfer without separating its funding.
    #[must_use]
    pub fn canonical(&self) -> &AmxTransferLegV1 {
        &self.value
    }
    /// Check the retained amount allocation's original pool.
    #[must_use]
    pub fn belongs_to(&self, budget: &AllocationBudget) -> bool {
        self.amount.belongs_to(budget)
    }
    /// Exact retained layout sum, excluding already-destroyed span scratch.
    #[must_use]
    pub fn allocation_bytes(&self) -> Option<usize> {
        Some(self.amount.layout().size())
    }
}

/// A completed canonical attempt with its original physical counter controls.
///
/// The graph is declared first so its actual nested values and ledgers retire
/// before the workspace refunds either counter control. No extraction, clone,
/// replacement or re-entry API separates these owners.
pub struct CompletedAmxTransferLegDecodeV1 {
    leg: AllocatedAmxTransferLegV1,
    workspace: PreparedDecodeWorkspace,
}
impl fmt::Debug for CompletedAmxTransferLegDecodeV1 {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        output
            .debug_tuple("CompletedAmxTransferLegDecodeV1")
            .field(self.canonical())
            .finish()
    }
}
impl CompletedAmxTransferLegDecodeV1 {
    /// Borrow the same completed canonical graph without decoder work.
    #[must_use]
    pub fn canonical(&self) -> &AmxTransferLegV1 {
        self.leg.canonical()
    }
    /// Require all graph and workspace allocations to retain this original pool.
    #[must_use]
    pub fn belongs_to(&self, budget: &AllocationBudget) -> bool {
        self.leg.belongs_to(budget) && self.workspace.belongs_to(budget)
    }
    /// Exact retained graph and physical counter layouts, without retired scratch.
    #[must_use]
    pub fn allocation_bytes(&self) -> Option<usize> {
        PreparedDecodeWorkspace::allocation_layouts()
            .iter()
            .try_fold(self.leg.allocation_bytes()?, |sum, layout| {
                sum.checked_add(layout.size())
            })
    }
}

/// One original occurrence's move-only partial destination and canonical controls.
///
/// No input borrow escapes a synchronous decode. The caller owns the immutable
/// signed frame; every re-entry checks its physical slice and full byte identity.
/// Completed fields, partial members, scratch and native digits survive refusal.
/// Enclosing cumulative quotas remain consumed through the canonical workspace.
/// This owner authenticates bytes only; it grants no execution authority.
pub struct PendingAmxTransferLegDecodeV1 {
    destination: LegDestination,
    workspace: Option<PreparedDecodeWorkspace>,
    source: LegSource,
}
struct LegSource {
    address: usize,
    length: usize,
    hash: Option<Hash>,
}
impl LegSource {
    fn matches(&self, source: &[u8]) -> bool {
        self.address == source.as_ptr() as usize
            && self.length == source.len()
            && self.hash == Some(Hash::new(source))
    }
}
impl PendingAmxTransferLegDecodeV1 {
    /// Bind an immutable original frame and pool without planning its graph.
    #[must_use]
    pub fn new(source: &[u8], budget: &AllocationBudget) -> Self {
        Self {
            destination: LegDestination::new(budget),
            workspace: None,
            source: LegSource {
                address: source.as_ptr() as usize,
                length: source.len(),
                hash: (!source.is_empty() && source.len() <= MAX_RESULT_PREIMAGE_BYTES)
                    .then(|| Hash::new(source)),
            },
        }
    }
    /// Original signed slice identity; it is diagnostic, never dereferenced.
    #[must_use]
    pub fn original_source_identity(&self) -> (usize, usize) {
        (self.source.address, self.source.length)
    }
    /// All actual partial graph, scratch and control allocations use this pool.
    #[must_use]
    pub fn belongs_to(&self, budget: &AllocationBudget) -> bool {
        self.destination.belongs_to(budget)
            && self
                .workspace
                .as_ref()
                .is_none_or(|workspace| workspace.belongs_to(budget))
    }
    /// Fill the same destination and return the original cause on refusal.
    ///
    /// Completed fields are borrowed, not decoded into replacement allocations.
    /// The sole canonical root rechecks the full frame by stream comparison and
    /// gives each re-entry a distinct attempt identity. The enclosing original
    /// cumulative scopes are neither replaced nor replenished.
    ///
    /// # Errors
    /// Preserves the parser, original release generation and allocator cause.
    /// All previously admitted destination backing survives an error.
    pub fn decode(&mut self, source: &[u8]) -> Result<(), Error> {
        if source.is_empty() || source.len() > MAX_RESULT_PREIMAGE_BYTES {
            return Err(Error::Record(
                "native AMX transfer payload exceeds its canonical bound",
            ));
        }
        if !self.source.matches(source) {
            return Err(Error::Invariant("original native AMX leg source changed"));
        }
        if self.workspace.is_none() {
            let mut reservation = self
                .destination
                .budget
                .try_reserve_layouts(PreparedDecodeWorkspace::allocation_layouts())
                .map_err(ChargedBufferError::from)?;
            self.workspace = Some(PreparedDecodeWorkspace::from_reservation(
                &self.destination.budget,
                &mut reservation,
            )?);
        }
        self.workspace
            .as_mut()
            .ok_or(Error::Invariant("missing native AMX controls"))?
            .decode_canonical_into::<AmxTransferLegV1, _>(
                source,
                norito::canonical_decode_limits(source.len()),
                &mut self.destination,
            )
            .map_err(|error| match error {
                PreparedDecodeError::Codec(error) => Error::Decode(error),
                PreparedDecodeError::Destination(error) => error,
                PreparedDecodeError::Scope(error) => Error::Scope(error),
            })
    }
    /// Decode and move the original graph out after full canonical success.
    ///
    /// # Errors
    /// Refusal keeps this partial owner unchanged. Success retires only transient
    /// scratch and moves the graph plus original controls into the completed owner.
    pub fn try_decode_retained(
        &mut self,
        source: &[u8],
    ) -> Result<CompletedAmxTransferLegDecodeV1, Error> {
        self.decode(source)?;
        let replacement = LegDestination::new(&self.destination.budget);
        let destination = std::mem::replace(&mut self.destination, replacement);
        let leg = destination.finish()?;
        let workspace = self
            .workspace
            .take()
            .ok_or(Error::Invariant("missing native AMX controls"))?;
        Ok(CompletedAmxTransferLegDecodeV1 { leg, workspace })
    }
    /// Move a complete graph while retiring only its canonical controls.
    ///
    /// # Errors
    /// Returns the original cause and retains partial backing in this owner.
    pub fn try_decode(&mut self, source: &[u8]) -> Result<AllocatedAmxTransferLegV1, Error> {
        let CompletedAmxTransferLegDecodeV1 { leg, workspace: _ } =
            self.try_decode_retained(source)?;
        Ok(leg)
    }
}

/// A decoded absence must be rechecked on retry, just like a present quote.
struct DecodedAssessment(Option<RetailFeeAssessmentV1>);

struct LegDestination {
    complete: Option<AllocatedAmxTransferLegV1>,
    source: AssetDestination,
    receiver: Option<AccountId>,
    assessment: Option<DecodedAssessment>,
    amount: Option<PreparedQuantityDecode>,
    budget: AllocationBudget,
    valid: bool,
}
impl LegDestination {
    fn new(budget: &AllocationBudget) -> Self {
        Self {
            source: AssetDestination::default(),
            receiver: None,
            assessment: None,
            amount: None,
            complete: None,
            budget: budget.clone(),
            valid: false,
        }
    }
    fn belongs_to(&self, budget: &AllocationBudget) -> bool {
        self.budget.same_pool(budget)
            && self
                .amount
                .as_ref()
                .is_none_or(|amount| amount.belongs_to(budget))
            && self
                .complete
                .as_ref()
                .is_none_or(|leg| leg.belongs_to(budget))
    }
    fn finish(mut self) -> Result<AllocatedAmxTransferLegV1, Error> {
        if !self.valid {
            return Err(Error::Invariant("unfinished native AMX leg"));
        }
        self.complete
            .take()
            .ok_or(Error::Invariant("missing native AMX leg"))
    }
}
impl FieldDestination for LegDestination {
    type Error = Error;
}
impl ncore::SerializePayload for LegDestination {
    fn serialize(&self, encoder: &mut ncore::Encoder<'_>) -> Result<(), norito::Error> {
        if !self.valid {
            return Err(norito::Error::LengthMismatch);
        }
        ncore::SerializePayload::serialize(
            self.complete
                .as_ref()
                .ok_or(norito::Error::LengthMismatch)?
                .canonical(),
            encoder,
        )
    }
}
impl PreparedRecordDestination<AmxTransferLegV1> for LegDestination {
    fn reset(&mut self) {
        self.valid = false;
    }
}
impl DecodeField<0, AssetId> for LegDestination {
    type Value = ();
    fn decode_field(
        &mut self,
        field: CanonicalField<'_, AssetId>,
    ) -> Result<(), DecodeIntoError<Error>> {
        let cached = self.complete.as_ref().map(|leg| &leg.canonical().source);
        field.with_payload(|bytes| self.source.decode(bytes, cached).map_err(destination))
    }
}
impl DecodeField<1, AccountId> for LegDestination {
    type Value = ();
    fn decode_field(
        &mut self,
        field: CanonicalField<'_, AccountId>,
    ) -> Result<(), DecodeIntoError<Error>> {
        if self.complete.is_none() && self.source.complete.is_none() {
            return Err(destination(Error::Invariant(
                "native AMX leg source order changed",
            )));
        }
        let cached = self
            .complete
            .as_ref()
            .map(|leg| &leg.canonical().destination);
        field.with_payload(|bytes| {
            decode_account(bytes, cached, &mut self.receiver).map_err(destination)
        })
    }
}
impl DecodeField<2, Option<RetailFeeAssessmentV1>> for LegDestination {
    type Value = ();
    fn decode_field(
        &mut self,
        field: CanonicalField<'_, Option<RetailFeeAssessmentV1>>,
    ) -> Result<(), DecodeIntoError<Error>> {
        if self.complete.is_none() && self.receiver.is_none() {
            return Err(destination(Error::Invariant(
                "native AMX leg assessment order changed",
            )));
        }
        // The quote has no heap fields. Keep the first decoded value across a
        // digit allocation refusal and recheck the original payload on retry.
        let assessment = field.with_payload(|bytes| {
            scalar::<Option<RetailFeeAssessmentV1>>(bytes).map_err(destination)
        })?;
        let cached = self
            .complete
            .as_ref()
            .map(|leg| &leg.canonical().retail_assessment);
        if let Some(original) = cached.or_else(|| self.assessment.as_ref().map(|value| &value.0)) {
            if *original != assessment {
                return Err(destination(Error::Invariant(
                    "original native AMX assessment changed",
                )));
            }
        } else {
            self.assessment = Some(DecodedAssessment(assessment));
        }
        Ok(())
    }
}
impl DecodeField<3, Quantity> for LegDestination {
    type Value = ();
    fn decode_field(
        &mut self,
        field: CanonicalField<'_, Quantity>,
    ) -> Result<(), DecodeIntoError<Error>> {
        if self.complete.is_some() {
            field.with_payload(|bytes| {
                PreparedQuantityDecode::recheck_payload(bytes).map_err(DecodeIntoError::Codec)
            })?;
        } else {
            if self.source.complete.is_none()
                || self.receiver.is_none()
                || self.assessment.is_none()
            {
                return Err(destination(Error::Invariant(
                    "native AMX leg amount order changed",
                )));
            }
            field.with_payload(|bytes| {
                PreparedQuantityDecode::decode_payload_retained(
                    bytes,
                    &self.budget,
                    &mut self.amount,
                )
                .map_err(|error| destination(error.into()))
            })?;
            let amount = self
                .amount
                .take()
                .ok_or_else(|| destination(Error::Invariant("missing native Quantity")))?;
            let amount = match amount.finish() {
                Ok(amount) => amount,
                Err(amount) => {
                    self.amount = Some(amount);
                    return Err(destination(Error::Invariant("unfinished native Quantity")));
                }
            };
            let source =
                self.source.complete.take().ok_or_else(|| {
                    destination(Error::Invariant("missing native AMX leg source"))
                })?;
            let receiver = self.receiver.take().ok_or_else(|| {
                destination(Error::Invariant("missing native AMX leg destination"))
            })?;
            let DecodedAssessment(assessment) = self.assessment.take().ok_or_else(|| {
                destination(Error::Invariant("missing native AMX leg assessment"))
            })?;
            self.complete = Some(bind_leg(source, receiver, assessment, amount));
        }
        self.valid = true;
        Ok(())
    }
}

#[allow(unsafe_code)]
fn bind_leg(
    source: AssetId,
    destination: AccountId,
    retail_assessment: Option<RetailFeeAssessmentV1>,
    amount: ChargedQuantity,
) -> AllocatedAmxTransferLegV1 {
    // SAFETY: all following operations are infallible moves into one private
    // value-first owner. No field clone, validation or callback can intervene.
    let (amount, amount_charge) = unsafe { amount.into_allocation_parts() };
    AllocatedAmxTransferLegV1 {
        value: AmxTransferLegV1 {
            source,
            destination,
            retail_assessment,
            amount,
        },
        amount: amount_charge,
    }
}
/// Decode an account payload with `AccountId`'s own decoder into `slot`. A
/// retry, or a cached value, must carry the account read first.
fn decode_account(
    bytes: &[u8],
    cached: Option<&AccountId>,
    slot: &mut Option<AccountId>,
) -> Result<(), Error> {
    let account: AccountId = scalar(bytes)?;
    match cached.or(slot.as_ref()) {
        Some(original) if *original != account => {
            Err(Error::Invariant("original native AMX account changed"))
        }
        Some(_) => Ok(()),
        None => {
            *slot = Some(account);
            Ok(())
        }
    }
}
#[derive(Default)]
struct AssetDestination {
    complete: Option<AssetId>,
    account: Option<AccountId>,
    definition: Option<AssetDefinitionId>,
    scope: Option<AssetBalanceScope>,
}
struct AssetDestinationFields<'destination> {
    account: &'destination mut Option<AccountId>,
    definition: &'destination mut Option<AssetDefinitionId>,
    scope: &'destination mut Option<AssetBalanceScope>,
}
struct AssetFields<'destination, 'cached> {
    destination: AssetDestinationFields<'destination>,
    cached: Option<&'cached AssetId>,
}
impl FieldDestination for AssetFields<'_, '_> {
    type Error = Error;
}
impl DecodeField<0, AccountId> for AssetFields<'_, '_> {
    type Value = ();
    fn decode_field(
        &mut self,
        field: CanonicalField<'_, AccountId>,
    ) -> Result<(), DecodeIntoError<Error>> {
        field.with_payload(|bytes| {
            decode_account(
                bytes,
                self.cached.map(AssetId::account),
                self.destination.account,
            )
            .map_err(destination)
        })
    }
}
impl DecodeField<1, AssetDefinitionId> for AssetFields<'_, '_> {
    type Value = ();
    fn decode_field(
        &mut self,
        field: CanonicalField<'_, AssetDefinitionId>,
    ) -> Result<(), DecodeIntoError<Error>> {
        let definition = field.with_payload(|bytes| {
            let (original, used) =
                <[u8; 16] as ncore::DecodeFromSlice<'_>>::decode_from_slice(bytes)?;
            if used != bytes.len() {
                return Err(norito::Error::LengthMismatch.into());
            }
            ncore::finish_context_fields(ncore::Archived::<()>::start_of(bytes), used)?;
            AssetDefinitionId::from_uuid_bytes(original)
                .map_err(|error| DecodeIntoError::Codec(norito::Error::Message(error.to_string())))
        })?;
        if self.cached.is_none() {
            *self.destination.definition = Some(definition);
        }
        Ok(())
    }
}
impl DecodeField<2, AssetBalanceScope> for AssetFields<'_, '_> {
    type Value = ();
    fn decode_field(
        &mut self,
        field: CanonicalField<'_, AssetBalanceScope>,
    ) -> Result<(), DecodeIntoError<Error>> {
        let scope = field.with_payload(|bytes| scope(bytes).map_err(destination))?;
        if self.cached.is_none() {
            *self.destination.scope = Some(scope);
        }
        Ok(())
    }
}
impl AssetDestination {
    fn decode(&mut self, bytes: &[u8], cached: Option<&AssetId>) -> Result<(), Error> {
        let cached = cached.or(self.complete.as_ref());
        let mut fields = AssetFields {
            destination: AssetDestinationFields {
                account: &mut self.account,
                definition: &mut self.definition,
                scope: &mut self.scope,
            },
            cached,
        };
        let (_, used) = AssetId::decode_fields(bytes, &mut fields)?;
        finish(bytes, used)?;
        if cached.is_some() {
            return Ok(());
        }
        let account = self
            .account
            .take()
            .ok_or(Error::Invariant("missing asset account"))?;
        let definition = self
            .definition
            .take()
            .ok_or(Error::Invariant("missing asset definition"))?;
        let scope = self
            .scope
            .take()
            .ok_or(Error::Invariant("missing asset scope"))?;
        self.complete = Some(AssetId::with_scope(definition, account, scope));
        Ok(())
    }
}
fn field<T, R>(
    bytes: &[u8],
    offset: &mut usize,
    read: impl FnOnce(&[u8]) -> Result<R, Error>,
) -> Result<R, Error>
where
    T: for<'de> norito::DeserializePayload<'de> + norito::SerializePayload,
{
    ncore::framed_field::<T>(bytes, offset)?
        .with_payload(|bytes| read(bytes).map_err(destination))
        .map_err(Error::from)
}
fn scalar<T>(bytes: &[u8]) -> Result<T, Error>
where
    T: for<'de> ncore::DecodeFromSlice<'de>,
{
    let (value, used) = T::decode_from_slice(bytes)?;
    finish(bytes, used)?;
    Ok(value)
}
fn finish(bytes: &[u8], used: usize) -> Result<(), Error> {
    if used != bytes.len() {
        return Err(norito::Error::LengthMismatch.into());
    }
    ncore::finish_context_fields(ncore::Archived::<()>::start_of(bytes), used)?;
    Ok(())
}
fn tag(bytes: &[u8]) -> Result<u32, Error> {
    let raw = bytes.get(..4).ok_or(norito::Error::LengthMismatch)?;
    Ok(u32::from_le_bytes(
        raw.try_into().map_err(|_| norito::Error::LengthMismatch)?,
    ))
}
fn invalid_tag() -> Error {
    norito::Error::Message("invalid enum discriminant".into()).into()
}
fn scope(bytes: &[u8]) -> Result<AssetBalanceScope, Error> {
    let mut offset = 4;
    let scope = match tag(bytes)? {
        0 => AssetBalanceScope::Global,
        1 => AssetBalanceScope::Dataspace(field::<DataSpaceId, _>(bytes, &mut offset, |bytes| {
            let mut offset = 0;
            let value = field::<u64, _>(bytes, &mut offset, scalar::<u64>)?;
            finish(bytes, offset)?;
            Ok(DataSpaceId::new(value))
        })?),
        _ => return Err(invalid_tag()),
    };
    finish(bytes, offset)?;
    Ok(scope)
}

#[cfg(test)]
mod tests;
