//! Account controller policies (single key and multisignature).
#![allow(clippy::useless_let_if_seq)]
use super::{
    AccountId,
    commitment::{AccountIdBytes, CommitmentInputError},
    curve::CurveId,
    witness::AuthorityWitnessRef,
};
use blake2::{
    Blake2bMac,
    digest::{Mac, consts::U32},
};
use core::fmt;
use iroha_crypto::{Algorithm, PublicKey, zeroize_value_for_confidential_discard};
use iroha_schema::IntoSchema;
use norito::codec::{Decode, Encode};
use std::{alloc::Layout, vec::Vec};
use thiserror::Error;

#[cfg(test)]
mod borrowed_validation_tests;
mod canonical_decode;
#[cfg(test)]
mod policy_bound_tests;
/// Controller responsible for authorising account actions.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Encode,
    Decode,
    IntoSchema,
    crate :: DeriveJsonSerialize,
    crate :: DeriveJsonDeserialize,
)]
#[norito(tag = "kind", content = "payload", no_fast_from_json)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::account::controller::AccountController")]
pub enum AccountController {
    /// Single public key controls the account.
    Single(PublicKey),
    /// Multisignature policy controls the account.
    Multisig(MultisigPolicy),
}
impl AccountController {
    /// Construct a single-signature controller.
    #[must_use]
    pub fn single(signatory: PublicKey) -> Self {
        Self::Single(signatory)
    }
    /// Construct a multisignature controller.
    #[must_use]
    pub fn multisig(policy: MultisigPolicy) -> Self {
        Self::Multisig(policy)
    }
    /// Borrow the single-signature public key when present.
    #[must_use]
    pub fn single_signatory(&self) -> Option<&PublicKey> {
        match self {
            Self::Single(key) => Some(key),
            Self::Multisig(_) => None,
        }
    }
    /// Borrow the single-signature public key, panicking if the controller is not single-key.
    #[must_use]
    pub fn expect_single_signatory(&self) -> &PublicKey {
        self.single_signatory()
            .expect("account controller must be single-key")
    }
    /// Borrow the multisignature policy when present.
    #[must_use]
    pub fn multisig_policy(&self) -> Option<&MultisigPolicy> {
        match self {
            Self::Single(_) => None,
            Self::Multisig(policy) => Some(policy),
        }
    }
    /// The account this controller controls: the ID of
    /// [`Self::commitment_id_bytes`] (`specs/account_id_commitment.md`
    /// section 4).
    ///
    /// # Errors
    ///
    /// [`CommitmentInputError::MalformedKey`] for a controller holding a key
    /// wiped by [`Self::zeroize_for_confidential_discard`]; every other
    /// controller meets the commitment's shape rules, which
    /// `MultisigPolicy`'s constructors enforce.
    pub fn account_id(&self) -> Result<AccountId, CommitmentInputError> {
        self.commitment_id_bytes().map(AccountId::from_id_bytes)
    }
    /// The 50-byte commitment ID of this controller
    /// (`specs/account_id_commitment.md` sections 2 and 3), computed over its
    /// key bytes without decoding them.
    ///
    /// Check that a controller controls an account with
    /// `AccountId::is_bound_to` (`authority.is_bound_to(&controller)`) rather
    /// than by comparing these bytes (section 4).
    ///
    /// # Errors
    ///
    /// [`CommitmentInputError::MalformedKey`] when a stored key cannot expose
    /// its algorithm and payload.
    pub fn commitment_id_bytes(&self) -> Result<AccountIdBytes, CommitmentInputError> {
        AuthorityWitnessRef::try_from_controller(self)?.commitment_id_bytes()
    }
    /// Visit the exact nested allocation layouts made by an admitted clone.
    ///
    /// The caller can sum these borrowed layouts before asking its original
    /// allocation owner for capacity; this method itself does not allocate.
    ///
    /// # Errors
    /// Rejects a malformed stored key or a layout that cannot be represented.
    pub fn for_each_admission_clone_layout(
        &self,
        mut visit: impl FnMut(Layout),
    ) -> Result<(), norito::core::Error> {
        match self {
            Self::Single(key) => visit(key_admission_clone_layout(key)?),
            Self::Multisig(policy) => {
                visit(multisig_members_layout(policy.members.len())?);
                for member in &policy.members {
                    visit(key_admission_clone_layout(&member.public_key)?);
                }
            }
        }
        Ok(())
    }
    /// Fallibly clone the controller through its exact compact-key allocations.
    ///
    /// # Errors
    /// Rejects an allocator or active admission limit refusal, or malformed stored material.
    pub fn try_clone_for_admission(&self) -> Result<Self, norito::core::Error> {
        match self {
            Self::Single(key) => key.try_clone_for_admission().map(Self::Single),
            Self::Multisig(policy) => policy.try_clone_for_admission().map(Self::Multisig),
        }
    }
    /// Wipe controller material before discarding a confidential account copy.
    ///
    /// The controller intentionally becomes invalid and must not be used after
    /// this call. Ordinary ledger account identifiers never call this method;
    /// it exists for decrypted restricted payload containers.
    pub fn zeroize_for_confidential_discard(&mut self) {
        match self {
            Self::Single(public_key) => public_key.zeroize_for_confidential_discard(),
            Self::Multisig(policy) => policy.zeroize_for_confidential_discard(),
        }
    }
}
fn key_admission_clone_layout(key: &PublicKey) -> Result<Layout, norito::core::Error> {
    let (_, payload) = key
        .try_to_bytes()
        .map_err(|_| norito::core::Error::Message("invalid stored public key".to_owned()))?;
    let bytes = payload
        .len()
        .checked_add(1)
        .ok_or(norito::core::Error::AllocationFailed { bytes: u64::MAX })?;
    Layout::array::<u8>(bytes)
        .map_err(|_| norito::core::Error::AllocationFailed { bytes: u64::MAX })
}
fn multisig_members_layout(count: usize) -> Result<Layout, norito::core::Error> {
    Layout::array::<MultisigMember>(count)
        .map_err(|_| norito::core::Error::AllocationFailed { bytes: u64::MAX })
}
impl fmt::Display for AccountController {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Single(_) => write!(f, "single"),
            Self::Multisig(policy) => write!(
                f,
                "multisig(threshold={}, members={})",
                policy.threshold(),
                policy.members().len()
            ),
        }
    }
}
/// Largest canonical Norito payload of a multisig policy, in bytes (spec section 7.1).
///
/// It bounds every policy value and every stored controller record, and Torii's
/// canonical-request witness policy, so every stored policy can be carried with
/// a bundle of all its members' signatures in a transaction under every admitted
/// `max_tx_bytes` and in a canonical-request witness. It measures
/// [`MultisigPolicy::canonical_encoded_len`]: the policy's payload under the
/// default encode flags, without its own length prefix. It is fixed, never
/// derived from the `max_tx_bytes` in force, so a later parameter change cannot
/// strand a record that was valid when written.
pub const MULTISIG_POLICY_MAX_ENCODED_BYTES_V1: usize = 262_144;

