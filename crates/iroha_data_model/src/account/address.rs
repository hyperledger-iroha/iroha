//! Account address text forms (`specs/account_id_commitment.md` section 2.4).
//!
//! The I105 alphabet, its chain sentinels and checksum, the chain discriminant
//! setting, and [`AccountAddress`], an account's 50 ID bytes viewed as an
//! address payload. Every text form encodes the ID bytes and nothing else: an
//! address yields no key or policy. The retired embedded-controller layout has
//! no decoder here; its literals and bytes are refused at their header byte
//! with `ERR_INVALID_NORM_VERSION`.
use super::{
    AccountId,
    commitment::{AccountIdBytes, AccountIdBytesError},
};
use core::{fmt, str::FromStr};
use iroha_schema::{Ident, IntoSchema, MetaMap, Metadata, TypeId, VecMeta};

use norito::json::{self, JsonDeserialize, JsonSerialize};
use norito::{
    DeserializePayload, SerializePayload,
    core::{self as ncore, Archived},
};
use std::{
    cell::Cell,
    sync::atomic::{AtomicU16, Ordering},
};
use thiserror::Error;

/// Obtain the currently configured chain discriminant for i105 literal encoding,
/// honoring any thread-local override.
#[must_use]
pub fn chain_discriminant() -> u16 {
    CHAIN_DISCRIMINANT_OVERRIDE.with(|cell| {
        cell.get()
            .unwrap_or_else(|| CHAIN_DISCRIMINANT.load(Ordering::Relaxed))
    })
}
/// Set the global chain discriminant used by i105 addresses, returning the previous value.
pub fn set_chain_discriminant(discriminant: u16) -> u16 {
    CHAIN_DISCRIMINANT.swap(discriminant, Ordering::Relaxed)
}
const I105_SENTINEL_SORA: &str = "sora";
const I105_SENTINEL_TEST: &str = "test";
const I105_SENTINEL_DEV: &str = "dev";
const I105_SENTINEL_FALLBACK_PREFIX: &str = "n";
pub(super) const I105_CHECKSUM_LEN: usize = 6;
const I105_BASE_U8: u8 = 105;
pub(super) const I105_BASE: u32 = I105_BASE_U8 as u32;
pub(super) const CHAIN_DISCRIMINANT_SORA: u16 = 0x02F1;
pub(super) const CHAIN_DISCRIMINANT_TEST: u16 = 0x0171;
pub(super) const CHAIN_DISCRIMINANT_DEV: u16 = 0x0000;
const DEFAULT_CHAIN_DISCRIMINANT: u16 = CHAIN_DISCRIMINANT_SORA;
static CHAIN_DISCRIMINANT: AtomicU16 = AtomicU16::new(DEFAULT_CHAIN_DISCRIMINANT);
thread_local! {
    static CHAIN_DISCRIMINANT_OVERRIDE: Cell<Option<u16>> = const { Cell::new(None) };
}
/// Scoped chain discriminant override for the current thread.
#[derive(Debug)]
pub struct ChainDiscriminantGuard(Option<u16>);
impl ChainDiscriminantGuard {
    /// Override the chain discriminant for the current thread.
    pub fn enter(discriminant: u16) -> Self {
        let previous = CHAIN_DISCRIMINANT_OVERRIDE.with(|cell| {
            let prev = cell.get();
            cell.set(Some(discriminant));
            prev
        });
        Self(previous)
    }
}
impl Drop for ChainDiscriminantGuard {
    fn drop(&mut self) {
        CHAIN_DISCRIMINANT_OVERRIDE.with(|cell| cell.set(self.0));
    }
}
/// An account's 50 ID bytes as an address payload (section 2.4).
///
/// Its Norito payload is a `Vec<u8>` of the ID bytes, as the payload of
/// [`AccountId`] is; its JSON form is the canonical hex literal.
// Use the same explicit ownership semantics as AccountId.
#[allow(missing_copy_implementations)]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::account::address::AccountAddress")]
pub struct AccountAddress(AccountIdBytes);
impl AccountAddress {
    /// Whether `bytes` are exactly the ID bytes of `account`.
    #[must_use]
    pub fn matches_account_id_bytes(account: &AccountId, bytes: &[u8]) -> bool {
        account.id_bytes().as_ref() == bytes
    }

