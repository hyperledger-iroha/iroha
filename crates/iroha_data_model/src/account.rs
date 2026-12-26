//! Structures, traits and impls related to `Account`s.
pub use self::{
    model::*,
    recovery::{
        AccountRecoveryPolicy, AccountRecoveryPolicyError, AccountRecoveryRequest,
        AccountRecoveryStatus, RecoveryGuardian,
    },
    rekey::{
        AccountAlias, AccountAliasDomain, AccountRekeyRecord, AccountRekeyRecordError,
        AccountRekeyTransitionProvenance,
    },
};
pub use admission::{
    AccountAdmissionMode, AccountAdmissionPolicy, DEFAULT_MAX_IMPLICIT_ACCOUNT_CREATIONS_PER_TX,
};
use core::fmt;
use iroha_crypto::{Algorithm, Hash, PublicKey};
use iroha_data_model_derive::{IdEqOrdHash, model};
use iroha_primitives::json::Json;
use iroha_schema::IntoSchema;
use norito::codec::{Decode, Encode};
use std::{format, str::FromStr, string::String, vec::Vec};
pub mod address;
pub mod admission;
pub(crate) mod borrowed_decode;
pub mod commitment;
pub mod controller;
pub mod curve;
pub mod protocol_domains;

mod i105_json;
pub mod recovery;
pub mod rekey;
pub mod signer_binding;
pub mod signing_key;
pub mod witness;
use crate::{
    HasMetadata, Identifiable, IntoKeyValue, Registered, Registrable,
    common::{Owned, Ref},
    nexus::UniversalAccountId,
};
pub use address::{AccountAddress, AccountAddressError, AccountAddressErrorCode};
pub use commitment::{
    AccountAlgorithmError, AccountClass, AccountIdBytes, AccountIdBytesError, CommitmentInputError,
    CommitmentMember,
};
pub use controller::{
    AccountController, MULTISIG_POLICY_MAX_ENCODED_BYTES_V1, MultisigMember, MultisigPolicy,
    MultisigPolicyError,
};
use iroha_model_base::metadata::Metadata;
use iroha_model_base::{error::ParseError, name::Name};
pub use protocol_domains::ProtocolDomain;
pub use signer_binding::{SignerKeyError, SignerPolicyError};
pub use witness::{
    AuthorityWitness, AuthorityWitnessMember, AuthorityWitnessPolicy, AuthorityWitnessPolicyRef,
    AuthorityWitnessRef, WitnessKeyError, WitnessStructureError,
};
#[model]
mod model {
    use super::*;
    use crate::account::rekey::AccountAlias;
    /// Canonical domainless account identity: the fixed 50-byte commitment of
    /// `specs/account_id_commitment.md` section 2, `header · curve_id · digest`.
    ///
    /// An ID names its class and, for a single-key ID, the algorithm of its
    /// key; it yields no key or policy. The controller travels separately, as
    /// a transaction's witness or the account's controller record, and binds
    /// when its commitment is this ID ([`AccountId::is_bound_to`]).
    ///
    /// # Examples
    ///
    /// ```rust
    /// use iroha_crypto::{Algorithm, KeyPair};
    /// use iroha_data_model::account::AccountId;
    ///
    /// let keypair = KeyPair::try_from_seed(vec![0xAB; 32], Algorithm::Ed25519)
    ///     .expect("valid fixture seed");
    /// let id = AccountId::new(keypair.public_key().clone());
    /// assert_eq!(id.id_bytes().as_bytes().len(), 50);
    /// ```
    // Preserve explicit cloning at API boundaries even though the ID is fixed-size.
    #[allow(missing_copy_implementations)]
    #[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, norito::NoritoSchema)]
    #[norito_schema(name = "iroha_data_model::account::model::AccountId")]
    pub struct AccountId {
        /// The ID bytes. `Ord` is their lexicographic order (section 2.3).
        pub(super) id: AccountIdBytes,
    }
    /// Account entity is an authority which is used to execute `Iroha Special Instructions`.
    #[derive(derive_more::Debug, Clone, IdEqOrdHash, Decode, Encode, IntoSchema)]
    #[allow(clippy::multiple_inherent_impl)]
    #[derive(crate :: DeriveJsonSerialize, crate :: DeriveJsonDeserialize)]
    #[norito(no_fast_from_json)]
    #[derive(norito::NoritoSchema)]
    #[norito_schema(name = "iroha_data_model::account::model::Account")]
    pub struct Account {
        /// Identification of the [`Account`].
        pub id: AccountId,
        /// Metadata of this account as a key-value store.
        pub metadata: Metadata,
        /// Stable alias under which the account is addressed (if provided).
        #[norito(required)]
        pub label: Option<AccountAlias>,
        /// Universal account identifier bound to this account (if registered in Nexus).
        #[norito(required)]
        pub uaid: Option<crate::nexus::UniversalAccountId>,
        /// Opaque identifiers bound to this account's UAID.
        pub opaque_ids: Vec<OpaqueAccountId>,
    }
    /// Builder submitted in a transaction to register a canonical domainless account.
    #[derive(derive_more::Debug, Clone, IdEqOrdHash, Decode, Encode, IntoSchema)]
    #[allow(clippy::multiple_inherent_impl)]
    #[derive(crate :: DeriveJsonSerialize)]
    #[norito(no_fast_from_json)]
    #[derive(norito::NoritoSchema)]
    #[norito_schema(name = "iroha_data_model::account::model::NewAccount")]
    pub struct NewAccount {
        /// Canonical domainless account identity.
        pub id: AccountId,
        /// The controller the registration reveals, written to the controller
        /// record (`world.account_controllers`, `specs/account_id_commitment.md`
        /// sections 7.1 and 7.3). It must bind to `id`; a multisig account must
        /// carry it, a protocol account never does, and a single-key account
        /// registered without it is recorded when it first signs.
        #[norito(required)]
        pub controller: Option<AccountController>,
        /// Metadata supplied during registration.
        pub metadata: Metadata,
        /// Stable alias under which the account is addressed (if provided).
        #[norito(required)]
        pub label: Option<AccountAlias>,
        /// Universal account identifier bound to this account (if registered in Nexus).
        #[norito(required)]
        pub uaid: Option<crate::nexus::UniversalAccountId>,
        /// Opaque identifiers bound to this account's UAID.
        pub opaque_ids: Vec<OpaqueAccountId>,
    }
}
/// Failure of the sole canonical I105 account text parser.
///
/// The parser charges no decode allocation: its only resource refusal is the
/// fieldless input bound of `AccountIdBytes::from_i105`. Diagnostic codes are
/// projected only at a display or telemetry boundary; they grant no new
/// admission provenance.
#[derive(Clone, Debug)]
pub enum AccountIdParseError {
    /// Text is not one exact canonical I105 account literal.
    InvalidFormat,
    /// The ID parser's refusal of the literal.
    Address(AccountAddressError),
}
impl AccountIdParseError {
    /// Stable diagnostic label, without discarding the owned error.
    #[must_use]
    pub const fn code_str(&self) -> &'static str {
        match self {
            Self::InvalidFormat => ERR_ACCOUNT_LITERAL_FORMAT,
            Self::Address(error) => error.code_str(),
        }
    }
    /// Whether canonical account work was refused by its decode admission.
    #[must_use]
    pub const fn is_decode_resource_limit(&self) -> bool {
        matches!(self, Self::Address(error) if error.is_decode_resource_limit())
    }
}
impl fmt::Display for AccountIdParseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.code_str())
    }
}
impl std::error::Error for AccountIdParseError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Address(error) => Some(error),
            Self::InvalidFormat => None,
        }
    }
}

impl iroha_schema::TypeId for AccountId {
    fn id() -> String {
        "AccountId".to_owned()
    }
}
/// The schema of an ID is that of its Norito payload, a `Vec<u8>` of the 50
/// ID bytes (section 2.3).
impl IntoSchema for AccountId {
    fn type_name() -> iroha_schema::Ident {
        "AccountId".to_owned()
    }
    fn update_schema_map(map: &mut iroha_schema::MetaMap) {
        if !map.insert::<Self>(iroha_schema::Metadata::Vec(iroha_schema::VecMeta {
            ty: core::any::TypeId::of::<u8>(),
        })) {
            return;
        }
        <u8 as IntoSchema>::update_schema_map(map);
    }
}

impl norito::json::FastJsonWrite for AccountId {
    fn write_json(&self, out: &mut String) {
        out.push('"');
        let Ok(()) = self.id.visit_i105(address::chain_discriminant(), |piece| {
            out.push_str(piece);
            Ok::<(), core::convert::Infallible>(())
        });
        out.push('"');
    }
    fn write_json_to(
        &self,
        out: &mut dyn norito::json::JsonWriteSink,
    ) -> Result<(), norito::json::BoundedJsonError> {
        i105_json::write_bounded(self, out)
    }
}

impl norito::json::JsonDeserialize for AccountId {
    fn json_deserialize(
        parser: &mut norito::json::Parser<'_>,
    ) -> Result<Self, norito::json::Error> {
        let value = parser.parse_string()?;
        account_id_from_json_str(&value)
    }

    fn json_from_value(value: &norito::json::Value) -> Result<Self, norito::json::Error> {
        let norito::json::Value::String(value) = value else {
            return Err(invalid_account_id_json());
        };
        account_id_from_json_str(value)
    }
}

impl norito::json::JsonObjectKey for AccountId {
    fn visit_json_key_text<E>(
        &self,
        mut visitor: impl FnMut(&str) -> Result<(), E>,
    ) -> Result<(), E> {
        visitor(&self.id.to_i105(address::chain_discriminant()))
    }

    fn visit_json_key_text_checked(
        &self,
        visitor: impl FnMut(&str) -> Result<(), norito::json::BoundedJsonError>,
    ) -> Result<(), norito::json::BoundedJsonError> {
        i105_json::visit_key_text(self, visitor)
    }
}

impl norito::json::JsonObjectKeyOwned for AccountId {
    fn from_json_key_text(key: &str) -> Result<Self, norito::json::Error> {
        account_id_from_json_str(key)
    }
}

fn account_id_from_json_str(value: &str) -> Result<AccountId, norito::json::Error> {
    reserve_account_literal_json_decode(value)?;
    AccountId::parse_encoded(value).map_err(|error| match error {
        AccountIdParseError::Address(error) if error.is_decode_resource_limit() => {
            address::map_account_address_json_error(error)
        }
        _ => invalid_account_id_json(),
    })
}

fn invalid_account_id_json() -> norito::json::Error {
    norito::json::Error::WithPos {
        msg: "invalid I105 account identifier",
        byte: 0,
        line: 1,
        col: 1,
    }
}

/// Reserve, in the active Norito decode scope, the scratch an I105 parse of `literal` retains.
///
/// [`AccountId::parse_encoded`] charges no decode allocation of its own. A decoder that reads a
/// committed account literal outside this crate's JSON codec, which reserves it the same way,
/// calls this first, so the parse is charged as a JSON decode of that literal is.
///
/// # Errors
///
/// The active scope's original refusal, or [`norito::json::Error::DecodeResourceLimit`] when the
/// bound overflows.
pub fn reserve_account_literal_decode(literal: &str) -> Result<(), norito::Error> {
    let bytes = commitment::i105_decode_scratch(literal).ok_or(norito::Error::Json(
        norito::json::Error::DecodeResourceLimit,
    ))?;
    norito::core::reserve_decode_allocation(bytes)
}

pub(super) fn reserve_account_literal_json_decode(
    literal: &str,
) -> Result<(), norito::json::Error> {
    let bytes =
        commitment::i105_decode_scratch(literal).ok_or(norito::json::Error::DecodeResourceLimit)?;
    norito::core::reserve_decode_allocation(bytes).map_err(|error| {
        // SPEC: §13.4 DM56 replaces the reservation's original scoped refusal
        // with a fieldless bound.
        if cfg!(all(test, sumeragi_model_mutation = "DM56")) {
            return norito::json::Error::DecodeResourceLimit;
        }
        norito::json::Error::from_decode_resource(error)
    })
}