/// Canonical payload length of a policy whose member keys have these payload
/// lengths (`PublicKey::to_bytes`, without the algorithm tag), under the
/// default encode flags, saturating at `usize::MAX`.
///
/// The layout is the derived codec's: framed `version`, framed `threshold` and
/// the framed member sequence; a member is its framed `PublicKey` (a byte
/// sequence of the algorithm tag and the payload) and its framed `weight`. The
/// sum reads lengths only, so no key is encoded, compared or decoded.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct PolicyEncodedLen {
    count: usize,
    members: usize,
}
impl PolicyEncodedLen {
    fn framed(len: usize) -> usize {
        len.saturating_add(norito::core::len_prefix_len_with_flags(
            len,
            norito::core::default_encode_flags(),
        ))
    }
    /// Add one member whose key payload is `payload` bytes long.
    pub(crate) fn add(&mut self, payload: usize) {
        let flags = norito::core::default_encode_flags();
        let tagged = payload.saturating_add(1);
        let key = norito::core::seq_len_prefix_len_with_flags(tagged, flags)
            .saturating_add(tagged.saturating_mul(Self::framed(1)));
        let member = Self::framed(key).saturating_add(Self::framed(2));
        self.members = self.members.saturating_add(Self::framed(member));
        self.count = self.count.saturating_add(1);
    }
    /// The policy's canonical payload length with the members added so far.
    pub(crate) fn total(self) -> usize {
        let sequence = norito::core::seq_len_prefix_len_with_flags(
            self.count,
            norito::core::default_encode_flags(),
        )
        .saturating_add(self.members);
        Self::framed(1)
            .saturating_add(Self::framed(2))
            .saturating_add(Self::framed(sequence))
    }
}
/// [`PolicyEncodedLen`] of members with these key payload lengths.
pub(crate) fn policy_encoded_len(key_payload_lens: impl IntoIterator<Item = usize>) -> usize {
    let mut len = PolicyEncodedLen::default();
    key_payload_lens
        .into_iter()
        .for_each(|payload| len.add(payload));
    len.total()
}
/// Whether the active decode uses the default layout, in which a policy
/// frame's extent is its canonical length.
pub(crate) fn default_layout_active() -> bool {
    let flags = norito::core::default_encode_flags();
    norito::core::effective_decode_flags().unwrap_or(flags) == flags
}

fn member_payload_len(key: &PublicKey) -> usize {
    // A key that cannot expose its payload is refused by the member checks that
    // follow the size check; it adds no length here.
    key.borrowed_parts().map_or(0, |(_, payload)| payload.len())
}
/// Version, member count and canonical size of a constructed policy, in that
/// order; returns the size. It is summed only once the count is admitted, from
/// key lengths.
fn check_constructed_shape<'a>(
    version: u8,
    keys: impl ExactSizeIterator<Item = &'a PublicKey>,
) -> Result<usize, MultisigPolicyError> {
    let count = keys.len();
    CanonicalPolicyValidation::shape(version, count, 0)?;
    let encoded_bytes = policy_encoded_len(keys.map(member_payload_len));
    CanonicalPolicyValidation::shape(version, count, encoded_bytes)?;
    Ok(encoded_bytes)
}

/// Multisignature authorisation policy.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Encode,
    IntoSchema,
    crate :: DeriveJsonSerialize,
)]
#[norito(no_fast_from_json)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::account::controller::MultisigPolicy")]
// The binary decoder is `canonical_decode`'s: it refuses an over-bound policy
// from its frame before any member key is read, then validates the value.
pub struct MultisigPolicy {
    version: u8,
    threshold: u16,
    members: Vec<MultisigMember>,
}

// Policy member order is defined by algorithm name and key bytes. PublicKey::Ord
// uses the numeric algorithm tag, which has a different order for mixed policies.
fn policy_key(key: &PublicKey) -> Result<(&'static str, &[u8]), MultisigPolicyError> {
    key.borrowed_parts()
        .map(|(algorithm, bytes)| (algorithm.as_static_str(), bytes))
        .map_err(|_| MultisigPolicyError::MalformedPublicKey)
}

