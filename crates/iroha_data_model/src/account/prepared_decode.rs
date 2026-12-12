//! One canonical original-pool controller decoder shared by native payment evidence owners.
//!
//! Partial member storage, keys, spans and actual allocation charges survive local refusal.
//! This internal value decoder authenticates no ledger state. Its caller owns original immutable
//! bytes, canonical workspace, root framing and final stream comparison.

use super::{AccountController, AccountId, MultisigMember, MultisigPolicy};
use iroha_allocation::{
    AllocationBudget, AllocationCharge, ChargedBuffer, ChargedBufferError, PendingBufferCharge,
    RetainedBufferError,
};
use iroha_crypto::{
    ChargedPublicKey, PreparedPublicKeyDecode, PublicKey, PublicKeyDecodeAdmissionError,
    RetainedPublicKeyDecodeError,
};
use norito::core::{self as ncore, DecodeIntoError};

/// Failure while decoding an account with its original allocation custody.
#[derive(Debug, thiserror::Error)]
pub enum AccountDecodeError {
    #[error(transparent)]
    Multisig(#[from] super::MultisigPolicyError),
    #[error(transparent)]
    Codec(#[from] norito::Error),
    #[error(transparent)]
    Allocation(#[from] ChargedBufferError),
    #[error("canonical account destination: {0}")]
    Invariant(&'static str),
}
mod json;
pub use json::AccountJsonAdmissionError;
pub use json::AccountLiteralAdmissionError;

use AccountDecodeError as Error;
impl From<DecodeIntoError<Error>> for Error {
    fn from(error: DecodeIntoError<Error>) -> Self {
        match error {
            DecodeIntoError::Codec(error) => Self::Codec(error),
            DecodeIntoError::Destination(error) => error,
        }
    }
}
impl From<PublicKeyDecodeAdmissionError> for Error {
    fn from(error: PublicKeyDecodeAdmissionError) -> Self {
        match error {
            PublicKeyDecodeAdmissionError::Codec(error) => Self::Codec(error),
            PublicKeyDecodeAdmissionError::Allocation(error) => Self::Allocation(error),
        }
    }
}
impl From<RetainedPublicKeyDecodeError> for Error {
    fn from(error: RetainedPublicKeyDecodeError) -> Self {
        match error {
            RetainedPublicKeyDecodeError::Decode(error) => error.into(),
            RetainedPublicKeyDecodeError::Destination => {
                Self::Invariant("original public key destination changed")
            }
        }
    }
}
impl From<RetainedBufferError> for Error {
    fn from(error: RetainedBufferError) -> Self {
        match error {
            RetainedBufferError::Allocation(error) => Self::Allocation(error),
            RetainedBufferError::Destination => {
                Self::Invariant("original member backing destination changed")
            }
        }
    }
}
impl From<ncore::SequenceAdmissionError> for Error {
    fn from(error: ncore::SequenceAdmissionError) -> Self {
        match error {
            ncore::SequenceAdmissionError::Codec(error) => Self::Codec(error),
            ncore::SequenceAdmissionError::Allocation(error) => Self::Allocation(error),
        }
    }
}
impl From<ncore::RetainedSequenceError> for Error {
    fn from(error: ncore::RetainedSequenceError) -> Self {
        match error {
            ncore::RetainedSequenceError::Admission(error) => error.into(),
            ncore::RetainedSequenceError::SourceMismatch => {
                Self::Invariant("original member sequence changed")
            }
            ncore::RetainedSequenceError::Incomplete => {
                Self::Invariant("unfinished member sequence")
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
/// Original allocation charges retained with a decoded account controller.
pub enum ControllerCustody {
    Single(AllocationCharge),
    Multisig {
        members: AllocationCharge,
        keys: ChargedBuffer<AllocationCharge>,
    },
}
impl ControllerCustody {
    pub(crate) fn belongs_to(&self, budget: &AllocationBudget) -> bool {
        match self {
            Self::Single(charge) => charge.belongs_to(budget),
            Self::Multisig { members, keys } => {
                members.belongs_to(budget)
                    && keys.belongs_to(budget)
                    && keys
                        .as_slice()
                        .iter()
                        .all(|charge| charge.belongs_to(budget))
            }
        }
    }
    pub(crate) fn bytes(&self) -> Option<usize> {
        match self {
            Self::Single(charge) => Some(charge.layout().size()),
            Self::Multisig { members, keys } => {
                let ledger = std::alloc::Layout::array::<AllocationCharge>(keys.capacity())
                    .ok()?
                    .size();
                keys.as_slice()
                    .iter()
                    .try_fold(members.layout().size().checked_add(ledger)?, |sum, key| {
                        sum.checked_add(key.layout().size())
                    })
            }
        }
    }
}
/// Canonical account value paired with its controller allocation charges.
pub struct ChargedAccount {
    pub(crate) value: AccountId,
    pub(crate) custody: ControllerCustody,
}
struct ChargedMember {
    value: MultisigMember,
    pub(crate) charge: AllocationCharge,
}
/// Canonical multisig policy paired with its original allocation charges.
pub struct ChargedPolicy {
    pub(crate) value: MultisigPolicy,
    custody: ControllerCustody,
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
fn invalid_tag() -> Error {
    norito::Error::Message("invalid enum discriminant".into()).into()
}
/// Retained partial account destination for canonical decode and retry.
pub struct AccountDestination {
    pub(crate) complete: Option<ChargedAccount>,
    pub(crate) key: Option<ChargedPublicKey>,
    pub(crate) policy: PolicyDestination,
    key_charge: PendingBufferCharge,
}
impl AccountDestination {
    pub(crate) fn new(budget: &AllocationBudget) -> Self {
        Self {
            complete: None,
            key: None,
            policy: PolicyDestination::new(budget),
            key_charge: Default::default(),
        }
    }
    pub(crate) fn belongs_to(&self, budget: &AllocationBudget) -> bool {
        self.key.as_ref().is_none_or(|key| key.belongs_to(budget))
            && self.key_charge.belongs_to(budget)
            && self.policy.belongs_to(budget)
            && self
                .complete
                .as_ref()
                .is_none_or(|account| account.custody.belongs_to(budget))
    }
    pub(crate) fn decode(
        &mut self,
        bytes: &[u8],
        budget: &AllocationBudget,
        cached: Option<&AccountId>,
    ) -> Result<(), Error> {
        let cached = cached.or_else(|| self.complete.as_ref().map(|account| &account.value));
        let (tag, mut offset) = ncore::read_enum_tag_from_slice(bytes)?;
        match tag {
            0 => {
                let original = ncore::framed_field::<PublicKey>(bytes, &mut offset)?;
                original.with_payload(|bytes| {
                    if let Some(account) = cached {
                        PreparedPublicKeyDecode::recheck_payload(
                            bytes,
                            account.try_signatory().ok_or_else(|| {
                                destination(Error::Invariant("original account controller changed"))
                            })?,
                        )
                        .map_err(DecodeIntoError::Codec)?;
                    } else if let Some(key) = self.key.as_ref() {
                        PreparedPublicKeyDecode::recheck_payload(bytes, key.get())
                            .map_err(DecodeIntoError::Codec)?;
                    } else {
                        self.key = Some(
                            PreparedPublicKeyDecode::try_decode_payload_retained(
                                bytes,
                                budget,
                                &mut self.key_charge,
                            )
                            .map_err(|error| destination(error.into()))?,
                        );
                    }
                    Ok(())
                })?;
                finish(bytes, offset)?;
                if cached.is_some() {
                    return Ok(());
                }
                let key = self
                    .key
                    .take()
                    .ok_or(Error::Invariant("missing original account key"))?;
                self.complete = Some(bind_single(key));
            }
            1 => {
                let policy = cached
                    .map(|account| match account.controller() {
                        AccountController::Multisig(policy) => Ok(policy),
                        _ => Err(Error::Invariant("original account controller changed")),
                    })
                    .transpose()?;
                field::<MultisigPolicy, _>(bytes, &mut offset, |bytes| {
                    self.policy.decode(bytes, budget, policy)
                })?;
                finish(bytes, offset)?;
                if cached.is_some() {
                    return Ok(());
                }
                let policy = self
                    .policy
                    .complete
                    .take()
                    .ok_or(Error::Invariant("missing original multisig policy"))?;
                self.complete = Some(ChargedAccount {
                    value: AccountId::from_embedded_controller(AccountController::Multisig(
                        policy.value,
                    )),
                    custody: policy.custody,
                });
            }
            _ => return Err(invalid_tag()),
        }
        Ok(())
    }
}
#[allow(unsafe_code)]
fn bind_single(key: ChargedPublicKey) -> ChargedAccount {
    // SAFETY: immediately transfer both fields into one immutable value-first
    // owner. Constructing AccountId/Single only moves the existing compact Box.
    let (key, charge) = unsafe { key.into_allocation_parts() };
    ChargedAccount {
        value: AccountId::from_embedded_controller(AccountController::Single(key)),
        custody: ControllerCustody::Single(charge),
    }
}
/// Retained partial multisig policy destination for canonical decode and retry.
pub struct PolicyDestination {
    complete: Option<ChargedPolicy>,
    pub(crate) members: MembersDestination,
}
impl PolicyDestination {
    fn new(budget: &AllocationBudget) -> Self {
        Self {
            complete: None,
            members: MembersDestination::new(budget),
        }
    }
    fn belongs_to(&self, budget: &AllocationBudget) -> bool {
        self.members.belongs_to(budget)
            && self
                .complete
                .as_ref()
                .is_none_or(|policy| policy.custody.belongs_to(budget))
    }
    fn decode(
        &mut self,
        bytes: &[u8],
        budget: &AllocationBudget,
        cached: Option<&MultisigPolicy>,
    ) -> Result<(), Error> {
        let cached = cached.or_else(|| self.complete.as_ref().map(|policy| &policy.value));
        let mut offset = 0;
        let version = field::<u8, _>(bytes, &mut offset, scalar::<u8>)?;
        let threshold = field::<u16, _>(bytes, &mut offset, scalar::<u16>)?;
        // Under the default layout the frame's extent is the canonical length: an
        // over-bound policy is refused before any member key is decoded. Another
        // layout meets the exact sum in `validate_canonical_members` below.
        let extent = bytes.len();
        field::<Vec<MultisigMember>, _>(bytes, &mut offset, |bytes| {
            if cached.is_none() && super::controller::default_layout_active() {
                let (count, _) = ncore::inspect_raw_seq_len_slice(bytes)?;
                super::controller::CanonicalPolicyValidation::shape(version, count, extent)
                    .map_err(policy_error)?;
            }
            self.members
                .decode(bytes, budget, cached.map(MultisigPolicy::members))
        })?;
        finish(bytes, offset)?;
        if cached.is_some() {
            return Ok(());
        }
        let original = self
            .members
            .members
            .as_ref()
            .ok_or(Error::Invariant("missing original member values"))?;
        MultisigPolicy::validate_canonical_members(
            version,
            threshold,
            original
                .as_slice()
                .iter()
                .map(|member| (member.public_key(), member.weight())),
        )
        .map_err(policy_error)?;
        let members = self
            .members
            .members
            .take()
            .ok_or(Error::Invariant("missing original member values"))?;
        let keys = self
            .members
            .keys
            .take()
            .ok_or(Error::Invariant("missing original member ledger"))?;
        self.complete = Some(MemberParts::new(members, keys).finish(version, threshold)?);
        Ok(())
    }
}
/// Original member and key destinations retained across decode refusal.
pub struct MembersDestination {
    pub(crate) members: Option<ChargedBuffer<MultisigMember>>,
    pub(crate) keys: Option<ChargedBuffer<AllocationCharge>>,
    pub(crate) key: Option<ChargedPublicKey>,
    spans: ncore::RetainedElementSequence,
    // Member values, their ledger and each new key allocate in a fixed sequential order.
    pending: PendingBufferCharge,
}
impl MembersDestination {
    pub(crate) fn new(budget: &AllocationBudget) -> Self {
        Self {
            members: None,
            keys: None,
            key: None,
            spans: ncore::RetainedElementSequence::new(budget),
            pending: Default::default(),
        }
    }

    /// Exact original member-span backing size for crate tests.
    #[cfg(test)]
    pub(crate) fn span_allocation_bytes(&self) -> Option<usize> {
        self.spans.allocation_bytes()
    }
    fn belongs_to(&self, budget: &AllocationBudget) -> bool {
        self.spans.belongs_to(budget)
            && self.pending.belongs_to(budget)
            && self
                .members
                .as_ref()
                .is_none_or(|members| members.belongs_to(budget))
            && self.keys.as_ref().is_none_or(|keys| {
                keys.belongs_to(budget) && keys.as_slice().iter().all(|key| key.belongs_to(budget))
            })
            && self.key.as_ref().is_none_or(|key| key.belongs_to(budget))
    }
    pub(crate) fn decode(
        &mut self,
        bytes: &[u8],
        budget: &AllocationBudget,
        cached: Option<&[MultisigMember]>,
    ) -> Result<(), Error> {
        self.spans.prepare(bytes)?;
        let prepared = self.spans.as_prepared(bytes)?;
        if prepared.used() != bytes.len() {
            return Err(norito::Error::LengthMismatch.into());
        }
        let count = prepared.len();
        if cached.is_some_and(|members| members.len() != count) {
            return Err(Error::Invariant("original member count changed"));
        }
        prepared.decode_elements::<MultisigMember, Error>(|index, field| {
            if let Some(members) = cached {
                return field.with_payload(|bytes| {
                    member(
                        bytes,
                        budget,
                        &mut self.key,
                        &mut self.pending,
                        Some(&members[index]),
                    )
                    .map(|_| ())
                    .map_err(destination)
                });
            }
            if self.members.is_none() {
                self.members = Some(
                    self.pending
                        .allocate(count, budget)
                        .map_err(|error| destination(error.into()))?,
                );
            }
            if self.keys.is_none() {
                self.keys = Some(
                    self.pending
                        .allocate(count, budget)
                        .map_err(|error| destination(error.into()))?,
                );
            }
            let members = self
                .members
                .as_mut()
                .ok_or_else(|| destination(Error::Invariant("missing member destination")))?;
            let keys = self
                .keys
                .as_mut()
                .ok_or_else(|| destination(Error::Invariant("missing member ledger")))?;
            if members.as_slice().len() != keys.as_slice().len()
                || members.capacity() != count
                || keys.capacity() != count
            {
                return Err(destination(Error::Invariant(
                    "original member/charge destination changed",
                )));
            }
            if index < members.as_slice().len() {
                return field.with_payload(|bytes| {
                    member(
                        bytes,
                        budget,
                        &mut self.key,
                        &mut self.pending,
                        Some(&members.as_slice()[index]),
                    )
                    .map(|_| ())
                    .map_err(destination)
                });
            }
            if index != members.as_slice().len() {
                return Err(destination(Error::Invariant(
                    "original member order changed",
                )));
            }
            let member = field
                .with_payload(|bytes| {
                    member(bytes, budget, &mut self.key, &mut self.pending, None)
                        .map_err(destination)
                })?
                .ok_or_else(|| destination(Error::Invariant("missing new member value")))?;
            members.push_reserved(member.value);
            keys.push_reserved(member.charge);
            Ok(())
        })?;
        if cached.is_none() && count == 0 {
            if self.members.is_none() {
                self.members = Some(self.pending.allocate(0, budget)?);
            }
            if self.keys.is_none() {
                self.keys = Some(self.pending.allocate(0, budget)?);
            }
        }
        Ok(())
    }
}
/// Decoded multisig members paired with their original allocation charges.
pub struct MemberParts {
    pub(crate) members: Option<Vec<MultisigMember>>,
    pub(crate) charge: AllocationCharge,
    pub(crate) keys: ChargedBuffer<AllocationCharge>,
}
impl MemberParts {
    #[allow(unsafe_code)]
    pub(crate) fn new(
        members: ChargedBuffer<MultisigMember>,
        keys: ChargedBuffer<AllocationCharge>,
    ) -> Self {
        // SAFETY: immediately pair original canonical values with their actual
        // member allocation and each key charge, without callbacks or clones.
        let (members, charge) = unsafe { members.into_allocation_parts() };
        Self {
            members: Some(members),
            charge,
            keys,
        }
    }
    pub(crate) fn finish(mut self, version: u8, threshold: u16) -> Result<ChargedPolicy, Error> {
        let members = self
            .members
            .take()
            .ok_or(Error::Invariant("missing original member values"))?;
        let value =
            MultisigPolicy::from_serialized(version, threshold, members).map_err(policy_error)?;
        Ok(ChargedPolicy {
            value,
            custody: ControllerCustody::Multisig {
                members: self.charge,
                keys: self.keys,
            },
        })
    }
}
struct KeyParts {
    key: Option<PublicKey>,
    pub(crate) charge: AllocationCharge,
}
fn member(
    bytes: &[u8],
    budget: &AllocationBudget,
    retained: &mut Option<ChargedPublicKey>,
    pending: &mut PendingBufferCharge,
    cached: Option<&MultisigMember>,
) -> Result<Option<ChargedMember>, Error> {
    let mut offset = 0;
    let key = ncore::framed_field::<PublicKey>(bytes, &mut offset)?;
    key.with_payload(|bytes| {
        if let Some(member) = cached {
            PreparedPublicKeyDecode::recheck_payload(bytes, member.public_key())
                .map_err(DecodeIntoError::Codec)?;
        } else if let Some(key) = retained.as_ref() {
            PreparedPublicKeyDecode::recheck_payload(bytes, key.get())
                .map_err(DecodeIntoError::Codec)?;
        } else {
            *retained = Some(
                PreparedPublicKeyDecode::try_decode_payload_retained(bytes, budget, pending)
                    .map_err(|error| destination(error.into()))?,
            );
        }
        Ok(())
    })?;
    let weight = field::<u16, _>(bytes, &mut offset, scalar::<u16>)?;
    finish(bytes, offset)?;
    if cached.is_some() {
        return Ok(None);
    }
    let original = retained
        .as_ref()
        .ok_or(Error::Invariant("missing original member key"))?;
    MultisigMember::validate_components(original.get(), weight).map_err(policy_error)?;
    let key = retained
        .take()
        .ok_or(Error::Invariant("missing original member key"))?;
    bind_member(key, weight).map(Some)
}
#[allow(unsafe_code)]
fn bind_member(key: ChargedPublicKey, weight: u16) -> Result<ChargedMember, Error> {
    // SAFETY: keep the complete checked key and charge paired through the sole
    // original member relation. Its failure consumes/destroys key before refund.
    let (key, charge) = unsafe { key.into_allocation_parts() };
    let mut parts = KeyParts {
        key: Some(key),
        charge,
    };
    let key = parts
        .key
        .take()
        .ok_or(Error::Invariant("missing original member key"))?;
    let value = MultisigMember::new(key, weight).map_err(policy_error)?;
    Ok(ChargedMember {
        value,
        charge: parts.charge,
    })
}
fn policy_error(error: crate::account::MultisigPolicyError) -> Error {
    // DM33 restores only the discarded intrinsic cause's old diagnostic allocation.
    if cfg!(all(test, sumeragi_model_mutation = "DM33")) {
        return norito::Error::Message(error.to_string()).into();
    }
    Error::Multisig(error)
}

#[cfg(test)]
mod layout_tests {
    use super::*;
    use iroha_crypto::{Algorithm, KeyPair};
    use norito::core::{DecodeFlagsGuard, Encoder, SerializePayload, WireLayout};

    #[test]
    fn account_controllers_retain_canonical_tag_and_member_framing_in_all_layouts() {
        let key = |seed| {
            KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
                .public_key()
                .clone()
        };
        let single = AccountId::new(key(42));
        let multi = AccountId::new_multisig(
            MultisigPolicy::new(
                2,
                vec![
                    MultisigMember::new(key(1), 1).unwrap(),
                    MultisigMember::new(key(2), 1).unwrap(),
                ],
            )
            .unwrap(),
        );
        for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
            let _flags = DecodeFlagsGuard::enter(layout.code());
            for (tag, account) in [(0, &single), (1, &multi)] {
                let mut wire = Vec::new();
                account
                    .serialize(&mut Encoder::for_buffer(&mut wire))
                    .unwrap();
                assert_eq!(
                    ncore::read_enum_tag_from_slice(&wire).unwrap(),
                    (tag, if layout == WireLayout::Dense { 1 } else { 4 })
                );
                let pool = AllocationBudget::new(1 << 20);
                let mut destination = AccountDestination::new(&pool);
                ncore::with_payload_ctx(&wire, || destination.decode(&wire, &pool, None)).unwrap();
                assert_eq!(&destination.complete.as_ref().unwrap().value, account);
                let bytes = pool.reserved_bytes();
                pool.set_limit_bytes(0);
                ncore::with_payload_ctx(&wire, || destination.decode(&wire, &pool, None)).unwrap();
                assert!(destination.belongs_to(&pool));
                assert_eq!(pool.reserved_bytes(), bytes);
                drop(destination);
                assert_eq!(pool.reserved_bytes(), 0);
            }
        }
    }
}