impl norito::json::JsonDeserialize for NewAccount {
    fn json_deserialize(
        parser: &mut norito::json::Parser<'_>,
    ) -> Result<Self, norito::json::Error> {
        use norito::json::MapVisitor;
        let mut visitor = MapVisitor::new(parser)?;
        let mut id: Option<AccountId> = None;
        let mut controller: Option<Option<AccountController>> = None;
        let mut metadata: Option<Metadata> = None;
        let mut label: Option<Option<AccountAlias>> = None;
        let mut uaid: Option<Option<UniversalAccountId>> = None;
        let mut opaque_ids: Option<Vec<OpaqueAccountId>> = None;
        while let Some(key) = visitor.next_key()? {
            match key.as_str() {
                "id" => {
                    if id.is_some() {
                        return Err(norito::json::Error::duplicate_field("id"));
                    }
                    id = Some(visitor.parse_value::<AccountId>()?);
                }
                "controller" => {
                    if controller.is_some() {
                        return Err(norito::json::Error::duplicate_field("controller"));
                    }
                    controller = Some(visitor.parse_value::<Option<AccountController>>()?);
                }
                "metadata" => {
                    if metadata.is_some() {
                        return Err(norito::json::Error::duplicate_field("metadata"));
                    }
                    metadata = Some(visitor.parse_value::<Metadata>()?);
                }
                "label" => {
                    if label.is_some() {
                        return Err(norito::json::Error::duplicate_field("label"));
                    }
                    label = Some(visitor.parse_value::<Option<AccountAlias>>()?);
                }
                "uaid" => {
                    if uaid.is_some() {
                        return Err(norito::json::Error::duplicate_field("uaid"));
                    }
                    uaid = Some(visitor.parse_value::<Option<UniversalAccountId>>()?);
                }
                "opaque_ids" => {
                    if opaque_ids.is_some() {
                        return Err(norito::json::Error::duplicate_field("opaque_ids"));
                    }
                    opaque_ids = Some(visitor.parse_value::<Vec<OpaqueAccountId>>()?);
                }
                other => return Err(norito::json::Error::unknown_field(other.to_owned())),
            }
        }
        visitor.finish()?;
        let id = id.ok_or_else(|| norito::json::Error::missing_field("id"))?;
        Ok(Self {
            id,
            controller: controller
                .ok_or_else(|| norito::json::Error::missing_field("controller"))?,
            metadata: metadata.ok_or_else(|| norito::json::Error::missing_field("metadata"))?,
            label: label.ok_or_else(|| norito::json::Error::missing_field("label"))?,
            uaid: uaid.ok_or_else(|| norito::json::Error::missing_field("uaid"))?,
            opaque_ids: opaque_ids
                .ok_or_else(|| norito::json::Error::missing_field("opaque_ids"))?,
        })
    }
}
/// Opaque identifier that maps to a UAID without disclosing raw PII.
#[derive(
    Debug,
    Clone,
    Copy,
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
#[repr(transparent)]
#[norito(decode_from_slice)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::account::OpaqueAccountId")]
pub struct OpaqueAccountId(Hash);
impl OpaqueAccountId {
    /// Construct an opaque identifier from a pre-hashed value.
    #[must_use]
    pub fn from_hash(hash: Hash) -> Self {
        Self(hash)
    }
    /// Borrow the underlying hash.
    #[must_use]
    pub fn as_hash(&self) -> &Hash {
        &self.0
    }
}
impl fmt::Display for OpaqueAccountId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "opaque:{}", self.0)
    }
}
impl From<Hash> for OpaqueAccountId {
    fn from(value: Hash) -> Self {
        Self::from_hash(value)
    }
}
impl From<OpaqueAccountId> for Hash {
    fn from(value: OpaqueAccountId) -> Self {
        value.0
    }
}
impl FromStr for OpaqueAccountId {
    type Err = ParseError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let hex_literal = s.strip_prefix("opaque:").ok_or_else(|| {
            ParseError::new("opaque account id must use `opaque:<lowercase-hex>`")
        })?;
        if hex_literal.len() != Hash::LENGTH * 2
            || !hex_literal
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(ParseError::new(
                "opaque account id must use `opaque:<lowercase-hex>`",
            ));
        }
        let opaque = Hash::from_str(hex_literal)
            .map(Self::from_hash)
            .map_err(|_| ParseError::new("opaque account id hash is invalid"))?;
        if opaque.to_string() != s {
            return Err(ParseError::new(
                "opaque account id must use `opaque:<lowercase-hex>`",
            ));
        }
        Ok(opaque)
    }
}

/// The payload of a `Vec<u8>` of the 50 ID bytes, with no wrapper (section
/// 2.3): a count of 50 (eight little-endian bytes in the minor-0 layouts, a
/// varint in the dense layout), then the bytes.
impl norito::SerializePayload for AccountId {
    fn serialize(&self, writer: &mut norito::core::Encoder<'_>) -> Result<(), norito::Error> {
        norito::core::SerializePayload::serialize(&self.id.as_ref(), writer)
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        norito::core::SerializePayload::encoded_len_hint(&self.id.as_ref())
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        norito::core::SerializePayload::encoded_len_exact(&self.id.as_ref())
    }
}

/// The codec error of bytes the section 2.3 parser refuses. It carries the
/// parser's stable code and allocates nothing.
fn account_id_decode_error(error: AccountIdBytesError) -> norito::Error {
    norito::Error::InvalidValue {
        context: error.code(),
    }
}