impl MultisigPolicy {
    /// Current policy version for newly created policies.
    pub const CURRENT_VERSION: u8 = 1;
    /// Construct a new multisignature policy.
    ///
    /// # Errors
    ///
    /// Returns [`MultisigPolicyError`] if the supplied configuration is invalid.
    pub fn new(threshold: u16, members: Vec<MultisigMember>) -> Result<Self, MultisigPolicyError> {
        let mut members = members;
        // The size is refused before the members are sorted, which compares keys.
        check_constructed_shape(
            Self::CURRENT_VERSION,
            members.iter().map(MultisigMember::public_key),
        )?;
        for member in &members {
            policy_key(member.public_key())?;
        }
        members.sort_unstable_by(|left, right| {
            policy_key(left.public_key())
                .expect("validated member key")
                .cmp(&policy_key(right.public_key()).expect("validated member key"))
        });
        Self::from_serialized(Self::CURRENT_VERSION, threshold, members)
    }
    /// Wipe every member key, weight, and policy threshold before discard.
    ///
    /// The policy intentionally becomes invalid and must not be used after
    /// this call.
    pub fn zeroize_for_confidential_discard(&mut self) {
        for member in &mut self.members {
            member.zeroize_for_confidential_discard();
        }
        zeroize_value_for_confidential_discard(&mut self.version);
        zeroize_value_for_confidential_discard(&mut self.threshold);
        self.members.clear();
        zeroize_value_for_confidential_discard(self.members.spare_capacity_mut());
        drop(core::mem::take(&mut self.members));
    }
    /// Construct a policy from canonical serialized components.
    ///
    /// Unlike [`Self::new`], this boundary rejects members outside canonical
    /// complete-key order instead of silently sorting external identities.
    ///
    /// # Errors
    ///
    /// Returns [`MultisigPolicyError`] if the provided version is unsupported or
    /// the contents fail validation.
    pub fn from_serialized(
        version: u8,
        threshold: u16,
        members: Vec<MultisigMember>,
    ) -> Result<Self, MultisigPolicyError> {
        Self::validate_canonical_members(
            version,
            threshold,
            members
                .iter()
                .map(|member| (member.public_key(), member.weight())),
        )?;
        Ok(Self {
            version,
            threshold,
            members,
        })
    }
    /// Validate borrowed serialized members without cloning keys or normalizing their order.
    ///
    /// The members are read twice: once for the policy's canonical length, from
    /// key lengths only, and once for the member checks.
    ///
    /// # Errors
    /// Preserves the serialized constructor's version, count, size, threshold,
    /// key, weight and complete-key ordering failures before any ownership transfer.
    pub(crate) fn validate_canonical_members<'a>(
        version: u8,
        threshold: u16,
        members: impl ExactSizeIterator<Item = (&'a PublicKey, u16)> + Clone,
    ) -> Result<(), MultisigPolicyError> {
        let encoded_bytes = check_constructed_shape(version, members.clone().map(|(key, _)| key))?;
        let mut validation =
            CanonicalPolicyValidation::new(version, threshold, members.len(), encoded_bytes)?;
        let mut previous: Option<(&'static str, &'a [u8])> = None;
        for (key, weight) in members {
            validation.member(weight, || {
                let current = policy_key(key)?;
                let order = previous.map(|previous| previous.cmp(&current));
                previous = Some(current);
                Ok(order)
            })?;
        }
        validation.finish()
    }
    /// Policy version.
    #[must_use]
    pub fn version(&self) -> u8 {
        self.version
    }
    /// Length of the policy's canonical Norito payload under the default
    /// encode flags, computed from its key lengths without encoding: the
    /// quantity [`MULTISIG_POLICY_MAX_ENCODED_BYTES_V1`] bounds.
    #[must_use]
    pub fn canonical_encoded_len(&self) -> usize {
        policy_encoded_len(
            self.members
                .iter()
                .map(|member| member_payload_len(member.public_key())),
        )
    }
    /// Number of approval weight required.
    #[must_use]
    pub fn threshold(&self) -> u16 {
        self.threshold
    }
    /// Borrow the members participating in the policy.
    #[must_use]
    pub fn members(&self) -> &[MultisigMember] {
        &self.members
    }
    /// Index of `signer` in the canonical member vector, if it is a member.
    ///
    /// A binary search in the canonical member order, the one definition of
    /// that order every reader uses.
    ///
    /// # Panics
    /// Never for a constructed or decoded policy: every member key was
    /// validated when the policy was built.
    #[must_use]
    pub fn member_index(&self, signer: &PublicKey) -> Option<usize> {
        let key = policy_key(signer).ok()?;
        self.members
            .binary_search_by(|member| {
                policy_key(member.public_key())
                    .expect("validated member key")
                    .cmp(&key)
            })
            .ok()
    }
    /// Clone the canonical member vector with one exact, fallible allocation.
    ///
    /// Member compact keys are then cloned fallibly into the prepaid backing.
    /// This does not acquire a consensus pool charge; the caller must retain
    /// each matching original charge until the cloned policy is dropped.
    ///
    /// # Errors
    /// Rejects malformed stored policy material or an allocation refusal.
    #[allow(unsafe_code)]
    pub fn try_clone_for_admission(&self) -> Result<Self, norito::core::Error> {
        if self.members.is_empty() {
            return Err(norito::core::Error::Message(
                "invalid empty multisig policy".to_owned(),
            ));
        }
        let layout = multisig_members_layout(self.members.len())?;
        // SAFETY: a valid nonempty policy has a nonzero checked layout. The
        // allocator receives exactly that layout; length zero exposes no
        // uninitialized members. Vec drops every initialized member on error.
        let pointer = unsafe { std::alloc::alloc(layout) };
        if pointer.is_null() {
            return Err(norito::core::Error::AllocationFailed {
                bytes: u64::try_from(layout.size()).unwrap_or(u64::MAX),
            });
        }
        // SAFETY: pointer owns exactly Layout::array::<MultisigMember>(count),
        // and each push initializes one slot without exceeding that capacity.
        let member_pointer = core::ptr::NonNull::new(pointer)
            .expect("the allocation pointer was checked non-null")
            .cast::<MultisigMember>()
            .as_ptr();
        let mut members = unsafe { Vec::from_raw_parts(member_pointer, 0, self.members.len()) };
        for member in &self.members {
            members.push(MultisigMember {
                public_key: member.public_key.try_clone_for_admission()?,
                weight: member.weight,
            });
        }
        Ok(Self {
            version: self.version,
            threshold: self.threshold,
            members,
        })
    }
    /// Compute the aggregate weight across all members.
    #[must_use]
    pub fn total_weight(&self) -> u32 {
        self.members
            .iter()
            .map(|member| u32::from(member.weight()))
            .sum()
    }
    /// Fallibly encode the policy into the CTAP2-style canonical CBOR map used
    /// for multisignature fixtures.
    ///
    /// # Errors
    ///
    /// Returns [`MultisigPolicyError::MalformedPublicKey`] if a member key
    /// cannot expose a well-formed compact payload.
    pub fn try_encode_ctap2(&self) -> Result<Vec<u8>, MultisigPolicyError> {
        let mut buffer = Vec::with_capacity(128);
        cbor_write_map_len(&mut buffer, CTAP2_POLICY_FIELD_COUNT);
        cbor_write_unsigned(&mut buffer, u64::from(CTAP2_POLICY_KEY_VERSION));
        cbor_write_unsigned(&mut buffer, u64::from(self.version()));
        cbor_write_unsigned(&mut buffer, u64::from(CTAP2_POLICY_KEY_THRESHOLD));
        cbor_write_unsigned(&mut buffer, u64::from(self.threshold()));
        cbor_write_unsigned(&mut buffer, u64::from(CTAP2_POLICY_KEY_MEMBERS));
        cbor_write_array_len(&mut buffer, self.members().len());
        for member in self.members() {
            cbor_write_map_len(&mut buffer, CTAP2_MEMBER_FIELD_COUNT);
            cbor_write_unsigned(&mut buffer, u64::from(CTAP2_MEMBER_KEY_CURVE));
            let (algorithm, payload) = member
                .public_key()
                .try_to_bytes()
                .map_err(|_| MultisigPolicyError::MalformedPublicKey)?;
            let curve_id = CurveId::from_algorithm(algorithm);
            cbor_write_unsigned(&mut buffer, u64::from(curve_id.as_u8()));
            cbor_write_unsigned(&mut buffer, u64::from(CTAP2_MEMBER_KEY_WEIGHT));
            cbor_write_unsigned(&mut buffer, u64::from(member.weight()));
            cbor_write_unsigned(&mut buffer, u64::from(CTAP2_MEMBER_KEY_KEY_BYTES));
            cbor_write_bytes(&mut buffer, payload);
        }
        Ok(buffer)
    }
    /// Encode the policy into the CTAP2-style canonical CBOR map used for multisignature fixtures.
    #[must_use]
    pub fn encode_ctap2(&self) -> Vec<u8> {
        self.try_encode_ctap2()
            .expect("multisig policy members validate public-key shape at construction")
    }
    /// Fallibly compute the canonical Blake2b-256 digest (personalised) over
    /// the CTAP2-encoded policy.
    ///
    /// # Errors
    ///
    /// Returns [`MultisigPolicyError::MalformedPublicKey`] if CTAP2 encoding
    /// cannot extract a member's compact public-key payload.
    pub fn try_digest_blake2b256(
        &self,
    ) -> Result<[u8; CTAP2_POLICY_DIGEST_LEN], MultisigPolicyError> {
        let encoded = self.try_encode_ctap2()?;
        let mut hasher =
            Blake2bMac::<U32>::new_with_salt_and_personal(None, &[], CTAP2_POLICY_PERSONALISATION)
                .expect("personalised Blake2b parameters must be valid");
        // The canonical policy preimage includes the empty-key MAC block.
        // Blake2b 0.11 makes unkeyed mode explicit, so retain those exact bytes.
        Mac::update(&mut hasher, &[0u8; 128]);
        Mac::update(&mut hasher, &encoded);
        let mut output = [0u8; CTAP2_POLICY_DIGEST_LEN];
        let tag = hasher.finalize().into_bytes();
        output.copy_from_slice(&tag);
        Ok(output)
    }
    /// Compute the canonical Blake2b-256 digest (personalised) over the CTAP2-encoded policy.
    #[must_use]
    pub fn digest_blake2b256(&self) -> [u8; CTAP2_POLICY_DIGEST_LEN] {
        self.try_digest_blake2b256()
            .expect("multisig policy members validate public-key shape at construction")
    }
}
/// Participant in a multisignature policy.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Encode,
    Decode,
    IntoSchema,
    crate :: DeriveJsonSerialize,
)]
#[norito(no_fast_from_json)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::account::controller::MultisigMember")]
#[norito(validate = "canonical_decode::validate_member")]
pub struct MultisigMember {
    public_key: PublicKey,
    weight: u16,
}
impl MultisigMember {
    /// Construct a new multisignature member.
    ///
    /// # Errors
    ///
    /// Rejects zero weight and malformed keys.
    pub fn new(public_key: PublicKey, weight: u16) -> Result<Self, MultisigPolicyError> {
        Self::validate_components(&public_key, weight)?;
        Ok(Self { public_key, weight })
    }
    /// Validate the original borrowed member before transferring its funded key.
    ///
    /// Uses the constructor's validation order without consuming, cloning or
    /// changing the key. Retained decoders can therefore reject and retry while
    /// keeping the same original compact backing and allocation charge.
    ///
    /// # Errors
    /// Rejects zero weight and malformed keys.
    pub(crate) fn validate_components(
        public_key: &PublicKey,
        weight: u16,
    ) -> Result<(), MultisigPolicyError> {
        if weight == 0 {
            return Err(MultisigPolicyError::MemberWeightZero);
        }
        public_key
            .try_algorithm()
            .map_err(|_| MultisigPolicyError::MalformedPublicKey)?;
        Ok(())
    }
    fn zeroize_for_confidential_discard(&mut self) {
        self.public_key.zeroize_for_confidential_discard();
        zeroize_value_for_confidential_discard(&mut self.weight);
    }
    /// Borrow the member public key.
    #[must_use]
    pub fn public_key(&self) -> &PublicKey {
        &self.public_key
    }
    /// Weight contributed by this member.
    #[must_use]
    pub fn weight(&self) -> u16 {
        self.weight
    }
    /// Try to return the signing algorithm used by the member.
    ///
    /// # Errors
    ///
    /// Returns [`MultisigPolicyError::MalformedPublicKey`] if the stored
    /// public key payload is malformed.
    pub fn try_algorithm(&self) -> Result<Algorithm, MultisigPolicyError> {
        self.public_key
            .try_algorithm()
            .map_err(|_| MultisigPolicyError::MalformedPublicKey)
    }
    /// Signing algorithm used by the member.
    #[must_use]
    pub fn algorithm(&self) -> Algorithm {
        self.try_algorithm()
            .expect("validated multisig member public key must remain well-formed")
    }
}
impl TryFrom<(&PublicKey, u16)> for MultisigMember {
    type Error = MultisigPolicyError;
    fn try_from(value: (&PublicKey, u16)) -> Result<Self, Self::Error> {
        Self::new(value.0.clone(), value.1)
    }
}
impl TryFrom<(PublicKey, u16)> for MultisigMember {
    type Error = MultisigPolicyError;
    fn try_from(value: (PublicKey, u16)) -> Result<Self, Self::Error> {
        Self::new(value.0, value.1)
    }
}
/// Errors raised while constructing multisignature policies.
#[allow(variant_size_differences, clippy::large_enum_variant)]
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum MultisigPolicyError {
    /// Multisignature policies require at least one member.
    #[error("multisig policy requires at least one member")]
    EmptyMembers,
    /// Member count exceeds the canonical address's u16 capacity.
    #[error("multisig policy has too many members: {0}")]
    TooManyMembers(usize),
    /// The policy's canonical payload exceeds [`MULTISIG_POLICY_MAX_ENCODED_BYTES_V1`].
    #[error("multisig policy encodes to {encoded_bytes} bytes, over the {max_bytes}-byte bound")]
    PolicyTooLarge {
        /// Canonical payload length of the policy.
        encoded_bytes: usize,
        /// [`MULTISIG_POLICY_MAX_ENCODED_BYTES_V1`].
        max_bytes: usize,
    },
    /// Serialized members are not in canonical complete-key order.
    #[error("multisig members are not in canonical key order")]
    NonCanonicalMemberOrder,
    /// Threshold cannot be zero.
    #[error("multisig threshold must be at least 1")]
    ZeroThreshold,
    /// Member weight must be positive.
    #[error("multisig member weight must be at least 1")]
    MemberWeightZero,
    /// Multisig member public key is malformed.
    #[error("multisig member public key is malformed")]
    MalformedPublicKey,
    /// Duplicate member encountered.
    #[error("duplicate multisig member public key")]
    DuplicateMember,
    /// Threshold exceeds the aggregate member weight.
    #[error("multisig threshold {threshold} exceeds total member weight {total_weight}")]
    ThresholdExceedsTotal {
        /// Required approval weight.
        threshold: u16,
        /// Aggregate weight contributed by members.
        total_weight: u32,
    },
    /// Policy version is not supported.
    #[error("unsupported multisig policy version: {0}")]
    UnsupportedVersion(u8),
}
const CTAP2_POLICY_FIELD_COUNT: usize = 3;
const CTAP2_MEMBER_FIELD_COUNT: usize = 3;
const CTAP2_POLICY_KEY_VERSION: u8 = 0x01;
const CTAP2_POLICY_KEY_THRESHOLD: u8 = 0x02;
const CTAP2_POLICY_KEY_MEMBERS: u8 = 0x03;
const CTAP2_MEMBER_KEY_CURVE: u8 = 0x01;
const CTAP2_MEMBER_KEY_WEIGHT: u8 = 0x02;
const CTAP2_MEMBER_KEY_KEY_BYTES: u8 = 0x03;
const CTAP2_POLICY_DIGEST_LEN: usize = 32;
const CTAP2_POLICY_PERSONALISATION: &[u8] = b"iroha-ms-policy";
fn cbor_write_unsigned(buffer: &mut Vec<u8>, value: u64) {
    match value {
        0..=23 => buffer.push(u8::try_from(value).expect("value fits u8")),
        24..=0xFF => {
            buffer.push(0x18);
            buffer.push(u8::try_from(value).expect("value fits u8"));
        }
        0x100..=0xFFFF => {
            buffer.push(0x19);
            let truncated = u16::try_from(value).expect("value fits u16");
            buffer.extend_from_slice(&truncated.to_be_bytes());
        }
        0x1_0000..=0xFFFF_FFFF => {
            buffer.push(0x1A);
            let truncated = u32::try_from(value).expect("value fits u32");
            buffer.extend_from_slice(&truncated.to_be_bytes());
        }
        _ => {
            buffer.push(0x1B);
            buffer.extend_from_slice(&value.to_be_bytes());
        }
    }
}
fn cbor_write_bytes(buffer: &mut Vec<u8>, bytes: &[u8]) {
    cbor_write_len(buffer, 0b010, bytes.len());
    buffer.extend_from_slice(bytes);
}
fn cbor_write_map_len(buffer: &mut Vec<u8>, len: usize) {
    cbor_write_len(buffer, 0b101, len);
}
fn cbor_write_array_len(buffer: &mut Vec<u8>, len: usize) {
    cbor_write_len(buffer, 0b100, len);
}
fn cbor_write_len(buffer: &mut Vec<u8>, major: u8, len: usize) {
    debug_assert!(major <= 0b111, "major type must fit in 3 bits");
    let base = major << 5;
    let value = len as u64;
    match value {
        0..=23 => buffer.push(base | u8::try_from(value).expect("length fits u8")),
        24..=0xFF => {
            buffer.push(base | 0x18);
            buffer.push(u8::try_from(value).expect("length fits u8"));
        }
        0x100..=0xFFFF => {
            buffer.push(base | 0x19);
            let truncated = u16::try_from(value).expect("length fits u16");
            buffer.extend_from_slice(&truncated.to_be_bytes());
        }
        0x1_0000..=0xFFFF_FFFF => {
            buffer.push(base | 0x1a);
            let truncated = u32::try_from(value).expect("length fits u32");
            buffer.extend_from_slice(&truncated.to_be_bytes());
        }
        _ => {
            buffer.push(base | 0x1b);
            buffer.extend_from_slice(&value.to_be_bytes());
        }
    }
}
/// Shared serialized-policy relation, independent of member storage ownership.
/// The key callback preserves weight-before-key validation in the ordinary constructor.
pub(crate) struct CanonicalPolicyValidation {
    threshold: u16,
    total_weight: u32,
}
impl CanonicalPolicyValidation {
    /// The checks that need no member key, in order: version, member count and
    /// the canonical size (`encoded_bytes`: a decoder's frame extent, or the
    /// sum of [`policy_encoded_len`] for a constructed policy).
    pub(crate) fn shape(
        version: u8,
        count: usize,
        encoded_bytes: usize,
    ) -> Result<(), MultisigPolicyError> {
        if version != MultisigPolicy::CURRENT_VERSION {
            return Err(MultisigPolicyError::UnsupportedVersion(version));
        }
        if count == 0 {
            return Err(MultisigPolicyError::EmptyMembers);
        }
        if count > usize::from(u16::MAX) {
            return Err(MultisigPolicyError::TooManyMembers(count));
        }
        if encoded_bytes > MULTISIG_POLICY_MAX_ENCODED_BYTES_V1 {
            return Err(MultisigPolicyError::PolicyTooLarge {
                encoded_bytes,
                max_bytes: MULTISIG_POLICY_MAX_ENCODED_BYTES_V1,
            });
        }
        Ok(())
    }
    pub(crate) fn new(
        version: u8,
        threshold: u16,
        count: usize,
        encoded_bytes: usize,
    ) -> Result<Self, MultisigPolicyError> {
        Self::shape(version, count, encoded_bytes)?;
        if threshold == 0 {
            return Err(MultisigPolicyError::ZeroThreshold);
        }
        Ok(Self {
            threshold,
            total_weight: 0,
        })
    }
    pub(crate) fn member(
        &mut self,
        weight: u16,
        compare_key: impl FnOnce() -> Result<Option<core::cmp::Ordering>, MultisigPolicyError>,
    ) -> Result<(), MultisigPolicyError> {
        if weight == 0 {
            return Err(MultisigPolicyError::MemberWeightZero);
        }
        match compare_key()? {
            Some(core::cmp::Ordering::Equal) => return Err(MultisigPolicyError::DuplicateMember),
            Some(core::cmp::Ordering::Greater) => {
                return Err(MultisigPolicyError::NonCanonicalMemberOrder);
            }
            _ => {}
        }
        // The caller's exact sequence count was admitted by `new`; each member is u16.
        self.total_weight += u32::from(weight);
        Ok(())
    }
    pub(crate) fn finish(self) -> Result<(), MultisigPolicyError> {
        if u32::from(self.threshold) > self.total_weight {
            return Err(MultisigPolicyError::ThresholdExceedsTotal {
                threshold: self.threshold,
                total_weight: self.total_weight,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::KeyPair;
    fn checked_random_keypair() -> KeyPair {
        KeyPair::try_random().expect("test fixture random key generation should succeed")
    }
    fn checked_random_keypair_with_algorithm(algorithm: Algorithm) -> KeyPair {
        KeyPair::try_random_with_algorithm(algorithm).unwrap_or_else(|err| {
            panic!("{algorithm:?} test fixture key generation should succeed: {err}")
        })
    }
    fn checked_random_public_key() -> PublicKey {
        checked_random_keypair().public_key().clone()
    }
    #[test]
    fn admitted_controller_clone_matches_exact_single_and_multisig_layouts() {
        let first = checked_random_keypair_with_algorithm(Algorithm::Ed25519)
            .public_key()
            .clone();
        let second = checked_random_keypair_with_algorithm(Algorithm::Ed25519)
            .public_key()
            .clone();
        let single = AccountController::single(first.clone());
        let mut layouts = Vec::new();
        single
            .for_each_admission_clone_layout(|layout| layouts.push(layout))
            .unwrap();
        assert_eq!(layouts.len(), 1);
        assert_eq!(layouts[0].size(), 33);
        assert_eq!(single.try_clone_for_admission().unwrap(), single);

        let multisig = AccountController::multisig(
            MultisigPolicy::new(
                2,
                vec![
                    MultisigMember::new(first, 1).unwrap(),
                    MultisigMember::new(second, 1).unwrap(),
                ],
            )
            .unwrap(),
        );
        layouts.clear();
        multisig
            .for_each_admission_clone_layout(|layout| layouts.push(layout))
            .unwrap();
        assert_eq!(layouts.len(), 3);
        assert_eq!(
            layouts[0],
            std::alloc::Layout::array::<MultisigMember>(2).unwrap()
        );
        assert_eq!(layouts[1].size(), 33);
        assert_eq!(layouts[2].size(), 33);
        assert_eq!(multisig.try_clone_for_admission().unwrap(), multisig);
    }
    #[test]
    fn multisig_members_require_positive_weight() {
        let key = checked_random_public_key();
        assert_eq!(
            MultisigMember::new(key, 0).unwrap_err(),
            MultisigPolicyError::MemberWeightZero
        );
    }
    #[test]
    fn multisig_members_accept_supported_curve() {
        let (public_key, _) =
            checked_random_keypair_with_algorithm(Algorithm::Secp256k1).into_parts();
        let member = MultisigMember::new(public_key.clone(), 1).expect("member must be valid");
        assert_eq!(member.public_key(), &public_key);
        assert_eq!(
            member
                .try_algorithm()
                .expect("member public key must be valid"),
            Algorithm::Secp256k1
        );
        assert_eq!(member.algorithm(), Algorithm::Secp256k1);
    }
    #[test]
    fn multisig_policy_enforces_threshold() {
        let member_keys: Vec<MultisigMember> = (0..3)
            .map(|_| MultisigMember::new(checked_random_public_key(), 1).expect("member"))
            .collect();
        let err = MultisigPolicy::new(4, member_keys.clone()).unwrap_err();
        assert_eq!(
            err,
            MultisigPolicyError::ThresholdExceedsTotal {
                threshold: 4,
                total_weight: 3
            }
        );
        let policy = MultisigPolicy::new(2, member_keys).expect("policy");
        assert_eq!(policy.threshold(), 2);
        assert_eq!(policy.total_weight(), 3);
        assert_eq!(policy.version(), MultisigPolicy::CURRENT_VERSION);
    }
    #[test]
    fn multisig_member_index_matches_linear_lookup_in_mixed_policy() {
        let algorithms = [
            Algorithm::Secp256k1,
            Algorithm::Ed25519,
            #[cfg(feature = "bls")]
            Algorithm::BlsNormal,
            Algorithm::Ed25519,
        ];
        let members = algorithms
            .into_iter()
            .enumerate()
            .map(|(index, algorithm)| {
                let signer = checked_random_keypair_with_algorithm(algorithm);
                MultisigMember::new(
                    signer.public_key().clone(),
                    u16::try_from(index + 1).unwrap(),
                )
                .unwrap()
            })
            .collect();
        let policy = MultisigPolicy::new(3, members).unwrap();
        let unknown = checked_random_public_key();
        let mut discarded = unknown.clone();
        discarded.zeroize_for_confidential_discard();
        for signer in policy
            .members()
            .iter()
            .map(MultisigMember::public_key)
            .chain([&unknown, &discarded])
        {
            let expected = policy
                .members()
                .iter()
                .find(|member| member.public_key() == signer)
                .map(MultisigMember::weight);
            assert_eq!(
                policy
                    .member_index(signer)
                    .map(|index| policy.members()[index].weight()),
                expected
            );
            let expected_index = policy
                .members()
                .iter()
                .position(|member| member.public_key() == signer);
            assert_eq!(policy.member_index(signer), expected_index);
        }
    }
    #[test]
    fn controller_account_id_and_commitment() {
        // Vectors V1 and V5 of `specs/account_id_commitment.md` section 10.
        let key = |text: &str| {
            PublicKey::from_bytes(Algorithm::Ed25519, &hex::decode(text).unwrap()).unwrap()
        };
        let test1 = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";
        let test2 = "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c";
        let test3 = "fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025";
        let single = AccountController::single(key(test1));
        assert_eq!(single.account_id(), Ok(AccountId::new(key(test1))));
        assert_eq!(
            hex::encode(single.commitment_id_bytes().unwrap()),
            "0401e8e885793cf8f8c9b48b2c06414ccadc8ca9490abe2fad797c796e0104e177536156d6a62d923013882c2307bc486e10"
        );
        let members = [test1, test2, test3].map(|text| MultisigMember::new(key(text), 1).unwrap());
        let policy = MultisigPolicy::new(2, members.to_vec()).unwrap();
        let multisig = AccountController::multisig(policy.clone());
        assert_eq!(multisig.account_id(), Ok(AccountId::new_multisig(policy)));
        assert_eq!(
            hex::encode(multisig.commitment_id_bytes().unwrap()),
            "0c00b291ae61e5412a137f0f10381d4fb2e2c7c42357d7148425d204c390042ce0d4d67682b13a50d03649f1ff5a86b7cc92"
        );
        let mut wiped = single;
        wiped.zeroize_for_confidential_discard();
        assert_eq!(
            wiped.commitment_id_bytes(),
            Err(CommitmentInputError::MalformedKey)
        );
        // No account and no panic for the wiped key, and no ID binds it.
        assert_eq!(wiped.account_id(), Err(CommitmentInputError::MalformedKey));
        assert!(!AccountId::new(key(test1)).is_bound_to(&wiped));
    }
    #[test]
    fn multisig_member_confidential_discard_is_idempotent() {
        let mut member = MultisigMember::new(checked_random_public_key(), 7).expect("member");

        for _ in 0..2 {
            member.zeroize_for_confidential_discard();
            assert_eq!(member.weight, 0);
            assert!(member.public_key.try_to_bytes().is_err());
        }
    }
    #[test]
    fn multisig_policy_confidential_discard_wipes_members_and_allocation_idempotently() {
        let members = vec![
            MultisigMember::new(checked_random_public_key(), 2).expect("member"),
            MultisigMember::new(checked_random_public_key(), 3).expect("member"),
        ];
        let mut policy = MultisigPolicy::new(4, members).expect("policy");
        assert!(policy.members.capacity() >= 2);

        for _ in 0..2 {
            policy.zeroize_for_confidential_discard();
            assert_eq!(policy.version, 0);
            assert_eq!(policy.threshold, 0);
            assert!(policy.members.is_empty());
            assert_eq!(policy.members.capacity(), 0);
        }
    }
    #[test]
    fn multisig_policy_rejects_duplicates() {
        let key = checked_random_public_key();
        let members = vec![
            MultisigMember::new(key.clone(), 1).expect("member"),
            MultisigMember::new(key, 1).expect("member"),
        ];
        assert_eq!(
            MultisigPolicy::new(1, members).unwrap_err(),
            MultisigPolicyError::DuplicateMember
        );
    }
    #[test]
    fn multisig_policy_serialized_version_check() {
        let member = MultisigMember::new(checked_random_public_key(), 1).expect("member");
        assert_eq!(
            MultisigPolicy::from_serialized(2, 1, vec![member.clone()]).unwrap_err(),
            MultisigPolicyError::UnsupportedVersion(2)
        );
        let ok = MultisigPolicy::from_serialized(1, 1, vec![member]).expect("policy");
        assert_eq!(ok.version(), 1);
    }
    #[test]
    fn multisig_policy_digest_matches_shared_council_vector() {
        let members = [
            (
                "ed012068F4B6017D0F876A55C80A82B8388A54AAD264D367269E2DE8BE079C935B5F96",
                1,
            ),
            (
                "ed01207EA0E3BD52E207C9D3B0EBA65C0704E66FCA2D8E165A175218B174FC4160E413",
                1,
            ),
            (
                "ed0120884B8857F4EAA1613C61504DB34D4BEAF346517A0E31DE3CDDD4D9B4201D9D0B",
                2,
            ),
        ]
        .into_iter()
        .map(|(key, weight)| {
            MultisigMember::new(key.parse().expect("shared fixture key"), weight).expect("member")
        })
        .collect();
        let policy = MultisigPolicy::new(3, members).expect("shared council policy");
        assert_eq!(
            hex::encode_upper(policy.try_digest_blake2b256().expect("digest")),
            "3CA0D464D52713DD60DDAA55B3B3F49A6EF114574864E2AADE63114C4DB06B9F",
            "canonical address digest must retain the shared SDK vector bytes",
        );
    }
    #[test]
    fn multisig_policy_ctap2_encoding_and_digest_are_stable() {
        let members: Vec<MultisigMember> = (0..3)
            .map(|seed| {
                let seed_byte = u8::try_from(seed).expect("seed fits u8");
                let bytes = vec![seed_byte.saturating_add(1); 32];
                let (public_key, _) = KeyPair::try_from_seed(bytes, Algorithm::Ed25519)
                    .expect("derive checked multisig fixture keypair")
                    .into_parts();
                MultisigMember::new(public_key, seed + 1).expect("member")
            })
            .collect();
        let policy = MultisigPolicy::new(3, members).expect("policy");
        let encoded = policy.try_encode_ctap2().expect("fallible CTAP2 encoding");
        assert_eq!(encoded, policy.encode_ctap2());
        assert!(
            !encoded.is_empty(),
            "CTAP2 encoding must produce a non-empty payload"
        );
        assert_eq!(
            encoded[0], 0xA3,
            "CTAP2 encoding should begin with a 3-field map header"
        );
        let digest = policy
            .try_digest_blake2b256()
            .expect("fallible CTAP2 digest");
        assert_ne!(
            digest, [0u8; CTAP2_POLICY_DIGEST_LEN],
            "digest must not be zeroed"
        );
        assert_eq!(
            digest,
            policy.digest_blake2b256(),
            "digest computation must be deterministic"
        );
    }
}