    /// The address of `account`: its ID bytes.
    ///
    /// # Errors
    ///
    /// None; the signature is kept for the address consumers.
    #[allow(clippy::unnecessary_wraps)]
    pub fn from_account_id(account: &AccountId) -> Result<Self, AccountAddressError> {
        Ok(Self(*account.id_bytes()))
    }
    /// The ID bytes of this address.
    #[must_use]
    pub const fn id_bytes(&self) -> &AccountIdBytes {
        &self.0
    }
    /// Encode the payload as a canonical I105 literal using the active chain discriminant.
    ///
    /// # Errors
    ///
    /// None; the signature is kept for the text consumers.
    pub fn to_i105(&self) -> Result<String, AccountAddressError> {
        self.to_i105_for_discriminant(chain_discriminant())
    }
    /// Encode the payload as a canonical I105 literal with a specific chain discriminant.
    ///
    /// # Errors
    ///
    /// None; the signature is kept for the text consumers.
    #[allow(clippy::unnecessary_wraps)]
    pub fn to_i105_for_discriminant(
        &self,
        discriminant: u16,
    ) -> Result<String, AccountAddressError> {
        Ok(self.0.to_i105(discriminant))
    }
    /// Parse the 50 ID bytes (section 2.3).
    ///
    /// # Errors
    ///
    /// The parser's error. Bytes of the retired embedded-controller layout
    /// fail at their header byte with
    /// [`AccountAddressError::InvalidNormVersion`].
    pub fn from_canonical_bytes(bytes: &[u8]) -> Result<Self, AccountAddressError> {
        AccountIdBytes::parse(bytes)
            .map(Self)
            .map_err(AccountAddressError::from)
    }
    /// Decode a canonical I105 literal of the configured chain.
    ///
    /// # Errors
    ///
    /// The text and parser errors of sections 2.3 and 2.4, including
    /// [`AccountAddressError::UnexpectedNetworkPrefix`] for another chain.
    pub fn from_i105(encoded: &str) -> Result<Self, AccountAddressError> {
        Self::from_i105_for_discriminant(encoded, Some(chain_discriminant()))
    }
    /// Decode an I105 literal, optionally enforcing an expected chain discriminant.
    ///
    /// # Errors
    ///
    /// The text and parser errors of sections 2.3 and 2.4.
    pub fn from_i105_for_discriminant(
        encoded: &str,
        expected_discriminant: Option<u16>,
    ) -> Result<Self, AccountAddressError> {
        match expected_discriminant {
            Some(expected) => AccountIdBytes::from_i105_for_discriminant(encoded, expected),
            None => AccountIdBytes::from_i105(encoded).map(|(_, id)| id),
        }
        .map(Self)
        .map_err(AccountAddressError::from)
    }
    /// Return the chain discriminant named by a canonical I105 literal.
    ///
    /// # Errors
    ///
    /// Returns [`AccountAddressError`] if the string is not a valid I105 literal.
    pub fn i105_discriminant(encoded: &str) -> Result<u16, AccountAddressError> {
        if encoded.is_empty() || encoded.trim() != encoded {
            return Err(AccountAddressError::UnsupportedAddressFormat);
        }
        AccountIdBytes::from_i105(encoded)
            .map(|(discriminant, _)| discriminant)
            .map_err(AccountAddressError::from)
    }
    /// Parse an address string in strict encoded I105 form.
    ///
    /// # Errors
    ///
    /// [`AccountAddressError::InvalidLength`] for empty input and
    /// [`AccountAddressError::UnsupportedAddressFormat`] for padded input,
    /// canonical hex and text with no chain sentinel (including a numeric
    /// sentinel with a leading zero). Once a sentinel is read, the I105 and
    /// parser errors are preserved. An active Norito allocation budget must
    /// cover conversion scratch before the first payload is decoded.
    pub fn parse_encoded(
        input: &str,
        expected_discriminant: Option<u16>,
    ) -> Result<Self, AccountAddressError> {
        if input.trim() == input && super::commitment::has_i105_sentinel(input) {
            let scratch = super::commitment::i105_decode_scratch(input)
                .ok_or(AccountAddressError::DecodeResourceLimit)?;
            ncore::reserve_decode_allocation(scratch)
                .map_err(AccountAddressError::from_decode_error)?;
        }
        Self::parse_precharged_i105(input, expected_discriminant)
    }

    /// JSON consumers have already reserved the same scratch via
    /// `reserve_account_literal_json_decode`, including on the hex branch.
    pub(crate) fn parse_precharged_i105(
        input: &str,
        expected_discriminant: Option<u16>,
    ) -> Result<Self, AccountAddressError> {
        if input.trim().is_empty() {
            return Err(AccountAddressError::InvalidLength);
        }
        if input.trim() != input || input.starts_with("0x") || input.starts_with("0X") {
            return Err(AccountAddressError::UnsupportedAddressFormat);
        }
        Self::from_i105_for_discriminant(input, expected_discriminant).map_err(
            |error| match error {
                AccountAddressError::MissingI105Sentinel => {
                    AccountAddressError::UnsupportedAddressFormat
                }
                error => error,
            },
        )
    }
    /// The 50 ID bytes, which [`Self::from_canonical_bytes`] parses.
    ///
    /// # Errors
    ///
    /// None; the signature is kept for the address consumers.
    #[allow(clippy::unnecessary_wraps)]
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, AccountAddressError> {
        Ok(self.0.as_ref().to_vec())
    }
    /// The canonical hex form: `0x` and 100 lowercase hex digits.
    ///
    /// # Errors
    ///
    /// None; the signature is kept for the address consumers.
    #[allow(clippy::unnecessary_wraps)]
    pub fn canonical_hex(&self) -> Result<String, AccountAddressError> {
        Ok(self.0.to_canonical_hex())
    }
    /// The account whose ID bytes these are.
    ///
    /// # Errors
    ///
    /// None; the signature is kept for the address consumers.
    #[allow(clippy::unnecessary_wraps)]
    pub fn to_account_id(&self) -> Result<AccountId, AccountAddressError> {
        Ok(AccountId::from_id_bytes(self.0))
    }
}
impl FromStr for AccountAddress {
    type Err = AccountAddressError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse_encoded(s, None)
    }
}
impl TypeId for AccountAddress {
    fn id() -> Ident {
        "iroha_data_model::account::address::AccountAddress".to_owned()
    }
}
impl IntoSchema for AccountAddress {
    fn type_name() -> Ident {
        "AccountAddress".to_owned()
    }
    fn update_schema_map(map: &mut MetaMap) {
        if !map.insert::<Self>(Metadata::Vec(VecMeta {
            ty: core::any::TypeId::of::<u8>(),
        })) {
            return;
        }
        <u8 as IntoSchema>::update_schema_map(map);
    }
}

impl SerializePayload for AccountAddress {
    fn serialize(&self, writer: &mut norito::core::Encoder<'_>) -> Result<(), ncore::Error> {
        SerializePayload::serialize(&self.0.as_ref(), writer)
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        SerializePayload::encoded_len_hint(&self.0.as_ref())
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        SerializePayload::encoded_len_exact(&self.0.as_ref())
    }
}