/// Reads the counted bytes under the active decode limits, then runs the
/// section 2.3 parser. A count other than 50 gets the parser's error for those
/// bytes; nothing else is decoded.
impl<'de> norito::DeserializePayload<'de> for AccountId {
    fn deserialize(archived: &'de norito::core::Archived<Self>) -> Self {
        Self::try_deserialize(archived)
            .expect("AccountId deserialization must succeed for valid archives")
    }
    fn try_deserialize(archived: &'de norito::core::Archived<Self>) -> Result<Self, norito::Error> {
        let bytes = <Vec<u8> as norito::DeserializePayload>::try_deserialize(archived.cast())?;
        AccountIdBytes::parse(&bytes)
            .map(Self::from_id_bytes)
            .map_err(account_id_decode_error)
    }
}
impl<'a> norito::core::DecodeFromSlice<'a> for AccountId {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), norito::core::Error> {
        let (id, used) = <&[u8] as norito::core::DecodeFromSlice>::decode_from_slice(bytes)?;
        let id = AccountIdBytes::parse(id).map_err(account_id_decode_error)?;
        Ok((Self::from_id_bytes(id), used))
    }
}
/// Read-only reference to [`Account`]. Used in query filters to avoid copying.
pub type AccountEntry<'world> = Ref<'world, AccountId, AccountValue>;
/// Canonical account data stored in the world state without duplicating the identifier.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    crate :: DeriveJsonSerialize,
    crate :: DeriveJsonDeserialize,
)]
#[norito(no_fast_from_json)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::account::AccountDetails")]
pub struct AccountDetails {
    /// Arbitrary metadata attached to the account.
    pub metadata: Metadata,
    /// Stable alias referenced by rekey records.
    #[norito(required)]
    pub label: Option<rekey::AccountAlias>,
    /// Universal account identifier bound to this account, when applicable.
    #[norito(required)]
    pub uaid: Option<UniversalAccountId>,
    /// Opaque identifiers mapped to this account's UAID.
    pub opaque_ids: Vec<OpaqueAccountId>,
}
impl AccountDetails {
    /// Construct a new account details record.
    #[must_use]
    pub fn new(
        metadata: Metadata,
        label: Option<rekey::AccountAlias>,
        uaid: Option<UniversalAccountId>,
        opaque_ids: Vec<OpaqueAccountId>,
    ) -> Self {
        Self {
            metadata,
            label,
            uaid,
            opaque_ids,
        }
    }
    /// Get a reference to the attached metadata.
    #[must_use]
    pub fn metadata(&self) -> &Metadata {
        &self.metadata
    }
    /// Get a mutable reference to the attached metadata.
    #[must_use]
    pub fn metadata_mut(&mut self) -> &mut Metadata {
        &mut self.metadata
    }
    /// Insert a metadata key/value pair, returning the previous value if present.
    pub fn insert(&mut self, key: Name, value: Json) -> Option<Json> {
        self.metadata.insert(key, value)
    }
    /// Remove a metadata entry by key, returning the removed value if present.
    #[cfg(feature = "transparent_api")]
    pub fn remove(&mut self, key: &Name) -> Option<Json> {
        self.metadata.remove(key)
    }
    /// Borrow the stable account alias, if assigned.
    #[must_use]
    pub fn label(&self) -> Option<&rekey::AccountAlias> {
        self.label.as_ref()
    }
    /// Set or clear the stable account alias.
    pub fn set_label(&mut self, label: Option<rekey::AccountAlias>) {
        self.label = label;
    }
    /// Borrow the universal account identifier attached to this account.
    #[must_use]
    pub fn uaid(&self) -> Option<&UniversalAccountId> {
        self.uaid.as_ref()
    }
    /// Assign a universal account identifier to this record.
    pub fn set_uaid(&mut self, uaid: Option<UniversalAccountId>) {
        self.uaid = uaid;
    }
    /// Borrow the opaque identifiers bound to this account.
    #[must_use]
    pub fn opaque_ids(&self) -> &[OpaqueAccountId] {
        &self.opaque_ids
    }
    /// Replace the opaque identifiers bound to this account.
    pub fn set_opaque_ids(&mut self, opaque_ids: Vec<OpaqueAccountId>) {
        self.opaque_ids = opaque_ids;
    }
}
impl Default for AccountDetails {
    fn default() -> Self {
        Self::new(Metadata::default(), None, None, Vec::new())
    }
}
/// [`Account`] without `id`. Needed only for the world-state account map to reduce memory usage. In
/// other places use [`Account`] directly.
pub type AccountValue = Owned<AccountDetails>;
const ERR_ACCOUNT_LITERAL_FORMAT: &str = "AccountId must use a canonical I105 literal";
impl AccountId {
    /// The ID of the single key `signatory` (section 3.2).
    ///
    /// # Panics
    ///
    /// For a key that cannot expose its algorithm and payload, which only a key
    /// wiped by `PublicKey::zeroize_for_confidential_discard` is.
    #[inline]
    #[must_use]
    pub fn new(signatory: PublicKey) -> Self {
        let (algorithm, payload) = signatory
            .borrowed_parts()
            .expect("an account key exposes its algorithm and payload");
        Self::from_id_bytes(
            AccountIdBytes::single_key(algorithm, payload)
                .expect("a public key payload fits the commitment's u16 length"),
        )
    }
    /// The ID of the multisig policy `policy` (section 3.2).
    ///
    /// # Panics
    ///
    /// For a policy holding a wiped key. Every policy `MultisigPolicy`'s
    /// constructors return meets the commitment's shape rules.
    #[inline]
    #[must_use]
    pub fn new_multisig(policy: MultisigPolicy) -> Self {
        AccountController::Multisig(policy)
            .account_id()
            .expect("a multisig policy with live keys has a commitment")
    }
    /// The account whose ID bytes are `id`. Every parsed ID is an account ID,
    /// including a single-key ID whose curve byte no algorithm has.
    #[inline]
    #[must_use]
    pub const fn from_id_bytes(id: AccountIdBytes) -> Self {
        Self { id }
    }
    /// The 50 ID bytes.
    #[inline]
    #[must_use]
    pub const fn id_bytes(&self) -> &AccountIdBytes {
        &self.id
    }
    /// Convenience alias for [`Self::new`].
    #[inline]
    #[must_use]
    pub fn of(signatory: PublicKey) -> Self {
        Self::new(signatory)
    }
    /// The protocol account derived from the registered `domain` and `fields`
    /// (`specs/account_id_commitment.md` sections 2.2 and 3.2).
    ///
    /// A protocol account has no controller and never signs. Only
    /// [`protocol_domains`] can name a domain, so no account is derived from
    /// an unregistered one.
    #[must_use]
    pub fn protocol(domain: ProtocolDomain, fields: &[&[u8]]) -> Self {
        Self::from_id_bytes(AccountIdBytes::protocol(domain, fields))
    }
    /// The class of this account, read from the header byte (section 2.2).
    #[must_use]
    pub const fn class(&self) -> AccountClass {
        self.id.class()
    }
    /// The clear curve byte of a single-key ID; `None` for other classes.
    #[must_use]
    pub const fn curve_id(&self) -> Option<u8> {
        self.id.curve_id()
    }
    /// The algorithm named by a single-key ID's curve byte (section 2.3).
    ///
    /// # Errors
    ///
    /// [`AccountAlgorithmError::NotSingleKey`] for other classes, and
    /// [`AccountAlgorithmError::UnassignedCurve`] for a curve byte no
    /// algorithm has.
    pub fn single_key_algorithm(&self) -> Result<Algorithm, AccountAlgorithmError> {
        self.id.single_key_algorithm()
    }
    /// Whether `controller` controls this account: whether its commitment is
    /// this ID (section 5.1). A controller holding a wiped key controls none.
    #[must_use]
    pub fn is_bound_to(&self, controller: &AccountController) -> bool {
        controller
            .commitment_id_bytes()
            .is_ok_and(|committed| committed == self.id)
    }
    /// Visit the exact nested allocation made when this identifier is copied
    /// into an admitted retained owner: none. The 50 ID bytes are inline.
    ///
    /// # Errors
    /// None; the signature is kept for the admission owners that sum layouts.
    #[allow(clippy::unnecessary_wraps)]
    pub fn for_each_admission_clone_layout(
        &self,
        _visit: impl FnMut(std::alloc::Layout),
    ) -> Result<(), norito::core::Error> {
        Ok(())
    }
    /// Clone this identifier for an independently prepaid owner. Nothing is
    /// allocated (see [`Self::for_each_admission_clone_layout`]).
    ///
    /// # Errors
    /// None; the signature is kept for the admission owners.
    #[allow(clippy::unnecessary_wraps)]
    pub fn try_clone_for_admission(&self) -> Result<Self, norito::core::Error> {
        Ok(self.clone())
    }
    /// Borrow this account identifier.
    #[inline]
    #[must_use]
    pub fn account(&self) -> &Self {
        self
    }
    /// Return the canonical subject identity for this account.
    #[inline]
    #[must_use]
    pub fn subject_id(&self) -> Self {
        self.clone()
    }
    /// Wipe the ID bytes before discarding a confidential account copy.
    ///
    /// The identifier intentionally becomes invalid (all zero, which no parser
    /// accepts) and must not be used after this call. It is reserved for
    /// decrypted restricted payload containers.
    pub fn zeroize_for_confidential_discard(&mut self) {
        self.id.zeroize_for_confidential_discard();
    }
    /// The address payload of this account: its ID bytes.
    ///
    /// # Errors
    ///
    /// None; the signature is kept for the address consumers.
    #[inline]
    pub fn to_account_address(&self) -> Result<AccountAddress, AccountAddressError> {
        AccountAddress::from_account_id(self)
    }
    /// Encode the account as an I105 literal for the provided chain
    /// discriminant (section 2.4).
    ///
    /// # Errors
    ///
    /// None; the signature is kept for the text consumers.
    #[inline]
    pub fn to_i105_for_discriminant(
        &self,
        network_prefix: u16,
    ) -> Result<String, AccountAddressError> {
        Ok(self.id.to_i105(network_prefix))
    }
    /// Encode the account as canonical I105 using the configured chain discriminant.
    ///
    /// # Errors
    ///
    /// None; the signature is kept for the text consumers.
    #[inline]
    pub fn canonical_i105(&self) -> Result<String, AccountAddressError> {
        self.to_i105_for_discriminant(address::chain_discriminant())
    }
    /// Encode the account as canonical lowercase hexadecimal: `0x` and 100
    /// digits.
    ///
    /// # Errors
    ///
    /// None; the signature is kept for the text consumers.
    #[inline]
    pub fn to_canonical_hex(&self) -> Result<String, AccountAddressError> {
        Ok(self.id.to_canonical_hex())
    }
    /// Parse a canonical I105 account identifier of the configured chain.
    ///
    /// Canonical I105 literals are accepted.
    /// Domain-qualified identifiers, canonical hex, dotted or non-canonical I105 literals,
    /// aliases, UAIDs, opaque account literals, retired embedded-controller
    /// literals and non-I105 envelopes are rejected.
    ///
    /// # Errors
    ///
    /// [`AccountIdParseError::InvalidFormat`] for text that is not an I105
    /// literal at all (missing or unreadable sentinel, foreign characters,
    /// wrong length, including a numeric sentinel with a leading zero), and
    /// [`AccountIdParseError::Address`] with the parser's error for a literal
    /// that is refused on its checksum, chain or header byte (a retired
    /// literal reports `ERR_INVALID_NORM_VERSION`).
    pub fn parse_encoded(input: &str) -> Result<Self, AccountIdParseError> {
        if input.is_empty()
            || input.trim() != input
            || input.contains('@')
            || input.starts_with("0x")
            || input.starts_with("0X")
        {
            return Err(AccountIdParseError::InvalidFormat);
        }
        AccountIdBytes::from_i105_for_discriminant(input, address::chain_discriminant())
            .map(Self::from_id_bytes)
            .map_err(|error| match error {
                AccountIdBytesError::MissingI105Sentinel
                | AccountIdBytesError::I105TooShort
                | AccountIdBytesError::InvalidI105Char(_)
                | AccountIdBytesError::UnsupportedAddressFormat
                | AccountIdBytesError::InvalidLength => AccountIdParseError::InvalidFormat,
                error => AccountIdParseError::Address(error.into()),
            })
    }
    /// Canonicalise a textual identifier into the i105 form.
    ///
    /// # Errors
    /// The parser's error.
    pub fn canonicalize(input: &str) -> Result<String, AccountIdParseError> {
        Self::parse_encoded(input)?
            .canonical_i105()
            .map_err(AccountIdParseError::Address)
    }
}
impl fmt::Display for AccountId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let i105 = self.canonical_i105().map_err(|_| fmt::Error)?;
        f.write_str(&i105)
    }
}
impl fmt::Debug for AccountId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}
const _: fn() = || {
    fn assert_decode<'a, T: norito::core::DecodeFromSlice<'a>>() {}
    fn assert_account() {
        assert_decode::<AccountId>();
    }
    let _ = assert_account;
};
impl Account {
    /// Construct a registration builder for a canonical domainless account.
    #[inline]
    #[must_use]
    pub fn new(id: AccountId) -> <Self as Registered>::With {
        <Self as Registered>::With::new(id)
    }
    /// Borrow the canonical account alias, if one is assigned.
    #[inline]
    #[must_use]
    pub fn label(&self) -> Option<&rekey::AccountAlias> {
        self.label.as_ref()
    }
    /// Borrow the universal account identifier, if assigned.
    #[inline]
    #[must_use]
    pub fn uaid(&self) -> Option<&UniversalAccountId> {
        self.uaid.as_ref()
    }
    /// Borrow the opaque identifiers bound to this account.
    #[inline]
    #[must_use]
    pub fn opaque_ids(&self) -> &[OpaqueAccountId] {
        &self.opaque_ids
    }
}
#[cfg(feature = "transparent_api")]
impl NewAccount {
    /// Convert into [`Account`]. The account row stores no controller: the
    /// registration writes [`Self::controller`] to the controller record.
    pub fn into_account(self) -> Account {
        Account {
            id: self.id,
            metadata: self.metadata,
            label: self.label,
            uaid: self.uaid,
            opaque_ids: self.opaque_ids,
        }
    }
}
impl NewAccount {
    /// Create a registration builder for a canonical domainless account.
    #[must_use]
    pub fn new(id: AccountId) -> Self {
        Self {
            id,
            controller: None,
            metadata: Metadata::default(),
            label: None,
            uaid: None,
            opaque_ids: Vec::new(),
        }
    }
    /// Create a registration builder that reveals `controller`, the account
    /// `controller.account_id()` (`specs/account_id_commitment.md` section 7.3).
    ///
    /// # Errors
    ///
    /// [`CommitmentInputError::MalformedKey`] for a controller holding a wiped
    /// key, which has no account.
    pub fn with_revealed_controller(
        controller: AccountController,
    ) -> Result<Self, CommitmentInputError> {
        Ok(Self::new(controller.account_id()?).with_controller(Some(controller)))
    }
    /// Assign or clear the controller this registration reveals.
    #[must_use]
    pub fn with_controller(mut self, controller: Option<AccountController>) -> Self {
        self.controller = controller;
        self
    }
    /// Borrow the controller this registration reveals, if any.
    #[must_use]
    pub fn controller(&self) -> Option<&AccountController> {
        self.controller.as_ref()
    }
    /// Replace metadata on this builder.
    #[must_use]
    pub fn with_metadata(mut self, metadata: Metadata) -> Self {
        self.metadata = metadata;
        self
    }
    /// Assign or replace the stable alias on this builder.
    #[must_use]
    pub fn with_label(mut self, label: Option<rekey::AccountAlias>) -> Self {
        self.label = label;
        self
    }
    /// Assign or clear the bound UAID on this builder.
    #[must_use]
    pub fn with_uaid(mut self, uaid: Option<UniversalAccountId>) -> Self {
        self.uaid = uaid;
        self
    }
    /// Replace the opaque identifier set on this builder.
    #[must_use]
    pub fn with_opaque_ids(mut self, opaque_ids: Vec<OpaqueAccountId>) -> Self {
        self.opaque_ids = opaque_ids;
        self
    }
    /// Remove the label assigned to this builder, if any.
    #[must_use]
    pub fn without_label(mut self) -> Self {
        self.label = None;
        self
    }
    /// Borrow the currently assigned alias on the builder.
    #[must_use]
    pub fn label(&self) -> Option<&rekey::AccountAlias> {
        self.label.as_ref()
    }
    /// Borrow the universal account identifier assigned on the builder, if any.
    #[must_use]
    pub fn uaid(&self) -> Option<&UniversalAccountId> {
        self.uaid.as_ref()
    }
    /// Borrow the opaque identifiers assigned on the builder.
    #[must_use]
    pub fn opaque_ids(&self) -> &[OpaqueAccountId] {
        &self.opaque_ids
    }
}
impl HasMetadata for NewAccount {
    fn metadata(&self) -> &Metadata {
        &self.metadata
    }
}
impl HasMetadata for Account {
    fn metadata(&self) -> &Metadata {
        &self.metadata
    }
}
impl Registered for Account {
    type With = NewAccount;
}
impl Registrable for NewAccount {
    type Target = Account;
    /// The account row; `Register<Account>` takes [`NewAccount::controller`]
    /// for the controller record before building it.
    fn build(self, _authority: &AccountId) -> Self::Target {
        Self::Target {
            id: self.id,
            metadata: self.metadata,
            label: self.label,
            uaid: self.uaid,
            opaque_ids: self.opaque_ids,
        }
    }
}
impl fmt::Display for Account {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // An ID yields no controller; the account's controller record
        // (`specs/account_id_commitment.md` section 7.1) is not part of it.
        write!(
            f,
            "Account{{id: {}, class: {}}}",
            self.id,
            self.id.class().as_str()
        )
    }
}
impl fmt::Display for NewAccount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.id)
    }
}
#[cfg(test)]
mod account_id_parsing_tests {
    use super::*;
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_model_base::domain::DomainId;
    use norito::{core::decode_from_bytes, to_bytes};
    fn guard_chain_discriminant() -> address::ChainDiscriminantGuard {
        address::ChainDiscriminantGuard::enter(address::chain_discriminant())
    }
    fn checked_keypair(seed: u8) -> KeyPair {
        KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
            .expect("derive checked account fixture keypair")
    }
    #[test]
    fn every_constructor_yields_the_commitment_of_its_controller() {
        let _guard_chain = guard_chain_discriminant();
        let key = checked_keypair(0xA1).public_key().clone();
        let single = AccountController::single(key.clone());
        let account = AccountId::new(key.clone());
        assert_eq!(account, single.account_id().expect("live key"));
        assert_eq!(
            *account.id_bytes(),
            single.commitment_id_bytes().expect("single-key commitment")
        );
        assert_eq!(account.class(), AccountClass::SingleKey);
        assert!(account.is_bound_to(&single));

        let members = [0xA2, 0xA3].map(|seed| {
            MultisigMember::new(checked_keypair(seed).public_key().clone(), 1)
                .expect("member with weight 1")
        });
        let policy = MultisigPolicy::new(2, members.to_vec()).expect("2-of-2 policy");
        let multisig = AccountId::new_multisig(policy.clone());
        let controller = AccountController::multisig(policy);
        assert_eq!(multisig, controller.account_id().expect("live keys"));
        assert_eq!(multisig.class(), AccountClass::Multisig);
        assert!(multisig.is_bound_to(&controller));
        assert!(!multisig.is_bound_to(&single));
        assert!(!account.is_bound_to(&controller));

        // The decoders give back the same identifier: the Norito frame, the
        // I105 literal, the canonical address and the admission clone.
        for account in [account, multisig] {
            let frame = to_bytes(&account).expect("encode account");
            assert_eq!(
                decode_from_bytes::<AccountId>(&frame).expect("decode account"),
                account
            );
            let address = account.to_account_address().expect("canonical address");
            assert_eq!(address.id_bytes(), account.id_bytes());
            assert_eq!(address.to_account_id().expect("address decodes"), account);
            let literal = account.canonical_i105().expect("i105 encode");
            assert_eq!(
                AccountId::parse_encoded(&literal).expect("literal parses"),
                account
            );
            assert_eq!(
                account.try_clone_for_admission().expect("admission clone"),
                account
            );
            let mut layouts = 0;
            account
                .for_each_admission_clone_layout(|_| layouts += 1)
                .expect("fixed layout");
            assert_eq!(layouts, 0, "an ID owns no allocation");
        }
    }
    #[test]
    fn from_str_rejects_public_key_addresses() {
        let public_key: PublicKey =
            "ed0120CE7FA46C9DCE7EA4B125E2E36BDB63EA33073E7590AC92816AE1E861B7048B03"
                .parse()
                .expect("parse public key literal");
        let raw = format!("{public_key}@banka.dataspace");
        let err = AccountId::parse_encoded(&raw)
            .expect_err("public_key@domain literals must be rejected");
        assert!(
            err.code_str().to_ascii_lowercase().contains("i105"),
            "unexpected error: {}",
            err.code_str()
        );
    }
    #[test]
    fn from_str_rejects_canonical_hex_addresses_without_domain() {
        let key_pair = checked_keypair(0xBC);
        let account = AccountId::new(key_pair.public_key().clone());
        let canonical = account.to_canonical_hex().expect("canonical hex encoding");
        let err = AccountId::parse_encoded(&canonical)
            .expect_err("canonical hex account literals must be rejected");
        assert!(
            err.code_str().to_ascii_lowercase().contains("i105"),
            "unexpected error: {}",
            err.code_str()
        );
    }
    #[test]
    fn encoded_literals_with_domain_are_rejected() {
        let _chain_guard = guard_chain_discriminant();
        let domain: DomainId =
            DomainId::try_new("fallback-domain", "universal").expect("valid domain");
        let key_pair = checked_keypair(0x5A);
        let account = AccountId::new(key_pair.public_key().clone());
        let address = AccountAddress::from_account_id(&account).expect("address encodes");
        let i105 = address
            .to_i105_for_discriminant(address::chain_discriminant())
            .expect("i105 encode");
        let canonical_hex = address.canonical_hex().expect("canonical hex encode");
        let domain_suffix = domain.to_string();
        for literal in [
            format!("{i105}@{domain_suffix}"),
            format!("{canonical_hex}@{domain_suffix}"),
        ] {
            let err = AccountId::parse_encoded(&literal)
                .expect_err("encoded literals with @domain suffix must be rejected");
            assert!(
                err.code_str().to_ascii_lowercase().contains("i105"),
                "unexpected error: {}",
                err.code_str()
            );
        }
    }
    #[test]
    fn from_str_rejects_alias_literals() {
        let err = AccountId::parse_encoded("blue-alias@banka.dataspace")
            .expect_err("aliases must be rejected");
        assert!(
            err.code_str().to_ascii_lowercase().contains("i105"),
            "unexpected error: {}",
            err.code_str()
        );
    }
    #[test]
    fn from_str_rejects_i105_alphabet_alias() {
        let alias_label = "primary";
        let err = AccountAddress::parse_encoded(alias_label, Some(address::chain_discriminant()))
            .expect_err("alias label should not parse as a valid address");
        assert_eq!(err.code_str(), "ERR_UNSUPPORTED_ADDRESS_FORMAT");
        let err = AccountId::parse_encoded("primary@banka.dataspace")
            .expect_err("aliases must be rejected");
        assert!(
            err.code_str().to_ascii_lowercase().contains("i105"),
            "unexpected error: {}",
            err.code_str()
        );
    }
    #[test]
    fn from_str_rejects_alias_domain_mismatch() {
        let err = AccountId::parse_encoded("blue-alias@otherland")
            .expect_err("mismatched alias domain must fail");
        assert!(
            err.code_str().to_ascii_lowercase().contains("i105"),
            "unexpected error message: {}",
            err.code_str()
        );
    }
    #[test]
    fn parse_returns_canonical_account_id() {
        let _guard = guard_chain_discriminant();
        let key_pair = checked_keypair(0xCD);
        let account = AccountId::new(key_pair.public_key().clone());
        let address = AccountAddress::from_account_id(&account).expect("account encodes");
        let i105 = address
            .to_i105_for_discriminant(address::chain_discriminant())
            .expect("i105 encode");
        let parsed = AccountId::parse_encoded(&i105).expect("i105 account id must parse");
        assert_eq!(parsed, account);
        assert_eq!(parsed.to_string(), i105);
    }
    #[test]
    fn parse_rejects_fullwidth_sentinel_i105_literal() {
        let _guard = guard_chain_discriminant();
        let key_pair = checked_keypair(0xA5);
        let account = AccountId::new(key_pair.public_key().clone());
        let canonical = account.to_string();
        let noncanonical = canonical.replacen("sora", "ｓｏｒａ", 1);
        let err = AccountId::parse_encoded(&noncanonical)
            .expect_err("fullwidth sentinel literal must be rejected");
        assert_eq!(err.code_str(), ERR_ACCOUNT_LITERAL_FORMAT);
    }
    #[test]
    fn parse_rejects_public_key_source() {
        let _guard = guard_chain_discriminant();
        let public_key = "ed0120CE7FA46C9DCE7EA4B125E2E36BDB63EA33073E7590AC92816AE1E861B7048B03";
        let raw = format!("{public_key}@banka.dataspace");
        let err = AccountId::parse_encoded(&raw).expect_err("public key source must be rejected");
        assert!(
            err.code_str().to_ascii_lowercase().contains("i105"),
            "unexpected error: {}",
            err.code_str()
        );
    }
    #[test]
    fn encoded_literals_roundtrip_without_domain_context() {
        let _guard_chain = guard_chain_discriminant();
        let key_pair = checked_keypair(0xEF);
        let account = AccountId::new(key_pair.public_key().clone());
        let address = AccountAddress::from_account_id(&account).expect("account encodes");
        let i105 = address
            .to_i105_for_discriminant(address::chain_discriminant())
            .expect("i105 encode");
        let literal = i105;
        let parsed = AccountId::parse_encoded(&literal).expect("encoded literal should parse");
        assert_eq!(parsed, account);
        assert_eq!(parsed.to_string(), literal);
    }
    #[test]
    fn parse_encoded_rejects_padded_i105_literal() {
        let _guard = guard_chain_discriminant();
        let key_pair = checked_keypair(0xEE);
        let account = AccountId::new(key_pair.public_key().clone());
        let literal = account.canonical_i105().expect("i105 encode");
        let padded = format!(" \n{literal}\t ");
        let err = AccountId::parse_encoded(&padded)
            .expect_err("padded i105 is not the canonical first-release literal");
        assert_eq!(err.code_str(), ERR_ACCOUNT_LITERAL_FORMAT);
    }
    #[test]
    fn norito_roundtrip_account_id() {
        let key_pair = checked_keypair(0xEF);
        let account = AccountId::new(key_pair.public_key().clone());
        let framed = to_bytes(&account).expect("encode account id");
        let decoded = decode_from_bytes::<AccountId>(&framed).expect("decode account id");
        assert_eq!(decoded, account);
    }
    #[test]
    fn parse_rejects_alias_source() {
        let _chain_guard = address::ChainDiscriminantGuard::enter(42);
        let err = AccountId::parse_encoded("blue-alias@banka.dataspace")
            .expect_err("alias must be rejected");
        assert!(
            err.code_str().to_ascii_lowercase().contains("i105"),
            "unexpected error: {}",
            err.code_str()
        );
    }
    #[test]
    fn canonicalize_rejects_canonical_hex_input() {
        let _guard = guard_chain_discriminant();
        let key_pair = checked_keypair(0xBC);
        let account = AccountId::new(key_pair.public_key().clone());
        let literal = account
            .to_canonical_hex()
            .expect("canonical hex literal must be available");
        let err =
            AccountId::canonicalize(&literal).expect_err("canonical hex input must be rejected");
        assert!(
            err.code_str().to_ascii_lowercase().contains("i105"),
            "unexpected error: {}",
            err.code_str()
        );
    }
    #[test]
    fn canonicalize_accepts_configured_i105_discriminant() {
        let _guard = address::ChainDiscriminantGuard::enter(42);
        let key_pair = checked_keypair(0xBD);
        let account = AccountId::new(key_pair.public_key().clone());
        let literal = account
            .to_i105_for_discriminant(42)
            .expect("configured i105 literal");
        let canonical = AccountId::canonicalize(&literal)
            .expect("canonicalize should accept the configured discriminant");
        assert_eq!(canonical, literal);
    }
    #[test]
    fn from_str_rejects_mismatched_i105_discriminant() {
        let _guard = address::ChainDiscriminantGuard::enter(42);
        let key_pair = checked_keypair(0xAA);
        let account = AccountId::new(key_pair.public_key().clone());
        let payload =
            address::AccountAddress::from_account_id(&account).expect("address encoding succeeds");
        let literal = payload
            .to_i105_for_discriminant(41)
            .expect("encode i105 with foreign prefix");
        let err = AccountId::parse_encoded(&literal).expect_err("prefix mismatch must fail");
        assert!(
            err.code_str()
                .contains(AccountAddressErrorCode::UnexpectedNetworkPrefix.as_str()),
            "expected ERR_UNEXPECTED_NETWORK_PREFIX, got {}",
            err.code_str()
        );
    }
    #[test]
    fn from_str_accepts_configured_i105_discriminant() {
        let _guard = address::ChainDiscriminantGuard::enter(7);
        let key_pair = checked_keypair(0xBB);
        let account = AccountId::new(key_pair.public_key().clone());
        let payload =
            address::AccountAddress::from_account_id(&account).expect("address encoding succeeds");
        let literal = payload
            .to_i105_for_discriminant(7)
            .expect("encode i105 with configured prefix");
        let parsed = AccountId::parse_encoded(&literal).expect("matching prefix should parse");
        assert_eq!(parsed, account);
    }
    #[test]
    fn from_str_rejects_encoded_address_with_domain_suffix() {
        let _guard = guard_chain_discriminant();
        let domain: DomainId = DomainId::try_new("wonderland", "universal").expect("valid domain");
        let key_pair = checked_keypair(0xBC);
        let account = AccountId::new(key_pair.public_key().clone());
        let payload =
            address::AccountAddress::from_account_id(&account).expect("address encoding succeeds");
        let literal = format!(
            "{}@{}",
            payload
                .to_i105_for_discriminant(address::chain_discriminant())
                .expect("encode i105"),
            domain
        );
        let err = AccountId::parse_encoded(&literal)
            .expect_err("encoded address with domain should be rejected");
        assert!(
            err.code_str().to_ascii_lowercase().contains("i105"),
            "unexpected error: {}",
            err.code_str()
        );
    }
    #[test]
    fn display_uses_chain_discriminant_sentinel() {
        let _guard = address::ChainDiscriminantGuard::enter(73);
        let key_pair = checked_keypair(0xCC);
        let account = AccountId::new(key_pair.public_key().clone());
        let rendered = account.to_string();
        let parsed =
            AccountAddress::parse_encoded(&rendered, None).expect("display should parse as i105");
        assert_eq!(
            parsed.to_account_id().expect("decode account id"),
            account,
            "rendered address should roundtrip to the same account"
        );
    }
    #[test]
    fn canonical_i105_is_chain_discriminant_scoped() {
        let key_pair = checked_keypair(0xCD);
        let account = AccountId::new(key_pair.public_key().clone());
        let first = {
            let _guard = address::ChainDiscriminantGuard::enter(73);
            let encoded = account.canonical_i105().expect("encode i105");
            assert_eq!(encoded, account.canonical_i105().expect("repeat i105"));
            encoded
        };
        let second = {
            let _guard = address::ChainDiscriminantGuard::enter(74);
            account.canonical_i105().expect("encode i105")
        };
        assert_ne!(
            first, second,
            "canonical I105 must include the active chain discriminant"
        );
    }
}
/// The flip's codec and text forms against the check values of
/// `specs/account_id_commitment.md` sections 2.3 and 10.
#[cfg(test)]
mod commitment_codec_tests {
    use super::*;
    use norito::{
        codec::{decode_bare_with_layout, encode_bare_with_layout},
        core::WireLayout,
    };
    use std::collections::BTreeMap;

    const V1_ID: &str = "0401e8e885793cf8f8c9b48b2c06414ccadc8ca9490abe2fad797c796e0104e177536156d6a62d923013882c2307bc486e10";
    const V1_I105: &str =
        "soraQｺK1ｽevヰhﾄヰKｱCﾀpFﾊsｾW3mヱSPJﾚqｦﾖｾB2ﾉｿWeﾔﾊhpﾒfQqﾓｷScｺｽｶdﾜﾖｽﾇﾂYQFBX1";
    const V5_ID: &str = "0c00b291ae61e5412a137f0f10381d4fb2e2c7c42357d7148425d204c390042ce0d4d67682b13a50d03649f1ff5a86b7cc92";
    const V5_I105: &str = "soraｶqQｺmJﾊVｼｸﾒxPwﾎmceｴｼ43ｹ1gWﾚdﾄXｦjｾizﾚﾉ2jﾀMzNFPﾓﾂBﾆkｶTXUseAUヱ694ABA";
    const V7_ID: &str = "1400c43571be6a78de4d2fc273cc6718008f0d8d55896059944e7ee646c33ac42f2b05d98e4091debef1a984af56fb1dfed3";
    const V7_I105: &str =
        "sora2FAkNjｱｱﾏaﾒ1mA5ﾉﾁヰ4eGﾊwpﾚﾊEuﾉｼｷcﾉCkﾃｿﾈﾌvvRﾇtﾈﾐfﾐヱ3ﾛTS3ﾆｵV1ヰﾎHWDX8Q";
    /// The RFC 8032 section 7.1 public keys of TEST 1, 2 and 3.
    const RFC8032: [&str; 3] = [
        "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a",
        "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c",
        "fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025",
    ];