impl<'de> DeserializePayload<'de> for AccountAddress {
    fn deserialize(archived: &'de Archived<Self>) -> Self {
        Self::try_deserialize(archived)
            .expect("archived AccountAddress must contain canonical bytes")
    }
    fn try_deserialize(archived: &'de Archived<Self>) -> Result<Self, ncore::Error> {
        let bytes = <Vec<u8> as DeserializePayload>::try_deserialize(archived.cast())?;
        AccountIdBytes::parse(&bytes)
            .map(Self)
            .map_err(|error| ncore::Error::InvalidValue {
                context: error.code(),
            })
    }
}

impl JsonSerialize for AccountAddress {
    fn json_serialize(&self, out: &mut String) {
        json::write_json_string(&self.0.to_canonical_hex(), out);
    }
    fn json_serialize_to(
        &self,
        out: &mut dyn json::JsonWriteSink,
    ) -> Result<(), json::BoundedJsonError> {
        out.push('"')?;
        out.push_str(&self.0.to_canonical_hex())?;
        out.push('"')
    }
}

impl JsonDeserialize for AccountAddress {
    fn json_deserialize(parser: &mut json::Parser<'_>) -> Result<Self, json::Error> {
        let literal = parser.parse_string()?;
        account_address_from_json_str(&literal)
    }

    fn json_from_value(value: &json::Value) -> Result<Self, json::Error> {
        let json::Value::String(value) = value else {
            return Err(invalid_account_address_json());
        };
        account_address_from_json_str(value)
    }
}

impl json::JsonObjectKey for AccountAddress {
    fn visit_json_key_text<E>(
        &self,
        mut visitor: impl FnMut(&str) -> Result<(), E>,
    ) -> Result<(), E> {
        visitor(&self.0.to_canonical_hex())
    }

    fn visit_json_key_text_checked(
        &self,
        mut visitor: impl FnMut(&str) -> Result<(), json::BoundedJsonError>,
    ) -> Result<(), json::BoundedJsonError> {
        visitor(&self.0.to_canonical_hex())
    }
}

impl json::JsonObjectKeyOwned for AccountAddress {
    fn from_json_key_text(key: &str) -> Result<Self, json::Error> {
        account_address_from_json_str(key)
    }
}

/// An I105 literal of any chain, or the canonical hex form (`0x` and
/// lowercase digits only).
fn account_address_from_json_str(literal: &str) -> Result<AccountAddress, json::Error> {
    super::reserve_account_literal_json_decode(literal)?;
    match AccountAddress::parse_precharged_i105(literal, None) {
        Ok(address) => Ok(address),
        Err(AccountAddressError::UnsupportedAddressFormat) => {
            AccountIdBytes::from_canonical_hex(literal)
                .map(AccountAddress)
                .map_err(|error| map_account_address_json_error(error.into()))
        }
        Err(error) => Err(map_account_address_json_error(error)),
    }
}

pub(crate) fn map_account_address_json_error(error: AccountAddressError) -> json::Error {
    match error {
        AccountAddressError::UnsupportedImplementation(original) => {
            json::Error::UnsupportedFeature(original.algorithm.as_static_str())
        }
        AccountAddressError::DecodeResourceLimit => json::Error::DecodeResourceLimit,
        AccountAddressError::DecodeResource(resource) => json::Error::DecodeResource(resource),
        AccountAddressError::ScopedDecodeResource(origin) => {
            json::Error::ScopedDecodeResource(origin)
        }
        _ => invalid_account_address_json(),
    }
}

fn invalid_account_address_json() -> json::Error {
    json::Error::Message("invalid account address".to_owned())
}