    fn ed25519(hex_key: &str) -> PublicKey {
        PublicKey::from_bytes(Algorithm::Ed25519, &hex::decode(hex_key).unwrap()).unwrap()
    }
    fn v1() -> AccountId {
        AccountId::new(ed25519(RFC8032[0]))
    }
    fn v5() -> AccountId {
        let members = RFC8032
            .iter()
            .map(|key| MultisigMember::new(ed25519(key), 1).unwrap())
            .collect();
        AccountId::new_multisig(MultisigPolicy::new(2, members).unwrap())
    }
    fn v7() -> AccountId {
        AccountId::protocol(
            protocol_domains::test_only::PROTOCOL_ACCOUNT,
            &[b"alpha", b"beta"],
        )
    }
    fn sora() -> address::ChainDiscriminantGuard {
        address::ChainDiscriminantGuard::enter(address::CHAIN_DISCRIMINANT_SORA)
    }

    #[test]
    fn constructors_give_the_section_10_ids_and_literals_of_every_class() {
        let _sora = sora();
        for (account, id, literal, class) in [
            (v1(), V1_ID, V1_I105, AccountClass::SingleKey),
            (v5(), V5_ID, V5_I105, AccountClass::Multisig),
            (v7(), V7_ID, V7_I105, AccountClass::Protocol),
        ] {
            assert_eq!(hex::encode(account.id_bytes().as_bytes()), id);
            assert_eq!(account.class(), class);
            assert_eq!(account.to_string(), literal);
            assert_eq!(account.canonical_i105().unwrap(), literal);
            assert_eq!(AccountId::parse_encoded(literal).unwrap(), account);
            assert_eq!(AccountId::canonicalize(literal).unwrap(), literal);
            assert_eq!(account.to_canonical_hex().unwrap(), format!("0x{id}"));
            let bytes = AccountIdBytes::parse(&hex::decode(id).unwrap()).unwrap();
            assert_eq!(AccountId::from_id_bytes(bytes), account);
            // Other chains keep the body and change the sentinel.
            let test = account
                .to_i105_for_discriminant(address::CHAIN_DISCRIMINANT_TEST)
                .unwrap();
            assert!(test.starts_with("test"));
            assert_eq!(&test[4..], &literal[4..]);
        }
    }

    #[test]
    fn the_payload_is_that_of_a_byte_vector_in_every_layout() {
        let account = v1();
        let id = hex::decode(V1_ID).unwrap();
        let mut compact = hex::decode("3200000000000000").unwrap();
        compact.extend(&id);
        assert_eq!(compact.len(), 58);
        assert_eq!(norito::codec::Encode::encode(&account), compact);
        assert_eq!(
            encode_bare_with_layout(&account, WireLayout::Compact).unwrap(),
            compact
        );
        assert_eq!(
            encode_bare_with_layout(&account, WireLayout::Fixed).unwrap(),
            compact
        );
        // The same as the payload of the bytes as a `Vec<u8>`.
        assert_eq!(
            encode_bare_with_layout(&id, WireLayout::Compact).unwrap(),
            compact
        );
        let mut dense = vec![0x32];
        dense.extend(&id);
        assert_eq!(
            encode_bare_with_layout(&account, WireLayout::Dense).unwrap(),
            dense
        );
        for (bytes, layout) in [
            (&compact, WireLayout::Compact),
            (&compact, WireLayout::Fixed),
            (&dense, WireLayout::Dense),
        ] {
            assert_eq!(
                decode_bare_with_layout::<AccountId>(bytes, layout).unwrap(),
                account
            );
        }
        // The complete frame: the 40-byte header, then the bare payload. The
        // header's flags byte (last) is 0x00: the bare payload writes no
        // per-value length prefix, so the encoder does not set `COMPACT_LEN`.
        let frame = norito::encode_canonical(&account).unwrap();
        let header = hex::decode(
            "4e525430000060e81473aed0a1276f1c5776d0f69c38003a00000000000000c1a9f40ecf42a49900",
        )
        .unwrap();
        assert_eq!(header.len(), 40);
        assert_eq!(&frame[..40], header.as_slice());
        assert_eq!(&frame[40..], compact.as_slice());
        assert_eq!(
            norito::decode_canonical::<AccountId>(&frame).unwrap(),
            account
        );
        // The schema is that of a byte vector.
        assert_eq!(
            <AccountId as iroha_schema::TypeId>::id(),
            "AccountId".to_owned()
        );
    }

    #[test]
    fn record_fields_and_options_frame_the_id_as_any_child() {
        #[derive(Debug, PartialEq, Encode, Decode)]
        struct Holder {
            account: AccountId,
            some: Option<AccountId>,
            none: Option<AccountId>,
        }
        let account = v1();
        let id = hex::decode(V1_ID).unwrap();
        let holder = Holder {
            account: account.clone(),
            some: Some(account.clone()),
            none: None,
        };
        let bare = |prefix: &str| {
            let mut bytes = hex::decode(prefix).unwrap();
            bytes.extend(&id);
            bytes
        };
        let mut compact = bare("3a3200000000000000");
        compact.extend(bare("3c013a3200000000000000"));
        compact.extend(hex::decode("0100").unwrap());
        assert_eq!(
            encode_bare_with_layout(&holder, WireLayout::Compact).unwrap(),
            compact
        );
        let mut fixed = bare("3a000000000000003200000000000000");
        fixed.extend(bare("4300000000000000013a000000000000003200000000000000"));
        fixed.extend(hex::decode("010000000000000000").unwrap());
        assert_eq!(
            encode_bare_with_layout(&holder, WireLayout::Fixed).unwrap(),
            fixed
        );
        let mut dense = bare("3332");
        dense.extend(bare("35013332"));
        dense.extend(hex::decode("0100").unwrap());
        assert_eq!(
            encode_bare_with_layout(&holder, WireLayout::Dense).unwrap(),
            dense
        );
        for (bytes, layout) in [
            (compact, WireLayout::Compact),
            (fixed, WireLayout::Fixed),
            (dense, WireLayout::Dense),
        ] {
            assert_eq!(
                decode_bare_with_layout::<Holder>(&bytes, layout).unwrap(),
                holder
            );
        }
    }

    #[test]
    fn retired_layouts_and_other_counts_are_refused() {
        let id = hex::decode(V1_ID).unwrap();
        let refused = |bytes: &[u8]| {
            let payload = encode_bare_with_layout(&bytes.to_vec(), WireLayout::Compact).unwrap();
            decode_bare_with_layout::<AccountId>(&payload, WireLayout::Compact)
        };
        // A retired single-key controller payload (header 0x02, version 1).
        let mut retired = vec![0x02, 0x00, 0x01, 0x20];
        retired.extend(hex::decode(RFC8032[0]).unwrap());
        assert!(matches!(
            refused(&retired),
            Err(norito::Error::InvalidValue {
                context: "ERR_INVALID_NORM_VERSION"
            })
        ));
        // A retired multisig header 0x0A.
        let mut multisig = id.clone();
        multisig[0] = 0x0A;
        assert!(matches!(
            refused(&multisig),
            Err(norito::Error::InvalidValue {
                context: "ERR_INVALID_NORM_VERSION"
            })
        ));
        for count in [0, 1, 49, 51] {
            let mut bytes = id.clone();
            bytes.resize(count, 0);
            assert!(refused(&bytes).is_err(), "{count} bytes");
        }
        assert!(refused(&id).is_ok());
        // The retired controller enum (tag 0, then a key) is not a byte vector
        // of an ID either.
        let retired_controller =
            norito::codec::Encode::encode(&AccountController::single(ed25519(RFC8032[0])));
        assert!(norito::codec::decode_exact_from_slice::<AccountId>(&retired_controller).is_err());
    }

    #[test]
    fn json_is_the_literal_as_value_and_key_and_maps_order_by_id_bytes() {
        let _sora = sora();
        let (single, multisig, protocol) = (v1(), v5(), v7());
        assert_eq!(
            norito::json::to_json(&single).unwrap(),
            format!("\"{V1_I105}\"")
        );
        assert_eq!(
            norito::json::from_str::<AccountId>(&format!("\"{V5_I105}\"")).unwrap(),
            multisig
        );
        // Hex and object forms are refused.
        assert!(norito::json::from_str::<AccountId>(&format!("\"0x{V1_ID}\"")).is_err());
        assert!(norito::json::from_str::<AccountId>("{\"id\":1}").is_err());
        let map: BTreeMap<AccountId, u32> = [
            (protocol.clone(), 7),
            (multisig.clone(), 5),
            (single.clone(), 1),
        ]
        .into();
        // Ord is lexicographic on the ID bytes: single (0x04) before multisig
        // (0x0C) before protocol (0x14).
        assert_eq!(
            map.keys().cloned().collect::<Vec<_>>(),
            vec![single.clone(), multisig.clone(), protocol.clone()]
        );
        assert!(single < multisig && multisig < protocol);
        let json = norito::json::to_json(&map).unwrap();
        assert_eq!(
            json,
            format!("{{\"{V1_I105}\":1,\"{V5_I105}\":5,\"{V7_I105}\":7}}")
        );
        assert_eq!(
            norito::json::from_str::<BTreeMap<AccountId, u32>>(&json).unwrap(),
            map
        );
        // Norito orders the map's entries by the same bytes.
        let encoded = norito::codec::Encode::encode(&map);
        let decoded: BTreeMap<AccountId, u32> =
            norito::codec::decode_exact_from_slice(&encoded).unwrap();
        assert_eq!(decoded, map);
    }
}
impl IntoKeyValue for Account {
    type Key = AccountId;
    type Value = AccountValue;
    fn into_key_value(self) -> (Self::Key, Self::Value) {
        let details = AccountDetails::new(self.metadata, self.label, self.uaid, self.opaque_ids);
        (self.id, Owned::new(details))
    }
}
/// The prelude re-exports most commonly used traits, structs and macros from this crate.
pub mod prelude {
    pub use super::{
        Account, AccountAddress, AccountAdmissionMode, AccountAdmissionPolicy, AccountAlias,
        AccountAliasDomain, AccountController, AccountEntry, AccountId, AccountRecoveryPolicy,
        AccountRecoveryPolicyError, AccountRecoveryRequest, AccountRecoveryStatus,
        AccountRekeyRecord, AccountRekeyRecordError, AccountRekeyTransitionProvenance,
        AccountValue, MultisigMember, MultisigPolicy, NewAccount, OpaqueAccountId,
        RecoveryGuardian,
    };
}
#[cfg(test)]
#[cfg(feature = "transparent_api")]
mod tests {
    #[test]
    fn canonical_registry_schema_identity_roundtrips() {
        let value = OpaqueAccountId::from_hash(Hash::new(b"opaque-state-key"));
        assert_eq!(
            <OpaqueAccountId as norito::NoritoSchema>::nominal_name(),
            "iroha_data_model::account::OpaqueAccountId"
        );
        let encoded = norito::encode_canonical(&value).expect("canonical owner frame");
        assert_eq!(
            encoded[6..22],
            norito::schema::identity::frame_hash::<OpaqueAccountId>()
        );
        assert_eq!(
            norito::decode_canonical::<OpaqueAccountId>(&encoded)
                .expect("canonical owner roundtrip"),
            value
        );
        let mut wrong_owner = encoded;
        wrong_owner[6] ^= 1;
        assert!(matches!(
            norito::decode_canonical::<OpaqueAccountId>(&wrong_owner),
            Err(norito::Error::SchemaMismatch)
        ));
    }