/// Write the I105 chain sentinel for `discriminant` without allocating.
///
/// Named chains use their fixed sentinel; any other discriminant is `n` followed by its decimal
/// value, which always fits the six-byte scratch buffer.
#[doc(hidden)]
pub fn write_i105_sentinel(discriminant: u16, numeric: &mut [u8; 6]) -> &[u8] {
    match discriminant {
        CHAIN_DISCRIMINANT_SORA => I105_SENTINEL_SORA.as_bytes(),
        CHAIN_DISCRIMINANT_TEST => I105_SENTINEL_TEST.as_bytes(),
        CHAIN_DISCRIMINANT_DEV => I105_SENTINEL_DEV.as_bytes(),
        discriminant => {
            numeric[0] = I105_SENTINEL_FALLBACK_PREFIX.as_bytes()[0];
            let mut reversed = [0_u8; 5];
            let mut value = discriminant;
            let mut digits = 0_usize;
            loop {
                reversed[digits] = b'0'
                    + u8::try_from(value % 10).expect("decimal sentinel digit fits in one byte");
                digits += 1;
                value /= 10;
                if value == 0 {
                    break;
                }
            }
            for index in 0..digits {
                numeric[index + 1] = reversed[digits - 1 - index];
            }
            &numeric[..=digits]
        }
    }
}
/// Stable error codes surfaced by address encoders/decoders (sections 2.3 and
/// 2.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountAddressErrorCode {
    /// A known signing algorithm has no local key-validation implementation
    /// (key admission only).
    UnsupportedImplementation,
    /// Public key payload failed validation (key admission only).
    InvalidPublicKey,
    /// Unknown curve identifier encountered (key admission only).
    UnknownCurve,
    /// Address header version outside supported range.
    InvalidHeaderVersion,
    /// Normalisation version outside supported range; a retired
    /// embedded-controller payload has 1.
    InvalidNormVersion,
    /// Payload length invalid for the requested operation.
    InvalidLength,
    /// i105 checksum validation failed.
    ChecksumMismatch,
    /// Canonical hexadecimal payload failed to decode.
    InvalidHexAddress,
    /// Chain discriminant prefix did not match expectation.
    UnexpectedNetworkPrefix,
    /// Unknown address class encountered.
    UnknownAddressClass,
    /// Reserved extension flag set unexpectedly.
    UnexpectedExtensionFlag,
    /// The curve byte is zero in a single-key ID, or non-zero in another class.
    InvalidCurveByte,
    /// A decoder bound, scoped quota or allocation request failed.
    DecodeResourceLimit,
    /// i105 form missing the expected chain-discriminant sentinel.
    MissingI105Sentinel,
    /// i105 form shorter than minimal payload.
    I105TooShort,
    /// Invalid character in i105 alphabet.
    InvalidI105Char,
    /// Address string format unsupported.
    UnsupportedAddressFormat,
}
impl AccountAddressErrorCode {
    /// Stable string representation suitable for telemetry/logging.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UnsupportedImplementation => "ERR_UNSUPPORTED_IMPLEMENTATION",
            Self::InvalidPublicKey => "ERR_INVALID_PUBLIC_KEY",
            Self::UnknownCurve => "ERR_UNKNOWN_CURVE",
            Self::InvalidHeaderVersion => "ERR_INVALID_HEADER_VERSION",
            Self::InvalidNormVersion => "ERR_INVALID_NORM_VERSION",
            Self::InvalidLength => "ERR_INVALID_LENGTH",
            Self::ChecksumMismatch => "ERR_CHECKSUM_MISMATCH",
            Self::InvalidHexAddress => "ERR_INVALID_HEX_ADDRESS",
            Self::UnexpectedNetworkPrefix => "ERR_UNEXPECTED_NETWORK_PREFIX",
            Self::UnknownAddressClass => "ERR_UNKNOWN_ADDRESS_CLASS",
            Self::UnexpectedExtensionFlag => "ERR_UNEXPECTED_EXTENSION_FLAG",
            Self::InvalidCurveByte => "ERR_INVALID_CURVE_BYTE",
            Self::DecodeResourceLimit => "ERR_DECODE_RESOURCE_LIMIT",
            Self::MissingI105Sentinel => "ERR_MISSING_I105_SENTINEL",
            Self::I105TooShort => "ERR_I105_TOO_SHORT",
            Self::InvalidI105Char => "ERR_INVALID_I105_CHAR",
            Self::UnsupportedAddressFormat => "ERR_UNSUPPORTED_ADDRESS_FORMAT",
        }
    }
}
/// Errors raised during address decoding: the ID parser's and the text
/// forms' refusals (sections 2.3 and 2.4), and the refusals of key admission
/// (`CurveId::admit_public_key`, section 6.7), which the ID parser never
/// raises.
#[derive(Clone, Debug, Error)]
pub enum AccountAddressError {
    /// A known canonical algorithm lacks a local public-key decoder.
    #[error("{0}")]
    UnsupportedImplementation(iroha_crypto::UnsupportedImplementation),
    /// Public key payload could not be parsed for the declared curve.
    #[error("invalid public key payload for declared curve")]
    InvalidPublicKey,
    /// Curve identifier is not recognised.
    #[error("unknown curve identifier: {0}")]
    UnknownCurve(u8),
    /// Exact decoder resource fields without original observer provenance.
    #[error("{0}")]
    DecodeResource(#[source] ncore::DecodeResourceError),
    /// Original decoder refusal, including its private budget and attempt identity.
    #[error("{0}")]
    ScopedDecodeResource(#[source] ncore::ScopedDecodeResourceError),
    /// Address header version is outside the supported range.
    #[error("invalid address header version: {0}")]
    InvalidHeaderVersion(u8),
    /// Normalisation version flag is outside the supported range.
    #[error("invalid normalization version: {0}")]
    InvalidNormVersion(u8),
    /// Data length is invalid for the requested operation.
    #[error("invalid length for address payload")]
    InvalidLength,
    /// i105 checksum validation failed.
    #[error("i105 checksum mismatch")]
    ChecksumMismatch,
    /// Canonical hexadecimal payload could not be decoded.
    #[error("invalid canonical hex account address")]
    InvalidHexAddress,
    /// Chain discriminant prefix did not match expectations.
    #[error("unexpected i105 chain discriminant: expected {expected}, found {found}")]
    UnexpectedNetworkPrefix {
        /// Chain discriminant we expected to decode.
        expected: u16,
        /// Chain discriminant decoded from the prefix bytes.
        found: u16,
    },
    /// Encountered an unknown address class.
    #[error("unknown address class: {0}")]
    UnknownAddressClass(u8),
    /// Address header sets the reserved extension flag.
    #[error("address header reserves extension flag but it was set")]
    UnexpectedExtensionFlag,
    /// The curve byte is zero in a single-key ID, or non-zero in another class.
    #[error("invalid account ID curve byte: {0:#04x}")]
    InvalidCurveByte(u8),
    /// A deterministic bound was exceeded without an allocation refusal.
    #[error("account address decode resource limit exceeded")]
    DecodeResourceLimit,
    /// i105 form is missing the expected chain-discriminant sentinel.
    #[error("i105 address is missing the expected chain-discriminant sentinel")]
    MissingI105Sentinel,
    /// i105 form is too short to contain payload and checksum.
    #[error("i105 address too short")]
    I105TooShort,
    /// Encountered a character outside of the i105 alphabet.
    #[error("invalid character `{0}` in i105 address")]
    InvalidI105Char(char),
    /// Address string is not in a recognised format.
    #[error("unsupported account address format")]
    UnsupportedAddressFormat,
}
impl From<AccountIdBytesError> for AccountAddressError {
    fn from(error: AccountIdBytesError) -> Self {
        match error {
            AccountIdBytesError::InvalidLength => Self::InvalidLength,
            AccountIdBytesError::UnexpectedExtensionFlag => Self::UnexpectedExtensionFlag,
            AccountIdBytesError::UnknownAddressClass(class) => Self::UnknownAddressClass(class),
            AccountIdBytesError::InvalidHeaderVersion(version) => {
                Self::InvalidHeaderVersion(version)
            }
            AccountIdBytesError::InvalidNormVersion(version) => Self::InvalidNormVersion(version),
            AccountIdBytesError::InvalidCurveByte(curve) => Self::InvalidCurveByte(curve),
            AccountIdBytesError::ChecksumMismatch => Self::ChecksumMismatch,
            AccountIdBytesError::UnexpectedNetworkPrefix { expected, found } => {
                Self::UnexpectedNetworkPrefix { expected, found }
            }
            AccountIdBytesError::MissingI105Sentinel => Self::MissingI105Sentinel,
            AccountIdBytesError::I105TooShort => Self::I105TooShort,
            AccountIdBytesError::InvalidI105Char(symbol) => Self::InvalidI105Char(symbol),
            AccountIdBytesError::UnsupportedAddressFormat => Self::UnsupportedAddressFormat,
            AccountIdBytesError::InvalidHexAddress => Self::InvalidHexAddress,
            AccountIdBytesError::DecodeResourceLimit => Self::DecodeResourceLimit,
            AccountIdBytesError::AllocationFailed { bytes } => {
                Self::DecodeResource(ncore::DecodeResourceError::AllocationFailed { bytes })
            }
        }
    }
}
impl From<super::curve::CurveRegistryError> for AccountAddressError {
    fn from(error: super::curve::CurveRegistryError) -> Self {
        match error {
            super::curve::CurveRegistryError::UnknownCurveId(curve) => Self::UnknownCurve(curve),
        }
    }
}
impl AccountAddressError {
    /// The refusal of a key decode under the active Norito decode budget:
    /// its resource cause, missing parser, or [`Self::InvalidPublicKey`].
    pub(super) fn from_decode_error(error: ncore::Error) -> Self {
        if let Some(original) =
            iroha_crypto::UnsupportedImplementation::from_public_key_decode_error(&error)
        {
            return Self::UnsupportedImplementation(original);
        }
        // SPEC: §13.4 DM55 erases the key decoder's original resource fields and scope.
        if cfg!(all(test, sumeragi_model_mutation = "DM55"))
            && error.decode_resource_error().is_some()
        {
            return Self::DecodeResourceLimit;
        }
        match error {
            ncore::Error::ScopedDecodeResource(origin) => Self::ScopedDecodeResource(origin),
            ncore::Error::Json(json::Error::ScopedDecodeResource(origin)) => {
                Self::ScopedDecodeResource(origin)
            }
            ncore::Error::Json(json::Error::DecodeResource(resource)) => {
                Self::DecodeResource(resource)
            }
            ncore::Error::Json(json::Error::DecodeResourceLimit) => Self::DecodeResourceLimit,
            error => error
                .decode_resource_error()
                .map_or(Self::InvalidPublicKey, Self::DecodeResource),
        }
    }

    /// Whether address work was refused by a decode bound or allocator.
    #[must_use]
    pub const fn is_decode_resource_limit(&self) -> bool {
        matches!(
            self,
            Self::DecodeResourceLimit | Self::DecodeResource(_) | Self::ScopedDecodeResource(_)
        )
    }

    /// Stable error code attached to this failure.
    #[must_use]
    pub const fn code(&self) -> AccountAddressErrorCode {
        match self {
            Self::UnsupportedImplementation(_) => {
                AccountAddressErrorCode::UnsupportedImplementation
            }
            Self::InvalidPublicKey => AccountAddressErrorCode::InvalidPublicKey,
            Self::UnknownCurve(_) => AccountAddressErrorCode::UnknownCurve,
            Self::DecodeResource(_) | Self::ScopedDecodeResource(_) => {
                AccountAddressErrorCode::DecodeResourceLimit
            }
            Self::InvalidHeaderVersion(_) => AccountAddressErrorCode::InvalidHeaderVersion,
            Self::InvalidNormVersion(_) => AccountAddressErrorCode::InvalidNormVersion,
            Self::InvalidLength => AccountAddressErrorCode::InvalidLength,
            Self::ChecksumMismatch => AccountAddressErrorCode::ChecksumMismatch,
            Self::InvalidHexAddress => AccountAddressErrorCode::InvalidHexAddress,
            Self::UnexpectedNetworkPrefix { .. } => {
                AccountAddressErrorCode::UnexpectedNetworkPrefix
            }
            Self::UnknownAddressClass(_) => AccountAddressErrorCode::UnknownAddressClass,
            Self::UnexpectedExtensionFlag => AccountAddressErrorCode::UnexpectedExtensionFlag,
            Self::InvalidCurveByte(_) => AccountAddressErrorCode::InvalidCurveByte,
            Self::DecodeResourceLimit => AccountAddressErrorCode::DecodeResourceLimit,
            Self::MissingI105Sentinel => AccountAddressErrorCode::MissingI105Sentinel,
            Self::I105TooShort => AccountAddressErrorCode::I105TooShort,
            Self::InvalidI105Char(_) => AccountAddressErrorCode::InvalidI105Char,
            Self::UnsupportedAddressFormat => AccountAddressErrorCode::UnsupportedAddressFormat,
        }
    }
    /// Stable string identifier for this failure.
    #[must_use]
    pub const fn code_str(&self) -> &'static str {
        self.code().as_str()
    }
}
impl fmt::Display for AccountAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0.to_canonical_hex())
    }
}
/// Bech32m checksum digits over the `snx` domain for a canonical account payload.
#[doc(hidden)]
#[must_use]
pub fn i105_checksum_digits(canonical: &[u8]) -> [u8; I105_CHECKSUM_LEN] {
    crate::bech32::create_checksum(
        crate::bech32::Variant::Bech32m,
        "snx",
        crate::bech32::BytesToValues::new(canonical),
    )
}

pub(super) fn lookup_i105_digit(symbol: char) -> Option<u8> {
    I105_DIGITS_BY_SYMBOL
        .binary_search_by_key(&symbol, |entry| entry.0)
        .ok()
        .map(|index| I105_DIGITS_BY_SYMBOL[index].1)
}
/// Symbol for one I105 digit, or `None` outside the 105-digit alphabet.
#[doc(hidden)]
#[inline]
#[must_use]
pub fn i105_symbol(digit: u8) -> Option<&'static str> {
    I105_SYMBOLS.get(usize::from(digit)).copied()
}
const BASE58_ALPHABET: [&str; 58] = [
    "1", "2", "3", "4", "5", "6", "7", "8", "9", "A", "B", "C", "D", "E", "F", "G", "H", "J", "K",
    "L", "M", "N", "P", "Q", "R", "S", "T", "U", "V", "W", "X", "Y", "Z", "a", "b", "c", "d", "e",
    "f", "g", "h", "i", "j", "k", "m", "n", "o", "p", "q", "r", "s", "t", "u", "v", "w", "x", "y",
    "z",
];
const IROHA_POEM_KANA_HALFWIDTH: [&str; 47] = [
    "ｲ", "ﾛ", "ﾊ", "ﾆ", "ﾎ", "ﾍ", "ﾄ", "ﾁ", "ﾘ", "ﾇ", "ﾙ", "ｦ", "ﾜ", "ｶ", "ﾖ", "ﾀ", "ﾚ", "ｿ", "ﾂ",
    "ﾈ", "ﾅ", "ﾗ", "ﾑ", "ｳ", "ヰ", "ﾉ", "ｵ", "ｸ", "ﾔ", "ﾏ", "ｹ", "ﾌ", "ｺ", "ｴ", "ﾃ", "ｱ", "ｻ", "ｷ",
    "ﾕ", "ﾒ", "ﾐ", "ｼ", "ヱ", "ﾋ", "ﾓ", "ｾ", "ｽ",
];
const fn i105_symbols() -> [&'static str; I105_BASE_U8 as usize] {
    let mut table = [""; I105_BASE_U8 as usize];
    let mut index = 0;
    while index < BASE58_ALPHABET.len() {
        table[index] = BASE58_ALPHABET[index];
        index += 1;
    }
    let mut kana = 0;
    while kana < IROHA_POEM_KANA_HALFWIDTH.len() {
        table[BASE58_ALPHABET.len() + kana] = IROHA_POEM_KANA_HALFWIDTH[kana];
        kana += 1;
    }
    table
}
/// The I105 digit alphabet in digit order: Base58 followed by the half-width Iroha poem kana.
#[doc(hidden)]
pub const I105_SYMBOLS: [&str; I105_BASE_U8 as usize] = i105_symbols();
/// The character a symbol spells; every symbol is one ASCII or three-byte character.
const fn i105_symbol_char(symbol: &str) -> char {
    let bytes = symbol.as_bytes();
    let scalar = match bytes.len() {
        1 => bytes[0] as u32,
        3 => {
            ((bytes[0] as u32 & 0x0F) << 12)
                | ((bytes[1] as u32 & 0x3F) << 6)
                | (bytes[2] as u32 & 0x3F)
        }
        _ => panic!("an I105 symbol must be one ASCII or three-byte character"),
    };
    match char::from_u32(scalar) {
        Some(character) => character,
        None => panic!("an I105 symbol must be a Unicode scalar value"),
    }
}
const fn i105_digits_by_symbol() -> [(char, u8); I105_BASE_U8 as usize] {
    let mut table = [('\0', 0); I105_BASE_U8 as usize];
    let mut digit = 0;
    while digit < I105_BASE_U8 {
        let symbol = i105_symbol_char(I105_SYMBOLS[digit as usize]);
        let mut slot = digit as usize;
        while slot > 0 && table[slot - 1].0 as u32 > symbol as u32 {
            table[slot] = table[slot - 1];
            slot -= 1;
        }
        table[slot] = (symbol, digit);
        digit += 1;
    }
    table
}
/// Digits sorted by character. Account literals decode one character at a time, so a
/// scan of the alphabet would dominate reading a record that names many accounts.
static I105_DIGITS_BY_SYMBOL: [(char, u8); I105_BASE_U8 as usize] = i105_digits_by_symbol();

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// Vector V1 of `specs/account_id_commitment.md` section 10.
    const V1_HEX: &str = "0401e8e885793cf8f8c9b48b2c06414ccadc8ca9490abe2fad797c796e0104e177536156d6a62d923013882c2307bc486e10";
    /// Vector V5 (2-of-3 Ed25519 multisig).
    const V5_HEX: &str = "0c00b291ae61e5412a137f0f10381d4fb2e2c7c42357d7148425d204c390042ce0d4d67682b13a50d03649f1ff5a86b7cc92";
    /// Vector V7 (protocol).
    const V7_HEX: &str = "1400c43571be6a78de4d2fc273cc6718008f0d8d55896059944e7ee646c33ac42f2b05d98e4091debef1a984af56fb1dfed3";

    fn address(hex_id: &str) -> AccountAddress {
        AccountAddress::from_canonical_bytes(&hex::decode(hex_id).unwrap()).unwrap()
    }

    #[test]
    fn digit_lookup_matches_the_alphabet_for_every_character() {
        let expected = I105_SYMBOLS
            .iter()
            .enumerate()
            .map(|(digit, symbol)| {
                let mut characters = symbol.chars();
                let character = characters.next().expect("non-empty symbol");
                assert_eq!(characters.next(), None, "{symbol} is one character");
                (character, u8::try_from(digit).expect("digit fits u8"))
            })
            .collect::<std::collections::BTreeMap<_, _>>();
        assert_eq!(expected.len(), I105_SYMBOLS.len(), "symbols are distinct");
        for character in char::MIN..=char::MAX {
            assert_eq!(
                lookup_i105_digit(character),
                expected.get(&character).copied(),
                "{character:?}"
            );
        }
    }

    #[test]
    fn chain_discriminant_guard_scopes_override() {
        let _outer = ChainDiscriminantGuard::enter(42);
        let original = chain_discriminant();
        {
            let _guard = ChainDiscriminantGuard::enter(original.wrapping_add(1));
            assert_eq!(chain_discriminant(), original.wrapping_add(1));
        }
        assert_eq!(chain_discriminant(), original);
    }

    #[test]
    fn chain_discriminant_guard_is_thread_local() {
        let original = chain_discriminant();
        let scoped = original.wrapping_add(17);
        let _guard = ChainDiscriminantGuard::enter(scoped);
        assert_eq!(chain_discriminant(), scoped);
        let thread_seen = std::thread::spawn(chain_discriminant)
            .join()
            .expect("thread should report its chain discriminant");
        assert_eq!(
            thread_seen, original,
            "thread-local override must not mutate the process-global discriminant"
        );
    }

    #[test]
    fn iroha_poem_kana_matches_expected_order() {
        const EXPECTED: [&str; 47] = [
            "ｲ", "ﾛ", "ﾊ", "ﾆ", "ﾎ", "ﾍ", "ﾄ", "ﾁ", "ﾘ", "ﾇ", "ﾙ", "ｦ", "ﾜ", "ｶ", "ﾖ", "ﾀ", "ﾚ",
            "ｿ", "ﾂ", "ﾈ", "ﾅ", "ﾗ", "ﾑ", "ｳ", "ヰ", "ﾉ", "ｵ", "ｸ", "ﾔ", "ﾏ", "ｹ", "ﾌ", "ｺ", "ｴ",
            "ﾃ", "ｱ", "ｻ", "ｷ", "ﾕ", "ﾒ", "ﾐ", "ｼ", "ヱ", "ﾋ", "ﾓ", "ｾ", "ｽ",
        ];
        assert_eq!(IROHA_POEM_KANA_HALFWIDTH, EXPECTED);
    }

    #[test]
    fn i105_alphabet_has_unique_canonical_symbols() {
        let mut symbols = BTreeSet::new();
        for symbol in BASE58_ALPHABET {
            assert!(symbols.insert(symbol), "duplicate Base58 symbol {symbol}");
        }
        for symbol in IROHA_POEM_KANA_HALFWIDTH {
            assert!(
                symbols.insert(symbol),
                "duplicate Iroha poem symbol {symbol}"
            );
        }
        assert_eq!(symbols.len(), I105_SYMBOLS.len());
    }

    #[test]
    fn encoded_address_charges_conversion_once_and_preserves_retry() {
        let limits = |bytes| {
            norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, bytes, usize::MAX)
        };
        let expected = address(V1_HEX);
        for discriminant in [CHAIN_DISCRIMINANT_SORA, 777] {
            let literal = expected.to_i105_for_discriminant(discriminant).unwrap();
            let scratch = crate::account::commitment::i105_decode_scratch(&literal).unwrap();
            let parse = || AccountAddress::parse_encoded(&literal, None);
            assert!(matches!(
                norito::with_decode_limits_scope(limits(0), parse),
                Err(AccountAddressError::DecodeResource(
                    ncore::DecodeResourceError::TotalAllocationExceeded { limit: 0, .. }
                ))
            ));
            let (parsed, usage) = ncore::with_decode_limits_measured(limits(scratch), parse);
            assert_eq!(parsed.unwrap(), expected);
            assert_eq!(usage.total_allocated_bytes(), scratch);
            let (parsed, usage) = ncore::with_decode_limits_measured(limits(scratch), || {
                account_address_from_json_str(&literal)
            });
            assert_eq!(parsed.unwrap(), expected);
            assert_eq!(usage.total_allocated_bytes(), scratch);
        }
        for invalid in ["not-an-encoded-account", "0x00", "sora ", "n0753"] {
            assert!(matches!(
                norito::with_decode_limits_scope(limits(0), || AccountAddress::parse_encoded(
                    invalid, None
                )),
                Err(AccountAddressError::UnsupportedAddressFormat)
            ));
        }
    }

    #[test]
    fn address_text_and_byte_forms_round_trip_for_every_class() {
        for hex_id in [V1_HEX, V5_HEX, V7_HEX] {
            let address = address(hex_id);
            assert_eq!(hex::encode(address.canonical_bytes().unwrap()), hex_id);
            assert_eq!(address.canonical_hex().unwrap(), format!("0x{hex_id}"));
            assert_eq!(address.to_string(), format!("0x{hex_id}"));
            for discriminant in [
                CHAIN_DISCRIMINANT_SORA,
                CHAIN_DISCRIMINANT_TEST,
                CHAIN_DISCRIMINANT_DEV,
                753,
            ] {
                let literal = address.to_i105_for_discriminant(discriminant).unwrap();
                assert_eq!(
                    AccountAddress::from_i105_for_discriminant(&literal, Some(discriminant)).ok(),
                    Some(address.clone())
                );
                assert_eq!(
                    AccountAddress::parse_encoded(&literal, None).ok(),
                    Some(address.clone())
                );
                assert_eq!(
                    AccountAddress::i105_discriminant(&literal).ok(),
                    Some(discriminant)
                );
            }
            let account = address.to_account_id().unwrap();
            assert_eq!(
                AccountAddress::from_account_id(&account).ok(),
                Some(address.clone())
            );
            assert!(AccountAddress::matches_account_id_bytes(
                &account,
                &hex::decode(hex_id).unwrap()
            ));
            assert!(!AccountAddress::matches_account_id_bytes(
                &account,
                &hex::decode(&hex_id[..98]).unwrap()
            ));
        }
    }

    #[test]
    fn address_codecs_carry_the_id_bytes_only() {
        let address = address(V1_HEX);
        let payload = norito::codec::Encode::encode(&address);
        assert_eq!(hex::encode(&payload), format!("3200000000000000{V1_HEX}"));
        let decoded: AccountAddress = norito::codec::Decode::decode(&mut payload.as_slice())
            .expect("the address payload decodes");
        assert_eq!(decoded, address);
        let json = norito::json::to_json(&address).unwrap();
        assert_eq!(json, format!("\"0x{V1_HEX}\""));
        assert_eq!(
            norito::json::from_str::<AccountAddress>(&json).unwrap(),
            address
        );
        // Canonical hex only: no uppercase digits and no missing prefix.
        let upper = format!("\"0x{}\"", V1_HEX.to_uppercase());
        assert!(norito::json::from_str::<AccountAddress>(&upper).is_err());
        assert!(norito::json::from_str::<AccountAddress>(&format!("\"{V1_HEX}\"")).is_err());
    }

    #[test]
    fn retired_and_malformed_inputs_keep_their_codes() {
        // A retired single-key payload: header 0x02 (normalization version 1).
        let mut retired = vec![0x02, 0x00, 0x01, 0x20];
        retired.extend([0x11; 32]);
        assert!(matches!(
            AccountAddress::from_canonical_bytes(&retired),
            Err(AccountAddressError::InvalidNormVersion(1))
        ));
        let id = hex::decode(V1_HEX).unwrap();
        assert!(matches!(
            AccountAddress::from_canonical_bytes(&id[..49]),
            Err(AccountAddressError::InvalidLength)
        ));
        let mut long = id.clone();
        long.push(0);
        assert!(matches!(
            AccountAddress::from_canonical_bytes(&long),
            Err(AccountAddressError::InvalidLength)
        ));
        let mut zero_curve = id;
        zero_curve[1] = 0;
        assert!(matches!(
            AccountAddress::from_canonical_bytes(&zero_curve),
            Err(AccountAddressError::InvalidCurveByte(0))
        ));
        assert!(matches!(
            AccountAddress::parse_encoded("", None),
            Err(AccountAddressError::InvalidLength)
        ));
        assert!(matches!(
            AccountAddress::parse_encoded(&format!("0x{V1_HEX}"), None),
            Err(AccountAddressError::UnsupportedAddressFormat)
        ));
        let literal = address(V1_HEX)
            .to_i105_for_discriminant(CHAIN_DISCRIMINANT_SORA)
            .unwrap();
        // A numeric sentinel with a leading zero names no chain.
        assert!(matches!(
            AccountAddress::parse_encoded(&literal.replacen("sora", "n0753", 1), None),
            Err(AccountAddressError::UnsupportedAddressFormat)
        ));
        assert!(matches!(
            AccountAddress::from_i105_for_discriminant(&literal, Some(CHAIN_DISCRIMINANT_TEST)),
            Err(AccountAddressError::UnexpectedNetworkPrefix {
                expected: CHAIN_DISCRIMINANT_TEST,
                found: CHAIN_DISCRIMINANT_SORA,
            })
        ));
        assert!(matches!(
            AccountAddress::parse_encoded(&format!(" {literal}"), None),
            Err(AccountAddressError::UnsupportedAddressFormat)
        ));
    }

    #[test]
    fn every_id_parser_error_has_its_address_code() {
        for (error, code) in [
            (AccountIdBytesError::InvalidLength, "ERR_INVALID_LENGTH"),
            (
                AccountIdBytesError::UnexpectedExtensionFlag,
                "ERR_UNEXPECTED_EXTENSION_FLAG",
            ),
            (
                AccountIdBytesError::UnknownAddressClass(3),
                "ERR_UNKNOWN_ADDRESS_CLASS",
            ),
            (
                AccountIdBytesError::InvalidHeaderVersion(1),
                "ERR_INVALID_HEADER_VERSION",
            ),
            (
                AccountIdBytesError::InvalidNormVersion(1),
                "ERR_INVALID_NORM_VERSION",
            ),
            (
                AccountIdBytesError::InvalidCurveByte(0),
                "ERR_INVALID_CURVE_BYTE",
            ),
            (
                AccountIdBytesError::ChecksumMismatch,
                "ERR_CHECKSUM_MISMATCH",
            ),
            (
                AccountIdBytesError::UnexpectedNetworkPrefix {
                    expected: 1,
                    found: 2,
                },
                "ERR_UNEXPECTED_NETWORK_PREFIX",
            ),
            (
                AccountIdBytesError::MissingI105Sentinel,
                "ERR_MISSING_I105_SENTINEL",
            ),
            (AccountIdBytesError::I105TooShort, "ERR_I105_TOO_SHORT"),
            (
                AccountIdBytesError::InvalidI105Char('!'),
                "ERR_INVALID_I105_CHAR",
            ),
            (
                AccountIdBytesError::UnsupportedAddressFormat,
                "ERR_UNSUPPORTED_ADDRESS_FORMAT",
            ),
            (
                AccountIdBytesError::InvalidHexAddress,
                "ERR_INVALID_HEX_ADDRESS",
            ),
            (
                AccountIdBytesError::DecodeResourceLimit,
                "ERR_DECODE_RESOURCE_LIMIT",
            ),
            (
                AccountIdBytesError::AllocationFailed { bytes: 60 },
                "ERR_DECODE_RESOURCE_LIMIT",
            ),
        ] {
            assert_eq!(error.code(), code);
            assert_eq!(AccountAddressError::from(error).code_str(), code);
        }
        assert!(AccountAddressError::DecodeResourceLimit.is_decode_resource_limit());
        assert!(!AccountAddressError::InvalidLength.is_decode_resource_limit());
    }
}