    use super::*;
    use iroha_crypto::{Algorithm, Hash, KeyPair};
    use iroha_model_base::name::Name;
    use iroha_model_base::topology::DataSpaceId;
    fn checked_random_keypair() -> KeyPair {
        KeyPair::try_random().expect("generate checked account fixture keypair")
    }
    fn checked_random_keypair_with_algorithm(algorithm: Algorithm) -> KeyPair {
        KeyPair::try_random_with_algorithm(algorithm)
            .expect("generate checked account fixture keypair")
    }
    #[test]
    fn admission_clones_of_every_class_report_no_layout() {
        let first = checked_random_keypair_with_algorithm(Algorithm::Ed25519);
        let second = checked_random_keypair_with_algorithm(Algorithm::Ed25519);
        let single = AccountId::new(first.public_key().clone());
        let multisig = AccountId::new_multisig(
            MultisigPolicy::new(
                2,
                vec![
                    MultisigMember::new(first.public_key().clone(), 1).unwrap(),
                    MultisigMember::new(second.public_key().clone(), 1).unwrap(),
                ],
            )
            .unwrap(),
        );
        let protocol =
            AccountId::protocol(protocol_domains::test_only::PROTOCOL_ACCOUNT, &[b"layout"]);
        for account in [single, multisig, protocol] {
            let mut layouts = Vec::new();
            account
                .for_each_admission_clone_layout(|layout| layouts.push(layout))
                .unwrap();
            assert!(layouts.is_empty(), "the 50 ID bytes are inline");
            assert_eq!(account.try_clone_for_admission().unwrap(), account);
        }
        assert_eq!(core::mem::size_of::<AccountId>(), 50);
    }
    #[test]
    fn parse_account_id() {
        let key_pair = checked_random_keypair();
        let account_id = AccountId::new(key_pair.public_key().clone());
        let literal = account_id.to_string();
        let parsed = AccountId::parse_encoded(&literal).expect("should be valid");
        assert_eq!(parsed, account_id);
        assert_eq!(parsed, AccountId::new(key_pair.public_key().clone()));
        let _err_empty_address =
            AccountId::parse_encoded("@domain").expect_err("@domain should not be valid");
        let _err_empty_domain = AccountId::parse_encoded(&format!("{literal}@"))
            .expect_err("address@ should not be valid");
        let _err_violates_format = AccountId::parse_encoded(&format!("{literal}#domain"))
            .expect_err("address#domain should not be valid");
    }
    #[test]
    fn account_single_key_algorithm_is_read_from_the_id() {
        for algorithm in [Algorithm::Ed25519, Algorithm::MlDsa] {
            let key_pair = checked_random_keypair_with_algorithm(algorithm);
            let account_id = AccountId::new(key_pair.public_key().clone());
            let account = Account::new(account_id.clone()).build(&account_id);
            assert_eq!(account.id().single_key_algorithm(), Ok(algorithm));
            assert_eq!(account.id().class(), AccountClass::SingleKey);
        }
    }
    #[test]
    fn display_renders_i105_for_secp256k1() {
        let kp = checked_random_keypair_with_algorithm(Algorithm::Secp256k1);
        let account_id = AccountId::new(kp.public_key().clone());
        let rendered = account_id.to_string();
        let parsed = AccountId::parse_encoded(&rendered).expect("rendered i105 must parse");
        assert_eq!(parsed, account_id);
    }
    #[test]
    fn rekey_record_uses_account_alias() {
        let key_pair = checked_random_keypair();
        let account_id = AccountId::new(key_pair.public_key().clone());
        let label = rekey::AccountAlias::new(
            "alice".parse::<Name>().expect("valid label"),
            Some(rekey::AccountAliasDomain::new(
                "wonderland".parse::<Name>().expect("alias domain"),
            )),
            DataSpaceId::UNIVERSAL,
        );
        let account = Account {
            id: account_id.clone(),
            metadata: Metadata::default(),
            label: Some(label.clone()),
            uaid: None,
            opaque_ids: Vec::new(),
        };
        let record =
            rekey::AccountRekeyRecord::from_account(&account).expect("label must be present");
        assert_eq!(record.label, label);
        assert_eq!(record.active_account_id, account_id);
        assert!(record.previous_account_ids.is_empty());
    }
    #[test]
    fn rekey_record_absent_without_label() {
        let key_pair = checked_random_keypair();
        let account_id = AccountId::new(key_pair.public_key().clone());
        let account = Account {
            id: account_id,
            metadata: Metadata::default(),
            label: None,
            uaid: None,
            opaque_ids: Vec::new(),
        };
        assert!(rekey::AccountRekeyRecord::from_account(&account).is_none());
    }
    #[test]
    fn multisig_account_record_keeps_only_its_id() {
        let members = vec![
            MultisigMember::new(checked_random_keypair().public_key().clone(), 1).expect("member"),
            MultisigMember::new(checked_random_keypair().public_key().clone(), 1).expect("member"),
        ];
        let policy = MultisigPolicy::new(2, members).expect("policy");
        let account_id = AccountId::new_multisig(policy);
        assert_eq!(account_id.class(), AccountClass::Multisig);
        assert!(account_id.single_key_algorithm().is_err());
        let account = Account {
            id: account_id.clone(),
            metadata: Metadata::default(),
            label: Some(rekey::AccountAlias::new(
                "vault".parse::<Name>().expect("label"),
                Some(rekey::AccountAliasDomain::new(
                    "wonderland".parse::<Name>().expect("alias domain"),
                )),
                DataSpaceId::UNIVERSAL,
            )),
            uaid: None,
            opaque_ids: Vec::new(),
        };
        let record = rekey::AccountRekeyRecord::from_account(&account).expect("record");
        assert_eq!(record.active_account_id, account_id);
        assert!(record.previous_account_ids.is_empty());
    }
    #[test]
    fn multisig_account_id_roundtrip() {
        let members = vec![
            MultisigMember::new(checked_random_keypair().public_key().clone(), 1).expect("member"),
            MultisigMember::new(checked_random_keypair().public_key().clone(), 2).expect("member"),
        ];
        let policy = MultisigPolicy::new(2, members).expect("policy");
        let account_id = AccountId::new_multisig(policy.clone());
        let literal = account_id
            .canonical_i105()
            .expect("i105 encoding should succeed");
        let parsed = AccountId::parse_encoded(&literal).expect("should parse multisig");
        assert_eq!(parsed, AccountId::new_multisig(policy));
        assert_eq!(parsed.class(), AccountClass::Multisig);
    }
    #[test]
    fn account_subject_id_is_domainless() {
        let key_pair = checked_random_keypair();
        let account = AccountId::new(key_pair.public_key().clone());
        assert_eq!(account.subject_id(), account);
    }
    #[test]
    fn account_accessor_returns_self() {
        let key_pair = checked_random_keypair();
        let account = AccountId::new(key_pair.public_key().clone());
        assert_eq!(account.account(), &account);
    }
    #[test]
    fn i105_checksum_failure_reports_error_code() {
        // V1 of `specs/account_id_commitment.md` section 10 with its last
        // checksum digit changed.
        let _guard = address::ChainDiscriminantGuard::enter(address::CHAIN_DISCRIMINANT_SORA);
        let valid = "soraQｺK1ｽevヰhﾄヰKｱCﾀpFﾊsｾW3mヱSPJﾚqｦﾖｾB2ﾉｿWeﾔﾊhpﾒfQqﾓｷScｺｽｶdﾜﾖｽﾇﾂYQFBX1";
        assert!(AccountId::parse_encoded(valid).is_ok());
        let literal = valid.replacen("BX1", "BX2", 1);
        let err = AccountId::parse_encoded(&literal).expect_err("invalid i105 payload must fail");
        assert_eq!(
            err.code_str(),
            AccountAddressErrorCode::ChecksumMismatch.as_str()
        );
    }
    #[test]
    fn account_builder_carries_uaid_into_details() {
        let key_pair = checked_random_keypair();
        let account_id = AccountId::new(key_pair.public_key().clone());
        let uaid = UniversalAccountId::from_hash(Hash::new(b"uaid::builder"));
        let opaque_id = OpaqueAccountId::from_hash(Hash::new(b"opaque::builder"));
        let new_account = Account::new(account_id.clone())
            .with_uaid(Some(uaid))
            .with_opaque_ids(vec![opaque_id]);
        assert_eq!(new_account.uaid(), Some(&uaid));
        assert_eq!(new_account.opaque_ids(), &[opaque_id]);
        let account = new_account.build(&account_id);
        assert_eq!(account.uaid(), Some(&uaid));
        let (stored_id, stored_value) = account.clone().into_key_value();
        assert_eq!(stored_id, account_id);
        let mut details = stored_value.into_inner();
        assert_eq!(details.uaid(), Some(&uaid));
        details.set_uaid(None);
        assert!(details.uaid().is_none());
    }
    #[test]
    fn domainless_account_builder_roundtrips_without_domain_state() {
        let key_pair = checked_random_keypair();
        let account_id = AccountId::new(key_pair.public_key().clone());
        let account = Account::new(account_id.clone()).build(&account_id);
        assert_eq!(account.id, account_id);
        let new_account = NewAccount::new(account_id.clone());
        assert_eq!(new_account.to_string(), account_id.to_string());
        assert_eq!(new_account.build(&account_id).id, account_id);
    }
}
#[cfg(test)]
mod json_tests {
    use super::*;
    use crate::{account::address, nexus::UniversalAccountId, prelude::Register};
    use iroha_crypto::{Algorithm, Hash, KeyPair};
    use iroha_model_base::metadata::Metadata;
    use iroha_model_base::name::Name;
    use iroha_model_base::topology::DataSpaceId;
    use norito::codec::{decode_adaptive, encode_adaptive};
    fn guard_chain_discriminant() -> address::ChainDiscriminantGuard {
        address::ChainDiscriminantGuard::enter(address::chain_discriminant())
    }
    fn checked_keypair_from_seed(seed: Vec<u8>) -> KeyPair {
        KeyPair::try_from_seed(seed, Algorithm::Ed25519)
            .expect("derive checked account JSON fixture keypair")
    }
    fn checked_random_keypair() -> KeyPair {
        KeyPair::try_random().expect("generate checked account JSON fixture keypair")
    }
    #[test]
    fn account_json_roundtrip() {
        let _guard = guard_chain_discriminant();
        let keypair = checked_random_keypair();
        let id = AccountId::new(keypair.public_key().clone());
        let account = Account {
            id,
            metadata: Metadata::default(),
            label: None,
            uaid: None,
            opaque_ids: Vec::new(),
        };
        let json = norito::json::to_json(&account).expect("serialize account");
        let decoded: Account = norito::json::from_json(&json).expect("deserialize account");
        assert_eq!(decoded, account);
    }
    #[test]
    fn opaque_account_id_from_str_accepts_only_canonical_literal() {
        let opaque = OpaqueAccountId::from_hash(Hash::new(b"opaque-account-id"));
        let canonical = opaque.to_string();
        assert_eq!(
            canonical
                .parse::<OpaqueAccountId>()
                .expect("canonical opaque account id"),
            opaque
        );
        let hex = opaque.as_hash().to_string();
        for literal in [
            hex.clone(),
            format!("OPAQUE:{hex}"),
            format!("opaque:{}", hex.to_uppercase()),
            format!(" opaque:{hex}"),
            format!("opaque:{hex} "),
        ] {
            assert!(
                literal.parse::<OpaqueAccountId>().is_err(),
                "noncanonical opaque account id must reject: {literal:?}"
            );
        }
    }
    #[test]
    fn account_json_requires_complete_first_release_shape() {
        let _guard = guard_chain_discriminant();
        let account = Account {
            id: AccountId::new(checked_random_keypair().public_key().clone()),
            metadata: Metadata::default(),
            label: None,
            uaid: None,
            opaque_ids: Vec::new(),
        };
        let value = norito::json::to_value(&account).expect("serialize current account");
        let object = value.as_object().expect("account JSON object");
        assert_eq!(object.get("label"), Some(&norito::json::Value::Null));
        assert_eq!(object.get("uaid"), Some(&norito::json::Value::Null));
        for field in ["metadata", "label", "uaid", "opaque_ids"] {
            let mut missing = value.clone();
            missing
                .as_object_mut()
                .expect("account JSON object")
                .remove(field);
            assert!(
                norito::json::from_value::<Account>(missing).is_err(),
                "current account JSON must reject missing `{field}`"
            );
        }
    }
    #[test]
    fn account_details_json_requires_complete_first_release_shape() {
        let details = AccountDetails::default();
        let value = norito::json::to_value(&details).expect("serialize current account details");
        let object = value.as_object().expect("account details JSON object");
        assert_eq!(object.get("label"), Some(&norito::json::Value::Null));
        assert_eq!(object.get("uaid"), Some(&norito::json::Value::Null));
        for field in ["metadata", "label", "uaid", "opaque_ids"] {
            let mut missing = value.clone();
            missing
                .as_object_mut()
                .expect("account details JSON object")
                .remove(field);
            assert!(
                norito::json::from_value::<AccountDetails>(missing).is_err(),
                "current account details JSON must reject missing `{field}`"
            );
        }
    }
    #[test]
    fn account_id_json_uses_canonical_i105_literal() {
        let _guard = guard_chain_discriminant();
        let keypair = checked_random_keypair();
        let id = AccountId::new(keypair.public_key().clone());
        let json = norito::json::to_json(&id).expect("serialize account id");
        let i105 = id.canonical_i105().expect("i105 encoding");
        let expected = format!("\"{i105}\"");
        assert_eq!(json, expected);
        let decoded: AccountId = norito::json::from_json(&json).expect("deserialize account id");
        assert_eq!(decoded, id);

        let map = std::collections::BTreeMap::from([(id.clone(), 7_u8)]);
        let expected_map = format!("{{\"{i105}\":7}}");
        assert_eq!(
            norito::json::to_json(&map).expect("serialize account-key map"),
            expected_map
        );
        assert_eq!(
            norito::json::to_json_bounded(&map, expected_map.len())
                .expect("serialize account-key map at exact bound"),
            expected_map
        );
        assert!(matches!(
            norito::json::to_json_bounded(&map, expected_map.len() - 1),
            Err(norito::json::BoundedJsonError::BodyTooLarge)
        ));
    }
    #[test]
    fn account_id_json_object_key_roundtrip_and_bounds() {
        use norito::json::{self, BoundedJsonError, JsonObjectKey};
        use std::collections::BTreeMap;

        let _guard = guard_chain_discriminant();
        let single = AccountId::new(
            checked_keypair_from_seed(vec![0x61; 32])
                .public_key()
                .clone(),
        );
        let members = [0x62, 0x63, 0x64]
            .into_iter()
            .map(|seed| {
                MultisigMember::new(
                    checked_keypair_from_seed(vec![seed; 32])
                        .public_key()
                        .clone(),
                    1,
                )
                .expect("multisig member")
            })
            .collect();
        let multisig = AccountId::new_multisig(MultisigPolicy::new(2, members).expect("policy"));
        for id in [single, multisig] {
            let literal = id.canonical_i105().expect("canonical account text");
            let map = BTreeMap::from([(id.clone(), 7_u8)]);
            let expected = format!("{{\"{literal}\":7}}");
            assert_eq!(json::to_json(&map).expect("account-key map"), expected);
            assert_eq!(
                json::to_json_bounded(&map, expected.len()).expect("exact account-key bound"),
                expected
            );
            assert_eq!(
                json::to_json_bounded(&map, expected.len() - 1),
                Err(BoundedJsonError::BodyTooLarge)
            );
            assert_eq!(
                json::from_str::<BTreeMap<AccountId, u8>>(&expected)
                    .expect("account-key roundtrip"),
                map
            );
            let value: json::Value = json::from_str(&expected).expect("object value");
            assert_eq!(
                <BTreeMap<AccountId, u8> as json::JsonDeserialize>::json_from_value(&value)
                    .expect("account-key value roundtrip"),
                map
            );
            let duplicate = format!("{{\"{literal}\":7,\"{literal}\":8}}");
            assert!(json::from_str::<BTreeMap<AccountId, u8>>(&duplicate).is_err());
            assert_eq!(id.visit_json_key_text(|_| Err(17_u8)), Err(17));
            for failure in [
                BoundedJsonError::BodyTooLarge,
                BoundedJsonError::AllocationFailed,
                BoundedJsonError::LengthMismatch,
                BoundedJsonError::Unsupported,
            ] {
                let mut visits = 0;
                let result = id.visit_json_key_text_checked(|_| {
                    visits += 1;
                    Err(failure.clone())
                });
                assert_eq!(result, Err(failure));
                assert_eq!(visits, 1, "stop on the first visitor failure");
            }
        }
    }
    #[test]
    fn account_id_value_and_map_key_json_decoders_are_borrowed_and_measured() {
        use norito::json::JsonDeserialize as _;

        let _guard = guard_chain_discriminant();
        let id = AccountId::new(checked_random_keypair().public_key().clone());
        let literal = id.canonical_i105().expect("i105 encoding");
        let value = norito::json::Value::String(literal.clone());
        let limits = |bytes| {
            norito::core::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, bytes, usize::MAX)
        };
        let (_, usage) = norito::core::with_decode_limits_measured(limits(usize::MAX), || {
            AccountId::json_from_value(&value)
        });
        let exact = usage.total_allocated_bytes();
        for decode in [
            AccountId::json_from_value(&value),
            <AccountId as norito::json::JsonObjectKeyOwned>::from_json_key_text(&literal),
        ] {
            assert_eq!(decode.expect("borrowed AccountId JSON decode"), id);
        }
        for decode in [
            norito::core::with_decode_limits_measured(limits(exact), || {
                AccountId::json_from_value(&value)
            }),
            norito::core::with_decode_limits_measured(limits(exact), || {
                <AccountId as norito::json::JsonObjectKeyOwned>::from_json_key_text(&literal)
            }),
        ] {
            assert_eq!(decode.0.expect("exact AccountId budget"), id);
            assert_eq!(decode.1.total_allocated_bytes(), exact);
        }
        let (decoded, usage) = norito::core::with_decode_limits_measured(limits(exact - 1), || {
            <AccountId as norito::json::JsonObjectKeyOwned>::from_json_key_text(&literal)
        });
        assert!(matches!(
            decoded,
            Err(norito::json::Error::DecodeResource(
                norito::core::DecodeResourceError::TotalAllocationExceeded { .. }
            ))
        ));
        assert!(usage.total_allocated_bytes() < exact);
    }
    #[test]
    fn account_id_json_roundtrips_large_multisig_as_canonical_i105() {
        let _guard = guard_chain_discriminant();
        let member_count = (u8::MAX as usize) + 1;
        let mut members = Vec::with_capacity(member_count);
        for idx in 0..member_count {
            let mut seed = vec![0xA5_u8; 32];
            seed[..8].copy_from_slice(&(idx as u64).to_le_bytes());
            let keypair = checked_keypair_from_seed(seed);
            let member = MultisigMember::new(keypair.public_key().clone(), 1).expect("member");
            members.push(member);
        }
        let policy = MultisigPolicy::new(1, members).expect("policy");
        let id = AccountId::new_multisig(policy);
        let json = norito::json::to_json(&id).expect("serialize large multisig account id");
        let i105 = id.canonical_i105().expect("i105 encoding");
        assert_eq!(json, format!("\"{i105}\""));
        let decoded: AccountId =
            norito::json::from_json(&json).expect("deserialize large multisig account id");
        assert_eq!(decoded, id);
        let limits = |bytes| {
            norito::core::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, bytes, usize::MAX)
        };
        let (_, usage) = norito::core::with_decode_limits_measured(limits(usize::MAX), || {
            norito::json::from_str::<AccountId>(&json)
        });
        let exact = usage.total_allocated_bytes();
        let (decoded, usage) = norito::core::with_decode_limits_measured(limits(exact), || {
            norito::json::from_str::<AccountId>(&json)
        });
        assert_eq!(decoded.expect("exact large-multisig budget"), id);
        assert_eq!(usage.total_allocated_bytes(), exact);
        let (decoded, usage) = norito::core::with_decode_limits_measured(limits(exact - 1), || {
            norito::json::from_str::<AccountId>(&json)
        });
        assert!(matches!(
            decoded,
            Err(norito::json::Error::DecodeResource(
                norito::core::DecodeResourceError::TotalAllocationExceeded { .. }
            ))
        ));
        assert!(usage.total_allocated_bytes() < exact);
    }
    #[test]
    fn account_id_json_rejects_legacy_norito_literal() {
        let _guard = guard_chain_discriminant();
        let keypair = checked_random_keypair();
        let id = AccountId::new(keypair.public_key().clone());
        let payload_hex = hex::encode(id.encode());
        let legacy = format!("\"norito:{payload_hex}\"");
        let err = norito::json::from_json::<AccountId>(&legacy)
            .expect_err("legacy norito account literal must fail");
        let msg = err.to_string();
        assert!(
            msg.to_ascii_lowercase().contains("i105"),
            "unexpected error: {msg}"
        );
    }
    #[test]
    fn new_account_json_roundtrip_defaults() {
        let _guard = guard_chain_discriminant();
        let keypair = checked_random_keypair();
        let id = AccountId::new(keypair.public_key().clone());
        let new_account = NewAccount::new(id.clone());
        let json = norito::json::to_json(&new_account).expect("serialize new account");
        let decoded: NewAccount = norito::json::from_json(&json).expect("deserialize new account");
        assert_eq!(decoded, new_account);
        assert!(decoded.label.is_none());
        assert!(decoded.uaid.is_none());
        assert_eq!(decoded.metadata, Metadata::default());
        let removed_field = concat!("linked", "_domains");
        assert!(
            !json.contains(removed_field),
            "domainless registration payloads must not serialize the removed domain-link field"
        );
    }
    #[test]
    fn new_domainless_account_json_roundtrip_defaults() {
        let _guard = guard_chain_discriminant();
        let keypair = checked_random_keypair();
        let id = AccountId::new(keypair.public_key().clone());
        let new_account = NewAccount::new(id.clone());
        let json = norito::json::to_json(&new_account).expect("serialize new account");
        let decoded: NewAccount = norito::json::from_json(&json).expect("deserialize new account");
        assert_eq!(decoded, new_account);
        assert!(decoded.label.is_none());
        assert!(decoded.uaid.is_none());
        assert_eq!(decoded.metadata, Metadata::default());
    }
    #[test]
    fn new_account_json_roundtrip_with_alias_and_uaid() {
        let _guard = guard_chain_discriminant();
        let keypair = checked_random_keypair();
        let id = AccountId::new(keypair.public_key().clone());
        let mut metadata = Metadata::default();
        metadata.insert("title".parse().expect("key"), "queen");
        let label = rekey::AccountAlias::new(
            "alice".parse::<Name>().expect("label name"),
            Some(rekey::AccountAliasDomain::new(
                "wonderland".parse::<Name>().expect("alias domain"),
            )),
            DataSpaceId::UNIVERSAL,
        );
        let uaid = UniversalAccountId::from_hash(Hash::prehashed([0xAB; 32]));
        let new_account = NewAccount {
            id: id.clone(),
            controller: Some(AccountController::single(keypair.public_key().clone())),
            metadata: metadata.clone(),
            label: Some(label.clone()),
            uaid: Some(uaid),
            opaque_ids: Vec::new(),
        };
        let json = norito::json::to_json(&new_account).expect("serialize new account");
        let decoded: NewAccount = norito::json::from_json(&json).expect("deserialize new account");
        assert_eq!(decoded, new_account);
        assert_eq!(decoded.controller, new_account.controller);
        assert_eq!(decoded.label, Some(label));
        assert_eq!(decoded.uaid, Some(uaid));
        assert_eq!(decoded.metadata, metadata);
    }
    #[test]
    fn new_account_json_requires_complete_first_release_shape() {
        let _guard = guard_chain_discriminant();
        let keypair = checked_random_keypair();
        let id = AccountId::new(keypair.public_key().clone());
        let account = NewAccount::new(id);
        let value = norito::json::to_value(&account).expect("serialize current new account");
        let object = value.as_object().expect("new account JSON object");
        assert_eq!(object.get("controller"), Some(&norito::json::Value::Null));
        assert_eq!(object.get("label"), Some(&norito::json::Value::Null));
        assert_eq!(object.get("uaid"), Some(&norito::json::Value::Null));
        assert_eq!(
            object
                .get("opaque_ids")
                .and_then(norito::json::Value::as_array)
                .map(Vec::len),
            Some(0)
        );
        for field in ["controller", "metadata", "label", "uaid", "opaque_ids"] {
            let mut missing = value.clone();
            missing
                .as_object_mut()
                .expect("new account JSON object")
                .remove(field);
            assert!(
                norito::json::from_value::<NewAccount>(missing).is_err(),
                "current new account JSON must reject missing `{field}`"
            );
        }
    }
    #[test]
    fn new_account_norito_roundtrip_preserves_packed_self_delimiting_fields() {
        let _guard = guard_chain_discriminant();
        let keypair = checked_random_keypair();
        let id = AccountId::new(keypair.public_key().clone());
        let mut metadata = Metadata::default();
        metadata.insert("title".parse().expect("metadata key"), "queen");
        let label = rekey::AccountAlias::new(
            "alice".parse::<Name>().expect("label"),
            Some(rekey::AccountAliasDomain::new(
                "wonderland".parse::<Name>().expect("alias domain"),
            )),
            DataSpaceId::UNIVERSAL,
        );
        let uaid = UniversalAccountId::from_hash(Hash::prehashed([0xAB; 32]));
        let opaque_id = OpaqueAccountId::from_hash(Hash::prehashed([0xCD; 32]));
        let new_account = NewAccount::new(id)
            .with_metadata(metadata)
            .with_label(Some(label))
            .with_uaid(Some(uaid))
            .with_opaque_ids(vec![opaque_id]);
        let bytes = encode_adaptive(&new_account);
        let decoded: NewAccount = decode_adaptive(&bytes).expect("decode new account");
        assert_eq!(decoded, new_account);
        assert_eq!(decoded.controller, None);
    }
    #[test]
    fn new_account_with_revealed_multisig_controller_roundtrips() {
        let _guard = guard_chain_discriminant();
        let first = checked_random_keypair();
        let second = checked_random_keypair();
        let policy = MultisigPolicy::new(
            2,
            vec![
                MultisigMember::new(first.public_key().clone(), 1).expect("member"),
                MultisigMember::new(second.public_key().clone(), 1).expect("member"),
            ],
        )
        .expect("policy");
        let controller = AccountController::multisig(policy);
        let new_account =
            NewAccount::with_revealed_controller(controller.clone()).expect("live keys");
        assert_eq!(new_account.id, controller.account_id().expect("live keys"));
        assert_eq!(new_account.controller(), Some(&controller));
        assert!(new_account.id.is_bound_to(&controller));
        let bytes = encode_adaptive(&new_account);
        let decoded: NewAccount = decode_adaptive(&bytes).expect("decode new account");
        assert_eq!(decoded.controller(), Some(&controller));
        let json = norito::json::to_json(&new_account).expect("serialize new account");
        let decoded: NewAccount = norito::json::from_json(&json).expect("deserialize new account");
        assert_eq!(decoded.controller(), Some(&controller));
        let cleared = decoded.with_controller(None);
        assert_eq!(cleared.controller(), None);
    }
    #[test]
    fn new_account_json_rejects_duplicate_controller() {
        let _guard = guard_chain_discriminant();
        let keypair = checked_random_keypair();
        let id = AccountId::new(keypair.public_key().clone());
        let i105 = id.canonical_i105().expect("i105 encoding");
        let payload = format!(
            "{{\"id\":\"{i105}\",\"controller\":null,\"controller\":null,\"metadata\":{{}},\"label\":null,\"uaid\":null,\"opaque_ids\":[]}}"
        );
        let err = norito::json::from_json::<NewAccount>(&payload).expect_err("duplicate field");
        assert!(format!("{err}").contains("controller"), "{err}");
    }
    #[test]
    fn register_account_norito_roundtrip_matches_kagami_genesis_shape() {
        let _guard = guard_chain_discriminant();
        let keypair = checked_random_keypair();
        let id = AccountId::new(keypair.public_key().clone());
        let register = Register::account(NewAccount::new(id));
        let bytes = encode_adaptive(&register);
        let decoded: Register<Account> = decode_adaptive(&bytes).expect("decode register account");
        assert_eq!(decoded, register);
    }
    #[test]
    fn new_account_json_rejects_unknown_fields() {
        let _guard = guard_chain_discriminant();
        let keypair = checked_random_keypair();
        let id = AccountId::new(keypair.public_key().clone());
        let i105 = id.canonical_i105().expect("i105 encoding");
        let payload = format!("{{\"id\":\"{i105}\",\"metadata\":{{}},\"extra\":true}}");
        let err = norito::json::from_json::<NewAccount>(&payload).expect_err("unknown field");
        match err {
            norito::json::Error::UnknownField { field } => assert_eq!(field, "extra"),
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn canonical_account_json_preserves_original_refusal_fields_scope_and_retry() {
        use norito::core::{
            DecodeAttemptErrorKind, DecodeBudgetContext, DecodeResourceError,
            classify_decode_attempt,
        };
        use norito::json::{JsonDeserialize as _, JsonObjectKeyOwned as _};

        let _chain = guard_chain_discriminant();
        let expected = AccountId::new(
            checked_keypair_from_seed(vec![0x6c; 32])
                .public_key()
                .clone(),
        );
        let literal = expected.canonical_i105().unwrap();
        let value = norito::json::Value::String(literal.clone());
        let wire = norito::json::to_json(&literal).unwrap();
        let source_pointer = value.as_str().unwrap().as_ptr();
        let limits = |bytes| {
            norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, bytes, usize::MAX)
        };
        let decode = |mode| match mode {
            0 => AccountId::json_from_value(&value),
            1 => AccountId::from_json_key_text(&literal),
            2 => norito::json::from_json::<AccountId>(&wire),
            _ => unreachable!("three actual canonical JSON API owners"),
        };
        let demands = [0, 1, 2].map(|mode| {
            let (decoded, usage) =
                norito::core::with_decode_limits_measured(limits(usize::MAX), || decode(mode));
            assert_eq!(decoded.unwrap(), expected);
            let demand = usage.total_allocated_bytes();
            assert!(demand > 0);
            demand
        });
        let context_limit = demands
            .iter()
            .try_fold(0_usize, |total, demand| total.checked_add(*demand))
            .unwrap()
            .checked_mul(2)
            .unwrap();
        let pool = iroha_allocation::AllocationBudget::new(
            DecodeBudgetContext::allocation_layout().size(),
        );
        let original = DecodeBudgetContext::try_new_owned(limits(context_limit), &pool).unwrap();
        let baseline = pool.reserved_bytes();
        // The original pool owns the decoder counters. These ordinary JSON controls do not
        // claim physical admission of the returned account graph.
        for (mode, demand) in demands.into_iter().enumerate() {
            let decode = || decode(mode);
            let mut observed = None;
            let before = original.consumed_allocated_bytes();
            let refusal = original.with(|| norito::with_decode_limits_scope(limits(demand - 1), || {
                classify_decode_attempt(|| {
                    let error = decode().expect_err("one-byte-short canonical decoder must refuse");
                    let norito::json::Error::ScopedDecodeResource(origin) = &error else {
                        panic!("canonical AccountId JSON must retain the original scoped refusal: {error:?}");
                    };
                    observed = Some(origin.clone());
                    Err::<(), _>(error.into_core_error())
                })
            })).unwrap_err();
            assert_eq!(refusal.kind(), DecodeAttemptErrorKind::EnclosingLimit);
            let refusal = refusal.into_error();
            assert_eq!(
                refusal.decode_resource_error(),
                Some(DecodeResourceError::TotalAllocationExceeded {
                    attempted: u64::try_from(demand).unwrap(),
                    limit: u64::try_from(demand - 1).unwrap(),
                })
            );
            let norito::Error::ScopedDecodeResource(returned) = refusal else {
                panic!("canonical JSON must return its exact original observer");
            };
            assert_eq!(returned, observed.unwrap());
            drop(returned);
            assert_eq!(pool.reserved_bytes(), baseline);
            let after_refusal = original.consumed_allocated_bytes();
            assert!(after_refusal >= before);
            // The original outer context records the attempted charge before the
            // narrower inner ceiling refuses it. Its counters are cumulative and
            // must not be refunded or replaced by the failed inner operation.
            assert_eq!(after_refusal - before, u64::try_from(demand).unwrap());
            let retry = original
                .with(decode)
                .expect("same input and original context retry");
            assert_eq!(retry, expected);
            assert_eq!(
                original.consumed_allocated_bytes() - after_refusal,
                u64::try_from(demand).unwrap()
            );
            drop(retry);
            assert_eq!(pool.reserved_bytes(), baseline);

            let (error, usage) =
                norito::core::with_decode_limits_measured(limits(demand - 1), decode);
            let error = error
                .expect_err("same input unscoped quota refusal")
                .into_core_error();
            assert_eq!(
                error.decode_resource_error(),
                Some(DecodeResourceError::TotalAllocationExceeded {
                    attempted: u64::try_from(demand).unwrap(),
                    limit: u64::try_from(demand - 1).unwrap(),
                })
            );
            assert!(!matches!(error, norito::Error::ScopedDecodeResource(_)));
            assert!(usage.total_allocated_bytes() < demand);
        }
        let invalid = AccountId::json_from_value(&norito::json::Value::Bool(false)).unwrap_err();
        assert!(matches!(
            invalid,
            norito::json::Error::WithPos {
                msg: "invalid I105 account identifier",
                byte: 0,
                line: 1,
                col: 1,
            }
        ));
        assert_eq!(value.as_str().unwrap().as_ptr(), source_pointer);
        assert_eq!(value.as_str(), Some(literal.as_str()));
        drop(original);
        assert_eq!(pool.reserved_bytes(), 0);
    }

    #[test]
    fn committed_literal_reservation_charges_the_parser_scratch() {
        let _chain = guard_chain_discriminant();
        let literal = AccountId::new(
            checked_keypair_from_seed(vec![0x5c; 32])
                .public_key()
                .clone(),
        )
        .canonical_i105()
        .unwrap();
        let limits = |bytes| {
            norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, bytes, usize::MAX)
        };
        let (reserved, usage) =
            norito::core::with_decode_limits_measured(limits(usize::MAX), || {
                reserve_account_literal_decode(&literal)
            });
        reserved.unwrap();
        assert_eq!(
            Some(usage.total_allocated_bytes()),
            commitment::i105_decode_scratch(&literal)
        );
        norito::with_decode_limits_scope(limits(0), || {
            let refusal = reserve_account_literal_decode(&literal).unwrap_err();
            assert!(norito::core::decode_error_matches_active_limits(&refusal));
        });
        // Outside a decode scope nothing is charged.
        reserve_account_literal_decode(&literal).unwrap();
    }

    #[test]
    fn canonical_account_public_parser_preserves_original_address_cause_and_diagnostics() {
        let _chain = guard_chain_discriminant();
        let expected = AccountId::new(
            checked_keypair_from_seed(vec![0x6d; 32])
                .public_key()
                .clone(),
        );
        let literal = expected.canonical_i105().unwrap();
        let limits = |bytes| {
            norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, bytes, usize::MAX)
        };
        // An I105 literal decodes to 50 inline bytes: the parser charges no
        // decode allocation, so no allocation limit can refuse it.
        let (_, usage) = norito::core::with_decode_limits_measured(limits(usize::MAX), || {
            AccountId::parse_encoded(&literal)
        });
        assert_eq!(usage.total_allocated_bytes(), 0);
        assert_eq!(
            norito::with_decode_limits_scope(limits(0), || AccountId::parse_encoded(&literal))
                .unwrap(),
            expected
        );
        assert_eq!(
            norito::with_decode_limits_scope(limits(0), || AccountId::canonicalize(&literal))
                .unwrap(),
            literal
        );
        assert!(matches!(
            AccountId::parse_encoded(" alice@root "),
            Err(AccountIdParseError::InvalidFormat)
        ));
        assert_eq!(
            AccountId::parse_encoded(" alice@root ")
                .unwrap_err()
                .to_string(),
            ERR_ACCOUNT_LITERAL_FORMAT
        );
        // The literal with its last checksum digit changed.
        let mut checksum = literal.clone();
        let last = checksum.pop().unwrap();
        checksum.push(if last == '1' { '2' } else { '1' });
        let error = AccountId::parse_encoded(&checksum).unwrap_err();
        assert!(matches!(
            error,
            AccountIdParseError::Address(AccountAddressError::ChecksumMismatch)
        ));
        assert_eq!(
            error.code_str(),
            AccountAddressErrorCode::ChecksumMismatch.as_str()
        );
        assert!(!error.is_decode_resource_limit());
    }
}
