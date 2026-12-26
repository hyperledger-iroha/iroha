//! Account ID commitments: the fixed 50-byte account identifier of
//! `specs/account_id_commitment.md`.
//!
//! Every ID is `header · curve_id · digest`. The digest is unkeyed `BLAKE2b`
//! with a 48-byte output, a zero salt and the personalization
//! `iroha:acct:id:v1`, taken over the header byte followed by the controller
//! payload (section 3.2). Parsing reads the header, the length and the curve
//! byte only: the digest is opaque, and no algorithm registry or cryptographic
//! implementation is consulted (section 2.3). Computing a commitment decodes no
//! key either. Key bytes are hashed as given; checking their structure is the
//! caller's admission step (section 5.3, W3).
//!
//! The I105 and canonical hex text forms of section 2.4 are here too. Section
//! 10 and `fixtures/account/id_commitment_vectors.json` pin every value.
//!
//! `AccountIdBytes` is the representation of `AccountId`. The I105 alphabet,
//! its digit lookup, its checksum and the named chain discriminants live in
//! `account::address`, beside the chain discriminant setting they serve.

use blake2::{
    Blake2bMac,
    digest::{Mac, consts::U48},
};
use core::fmt;
use iroha_crypto::Algorithm;
use thiserror::Error;

use super::{
    address::{
        CHAIN_DISCRIMINANT_DEV, CHAIN_DISCRIMINANT_SORA, CHAIN_DISCRIMINANT_TEST, I105_BASE,
        I105_CHECKSUM_LEN, I105_SYMBOLS, i105_checksum_digits, lookup_i105_digit,
        write_i105_sentinel,
    },
    curve::CurveId,
    protocol_domains::ProtocolDomain,
};

/// Length of every account ID in bytes.
pub const ACCOUNT_ID_LEN: usize = 50;
/// Length of the commitment digest that ends every ID.
pub const ACCOUNT_ID_DIGEST_LEN: usize = 48;
/// Personalization of the commitment's `BLAKE2b` parameter block.
pub const ACCOUNT_ID_PERSONALIZATION: &[u8; 16] = b"iroha:acct:id:v1";
/// Normalization version of the commitment form (header bits 2 to 1).
pub const ACCOUNT_ID_NORM_VERSION: u8 = 2;
/// The only multisig policy version a commitment accepts.
pub const MULTISIG_POLICY_VERSION: u8 = 1;
/// Longest I105 payload, in symbols, that the decoder reads.
///
/// A 50-byte ID needs at most 66 symbols. The bound keeps every retired
/// single-key literal, and every retired multisig literal of up to about 13,700
/// bytes, decodable, so that they still fail at their header byte with
/// `ERR_INVALID_NORM_VERSION`. A longer payload is refused with
/// `ERR_DECODE_RESOURCE_LIMIT` before its quadratic-time base conversion, and a
/// literal is converted at most once at this length (see
/// [`AccountIdBytes::from_i105`]).
pub const MAX_I105_PAYLOAD_SYMBOLS: usize = 16_384;

const HEADER_VERSION: u8 = 0;
const CONTROLLER_SINGLE_KEY_TAG: u8 = 0x00;
const CONTROLLER_MULTISIG_TAG: u8 = 0x01;
const CONTROLLER_SINGLE_KEY_EXTENDED_TAG: u8 = 0x02;
/// Fifty bytes need at most 60 base-105 digits.
const MAX_ID_DIGITS: usize = 64;
/// Symbols in the payload of the longest ID literal: an ID's header byte is
/// never zero, so its 50 bytes have at most 60 base-105 digits, and the
/// checksum follows them (section 2.4).
const LONGEST_ID_PAYLOAD_SYMBOLS: usize = 60 + I105_CHECKSUM_LEN;
/// Chain discriminants whose sentinels are names: `sora`, `test` and `dev`.
const NAMED_CHAIN_DISCRIMINANTS: [u16; 3] = [
    CHAIN_DISCRIMINANT_SORA,
    CHAIN_DISCRIMINANT_TEST,
    CHAIN_DISCRIMINANT_DEV,
];
const NUMERIC_SENTINEL_PREFIX: char = 'n';
const MAX_NUMERIC_SENTINEL_DIGITS: usize = 5;
const LOWER_HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";

/// Class of an account ID (section 2.2), read from bits 4 to 3 of its header.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AccountClass {
    /// Controlled by one key; the clear curve byte names its algorithm.
    SingleKey,
    /// Controlled by a multisig policy; the curve byte is `0x00`.
    Multisig,
    /// Owned by protocol logic. It has no controller and never signs; the
    /// curve byte is `0x00`.
    Protocol,
}

impl AccountClass {
    /// Every class, in header order.
    pub const ALL: [Self; 3] = [Self::SingleKey, Self::Multisig, Self::Protocol];

    /// The class field of the header.
    pub const fn bits(self) -> u8 {
        match self {
            Self::SingleKey => 0,
            Self::Multisig => 1,
            Self::Protocol => 2,
        }
    }

    /// The header byte of every ID of this class: `0x04`, `0x0C` or `0x14`.
    pub const fn header(self) -> u8 {
        (HEADER_VERSION << 5) | (self.bits() << 3) | (ACCOUNT_ID_NORM_VERSION << 1)
    }

    /// Stable name, as account inspection reports it.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SingleKey => "single_key",
            Self::Multisig => "multisig",
            Self::Protocol => "protocol",
        }
    }

    const fn from_bits(bits: u8) -> Option<Self> {
        match bits {
            0 => Some(Self::SingleKey),
            1 => Some(Self::Multisig),
            2 => Some(Self::Protocol),
            _ => None,
        }
    }
}

/// Why ID bytes, an I105 literal or a canonical hex literal were refused.
///
/// [`Self::code`] gives the stable `ERR_*` code of sections 2.3 and 2.4.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum AccountIdBytesError {
    /// Empty input, or not exactly 50 bytes after an accepted header.
    #[error("invalid account ID length")]
    InvalidLength,
    /// The header sets the reserved extension bit.
    #[error("account ID header sets the reserved extension flag")]
    UnexpectedExtensionFlag,
    /// The header names an unassigned class.
    #[error("unknown account ID class: {0}")]
    UnknownAddressClass(u8),
    /// The header version is not 0.
    #[error("invalid account ID header version: {0}")]
    InvalidHeaderVersion(u8),
    /// The normalization version is not 2. A literal of the retired
    /// embedded-controller layout has 1.
    #[error("invalid account ID normalization version: {0}")]
    InvalidNormVersion(u8),
    /// The curve byte is zero in a single-key ID, or non-zero in another class.
    #[error("invalid account ID curve byte: {0:#04x}")]
    InvalidCurveByte(u8),
    /// The I105 checksum does not match the decoded bytes.
    #[error("i105 checksum mismatch")]
    ChecksumMismatch,
    /// The I105 sentinel names another chain.
    #[error("unexpected i105 chain discriminant: expected {expected}, found {found}")]
    UnexpectedNetworkPrefix {
        /// The chain discriminant the caller expects.
        expected: u16,
        /// The chain discriminant the literal names.
        found: u16,
    },
    /// The literal starts with no chain sentinel.
    #[error("i105 literal is missing its chain sentinel")]
    MissingI105Sentinel,
    /// The literal is too short to hold a payload and its checksum.
    #[error("i105 literal too short")]
    I105TooShort,
    /// The literal contains a character outside the I105 alphabet.
    #[error("invalid character `{0}` in i105 literal")]
    InvalidI105Char(char),
    /// The literal decodes under more than one numeric sentinel.
    #[error("unsupported account literal format")]
    UnsupportedAddressFormat,
    /// The canonical hex form is not `0x` followed by lowercase hex pairs.
    #[error("invalid canonical hex account ID")]
    InvalidHexAddress,
    /// The payload exceeds the protocol's symbol bound.
    #[error("account ID decode resource limit exceeded")]
    DecodeResourceLimit,
    /// The allocator refused scratch for a bounded I105 conversion.
    #[error("account ID decode allocation of {bytes} bytes failed")]
    AllocationFailed {
        /// Requested byte length of the original scratch layout.
        bytes: u64,
    },
}

impl AccountIdBytesError {
    fn i105_allocation_failure(bytes: usize) -> Self {
        // SPEC: §13.4 DM60 loses the allocator cause at the original request.
        if cfg!(all(test, sumeragi_model_mutation = "DM60")) {
            return Self::DecodeResourceLimit;
        }
        Self::AllocationFailed {
            bytes: u64::try_from(bytes).expect("I105 scratch is bounded by the symbol limit"),
        }
    }

    /// Stable error code (`specs/account_id_commitment.md` sections 2.3 and 2.4).
    pub const fn code(self) -> &'static str {
        match self {
            Self::InvalidLength => "ERR_INVALID_LENGTH",
            Self::UnexpectedExtensionFlag => "ERR_UNEXPECTED_EXTENSION_FLAG",
            Self::UnknownAddressClass(_) => "ERR_UNKNOWN_ADDRESS_CLASS",
            Self::InvalidHeaderVersion(_) => "ERR_INVALID_HEADER_VERSION",
            Self::InvalidNormVersion(_) => "ERR_INVALID_NORM_VERSION",
            Self::InvalidCurveByte(_) => "ERR_INVALID_CURVE_BYTE",
            Self::ChecksumMismatch => "ERR_CHECKSUM_MISMATCH",
            Self::UnexpectedNetworkPrefix { .. } => "ERR_UNEXPECTED_NETWORK_PREFIX",
            Self::MissingI105Sentinel => "ERR_MISSING_I105_SENTINEL",
            Self::I105TooShort => "ERR_I105_TOO_SHORT",
            Self::InvalidI105Char(_) => "ERR_INVALID_I105_CHAR",
            Self::UnsupportedAddressFormat => "ERR_UNSUPPORTED_ADDRESS_FORMAT",
            Self::InvalidHexAddress => "ERR_INVALID_HEX_ADDRESS",
            Self::DecodeResourceLimit | Self::AllocationFailed { .. } => {
                "ERR_DECODE_RESOURCE_LIMIT"
            }
        }
    }
}

/// Why an ID's algorithm cannot be read (section 2.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum AccountAlgorithmError {
    /// The ID is a multisig or protocol ID.
    #[error("account ID is not a single-key ID")]
    NotSingleKey,
    /// The clear curve byte is not assigned to any algorithm.
    #[error("unassigned account curve identifier: {0:#04x}")]
    UnassignedCurve(u8),
}

/// Why a controller cannot be committed to.
///
/// The commitment hashes key bytes without decoding them, so these are the
/// framing and policy-shape rules only; a key's structural envelope is checked
/// by the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum CommitmentInputError {
    /// A stored `PublicKey` cannot expose its algorithm and payload, as after
    /// `zeroize_for_confidential_discard`. Raw witness bytes never give it.
    #[error("public key cannot expose its algorithm and payload")]
    MalformedKey,
    /// A key is longer than 65,535 bytes.
    #[error("public key payload longer than 65,535 bytes")]
    KeyTooLong,
    /// The policy version is not [`MULTISIG_POLICY_VERSION`].
    #[error("unsupported multisig policy version: {0}")]
    UnsupportedPolicyVersion(u8),
    /// The policy has no members or more than 65,535.
    #[error("multisig policy must have 1 to 65,535 members")]
    MemberCount,
    /// The policy's canonical payload as a `MultisigPolicy` exceeds
    /// [`MULTISIG_POLICY_MAX_ENCODED_BYTES_V1`](super::MULTISIG_POLICY_MAX_ENCODED_BYTES_V1).
    /// The length itself is reported by `MultisigPolicyError::PolicyTooLarge`; this
    /// error stays `Copy` and as small as the other shape refusals.
    #[error("multisig policy encodes to more than 262,144 bytes")]
    PolicyTooLarge,
    /// A member has weight 0.
    #[error("multisig member weight must be non-zero")]
    ZeroWeight,
    /// The threshold is 0.
    #[error("multisig threshold must be non-zero")]
    ZeroThreshold,
    /// The threshold exceeds the members' total weight.
    #[error("multisig threshold exceeds the total member weight")]
    ThresholdAboveTotalWeight,
    /// Members are not strictly increasing by algorithm name, then key bytes.
    #[error("multisig members are not in canonical order or repeat a key")]
    NonCanonicalMemberOrder,
}

/// One multisig member as a commitment hashes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommitmentMember<'a> {
    /// Signing algorithm of the member key.
    pub algorithm: Algorithm,
    /// Key payload without its algorithm tag (`PublicKey::to_bytes`).
    pub key: &'a [u8],
    /// Voting weight.
    pub weight: u16,
}

impl<'a> CommitmentMember<'a> {
    /// A member with `algorithm`, key payload `key` and `weight`.
    pub const fn new(algorithm: Algorithm, key: &'a [u8], weight: u16) -> Self {
        Self {
            algorithm,
            key,
            weight,
        }
    }

    /// `MultisigPolicy` order: the algorithm's canonical name in ASCII bytes,
    /// then the key bytes. `PublicKey`'s own order follows the wire tag and
    /// differs.
    fn canonical_order_key(&self) -> (&'static [u8], &'a [u8]) {
        (self.algorithm.as_static_str().as_bytes(), self.key)
    }
}

/// The commitment digest of `preimage` (section 3.1).
pub fn commitment_digest(preimage: &[u8]) -> [u8; ACCOUNT_ID_DIGEST_LEN] {
    let mut sink = DigestSink::new();
    sink.put(preimage);
    sink.finish()
}

/// The preimage of a single-key ID (section 3.2): the header, then the
/// single-key controller payload with the account curve identifier.
///
/// # Errors
///
/// [`CommitmentInputError::KeyTooLong`] when `key` exceeds 65,535 bytes.
pub fn single_key_preimage(
    algorithm: Algorithm,
    key: &[u8],
) -> Result<Vec<u8>, CommitmentInputError> {
    let mut preimage = Vec::new();
    write_single_key(&mut preimage, algorithm, key)?;
    Ok(preimage)
}

/// The preimage of a multisig ID (section 3.2): the header, then the multisig
/// controller payload over `members` in the order given.
///
/// # Errors
///
/// A [`CommitmentInputError`] when the policy breaks a shape rule, including
/// members out of canonical order, so that no ID is ever computed over a
/// non-canonical member list.
pub fn multisig_preimage(
    version: u8,
    threshold: u16,
    members: &[CommitmentMember<'_>],
) -> Result<Vec<u8>, CommitmentInputError> {
    let mut preimage = Vec::new();
    write_multisig(&mut preimage, version, threshold, members.iter().copied())?;
    Ok(preimage)
}

/// The preimage of a protocol ID (section 3.2): the header, the framed domain,
/// the field count and the framed fields.
pub fn protocol_preimage(domain: ProtocolDomain, fields: &[&[u8]]) -> Vec<u8> {
    let mut preimage = Vec::new();
    write_protocol(&mut preimage, domain, fields);
    preimage
}

/// The 50 bytes of an account ID (section 2.2), accepted by the section 2.3
/// parser.
///
/// `Ord` is the lexicographic order of the bytes, so single-key IDs sort before
/// multisig IDs, which sort before protocol IDs.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AccountIdBytes([u8; ACCOUNT_ID_LEN]);

impl AccountIdBytes {
    /// The ID of the single key `key` of `algorithm`.
    ///
    /// The curve byte is `CurveId::from_algorithm(algorithm)`, never the
    /// `PublicKey` wire tag.
    ///
    /// # Errors
    ///
    /// [`CommitmentInputError::KeyTooLong`] when `key` exceeds 65,535 bytes.
    pub fn single_key(algorithm: Algorithm, key: &[u8]) -> Result<Self, CommitmentInputError> {
        let mut sink = DigestSink::new();
        write_single_key(&mut sink, algorithm, key)?;
        Ok(Self::assemble(
            AccountClass::SingleKey,
            CurveId::from_algorithm(algorithm).as_u8(),
            &sink.finish(),
        ))
    }

    /// The ID of the multisig policy (`version`, `threshold`, `members`).
    ///
    /// # Errors
    ///
    /// As [`multisig_preimage`].
    pub fn multisig(
        version: u8,
        threshold: u16,
        members: &[CommitmentMember<'_>],
    ) -> Result<Self, CommitmentInputError> {
        Self::multisig_of_members(version, threshold, members.iter().copied())
    }

    /// As [`Self::multisig`], reading `members` in place: a witness's
    /// borrowed members are hashed without being collected.
    pub(super) fn multisig_of_members<'m>(
        version: u8,
        threshold: u16,
        members: impl ExactSizeIterator<Item = CommitmentMember<'m>> + Clone,
    ) -> Result<Self, CommitmentInputError> {
        let mut sink = DigestSink::new();
        write_multisig(&mut sink, version, threshold, members)?;
        Ok(Self::assemble(AccountClass::Multisig, 0, &sink.finish()))
    }

    /// The protocol ID derived from `domain` and `fields`.
    pub fn protocol(domain: ProtocolDomain, fields: &[&[u8]]) -> Self {
        let mut sink = DigestSink::new();
        write_protocol(&mut sink, domain, fields);
        Self::assemble(AccountClass::Protocol, 0, &sink.finish())
    }

    fn assemble(class: AccountClass, curve: u8, digest: &[u8; ACCOUNT_ID_DIGEST_LEN]) -> Self {
        let mut bytes = [0; ACCOUNT_ID_LEN];
        bytes[0] = class.header();
        bytes[1] = curve;
        bytes[2..].copy_from_slice(digest);
        Self(bytes)
    }

    /// Parse exactly one ID (section 2.3).
    ///
    /// Checks, in order: empty input; the header's extension bit, class,
    /// version and normalization version; the length; the curve byte. Nothing
    /// else is read: any non-zero curve byte of a single-key ID parses,
    /// assigned or not.
    ///
    /// # Errors
    ///
    /// The first failed check, as an [`AccountIdBytesError`].
    pub fn parse(bytes: &[u8]) -> Result<Self, AccountIdBytesError> {
        let Some(&header) = bytes.first() else {
            return Err(AccountIdBytesError::InvalidLength);
        };
        let class = header_class(header)?;
        let Ok(id) = <[u8; ACCOUNT_ID_LEN]>::try_from(bytes) else {
            return Err(AccountIdBytesError::InvalidLength);
        };
        let curve = id[1];
        if (class == AccountClass::SingleKey) == (curve == 0) {
            return Err(AccountIdBytesError::InvalidCurveByte(curve));
        }
        Ok(Self(id))
    }

    /// Overwrite the bytes with zeros before a confidential copy is dropped.
    /// The result is no ID: the parser refuses its header byte.
    pub(super) fn zeroize_for_confidential_discard(&mut self) {
        iroha_crypto::zeroize_value_for_confidential_discard(&mut self.0);
    }

    /// The ID bytes.
    pub const fn as_bytes(&self) -> &[u8; ACCOUNT_ID_LEN] {
        &self.0
    }

    /// The ID bytes, by value.
    pub const fn to_array(self) -> [u8; ACCOUNT_ID_LEN] {
        self.0
    }

    /// The class named by the header.
    pub const fn class(&self) -> AccountClass {
        match (self.0[0] >> 3) & 0b11 {
            0 => AccountClass::SingleKey,
            1 => AccountClass::Multisig,
            _ => AccountClass::Protocol,
        }
    }

    /// The clear curve byte of a single-key ID; `None` for other classes.
    pub const fn curve_id(&self) -> Option<u8> {
        match self.class() {
            AccountClass::SingleKey => Some(self.0[1]),
            AccountClass::Multisig | AccountClass::Protocol => None,
        }
    }

    /// The algorithm named by a single-key ID's curve byte.
    ///
    /// # Errors
    ///
    /// [`AccountAlgorithmError::NotSingleKey`] for other classes and
    /// [`AccountAlgorithmError::UnassignedCurve`] for a curve byte no algorithm
    /// has.
    pub fn single_key_algorithm(&self) -> Result<Algorithm, AccountAlgorithmError> {
        let curve = self.curve_id().ok_or(AccountAlgorithmError::NotSingleKey)?;
        CurveId::try_from(curve)
            .ok()
            .and_then(CurveId::try_algorithm)
            .ok_or(AccountAlgorithmError::UnassignedCurve(curve))
    }

    /// The commitment digest, the last 48 bytes.
    pub fn digest(&self) -> [u8; ACCOUNT_ID_DIGEST_LEN] {
        let mut digest = [0; ACCOUNT_ID_DIGEST_LEN];
        digest.copy_from_slice(&self.0[2..]);
        digest
    }

    /// The canonical hex form: `0x` and 100 lowercase hex digits.
    pub fn to_canonical_hex(self) -> String {
        let mut text = String::with_capacity(2 + 2 * ACCOUNT_ID_LEN);
        text.push_str("0x");
        for byte in self.0 {
            text.push(char::from(LOWER_HEX_DIGITS[usize::from(byte >> 4)]));
            text.push(char::from(LOWER_HEX_DIGITS[usize::from(byte & 0x0f)]));
        }
        text
    }

    /// Parse the canonical hex form, then the bytes (section 2.3).
    ///
    /// Only the canonical spelling is accepted: `0x` and lowercase hex. Only
    /// a form of exactly 100 digits is decoded, and nothing is allocated; any
    /// other digit count gives the error the parser gives for that many bytes:
    /// empty input, then a fault in the header byte, then the length.
    ///
    /// # Errors
    ///
    /// [`AccountIdBytesError::InvalidHexAddress`] for any other spelling, then
    /// the parser's errors.
    pub fn from_canonical_hex(text: &str) -> Result<Self, AccountIdBytesError> {
        let digits = text
            .strip_prefix("0x")
            .ok_or(AccountIdBytesError::InvalidHexAddress)?
            .as_bytes();
        if !digits.len().is_multiple_of(2)
            || !digits.iter().all(|digit| lower_hex_value(*digit).is_some())
        {
            return Err(AccountIdBytesError::InvalidHexAddress);
        }
        if digits.len() != 2 * ACCOUNT_ID_LEN {
            let Some(header) = digits.first_chunk::<2>() else {
                return Err(AccountIdBytesError::InvalidLength);
            };
            header_class(hex_byte(header)?)?;
            return Err(AccountIdBytesError::InvalidLength);
        }
        let mut bytes = [0; ACCOUNT_ID_LEN];
        for (byte, pair) in bytes.iter_mut().zip(digits.chunks_exact(2)) {
            *byte = hex_byte(pair)?;
        }
        Self::parse(&bytes)
    }

    /// The I105 literal for `chain_discriminant` (section 2.4): the sentinel,
    /// the base-105 digits of the ID bytes and the Bech32m checksum over hrp
    /// `snx`. Single-key and multisig literals have 59 digits, protocol
    /// literals 60.
    pub fn to_i105(self, chain_discriminant: u16) -> String {
        let mut literal = String::with_capacity(6 + 3 * LONGEST_ID_PAYLOAD_SYMBOLS);
        let Ok(()) = self.visit_i105(chain_discriminant, |piece| {
            literal.push_str(piece);
            Ok::<(), core::convert::Infallible>(())
        });
        literal
    }

    /// Visit the I105 literal of [`Self::to_i105`] piece by piece: the
    /// sentinel, then one symbol per digit and checksum digit. Nothing is
    /// allocated, so bounded JSON writers stream an ID without staging it.
    ///
    /// # Errors
    ///
    /// The first error `visit` returns.
    pub fn visit_i105<E>(
        &self,
        chain_discriminant: u16,
        mut visit: impl FnMut(&str) -> Result<(), E>,
    ) -> Result<(), E> {
        let mut numeric = [0; 6];
        let sentinel = write_i105_sentinel(chain_discriminant, &mut numeric);
        visit(core::str::from_utf8(sentinel).expect("chain sentinels are ASCII"))?;
        let (digits, count) = base105_digits(&self.0);
        let checksum = i105_checksum_digits(&self.0);
        for &digit in digits[..count].iter().chain(&checksum) {
            visit(I105_SYMBOLS[usize::from(digit)])?;
        }
        Ok(())
    }

    /// Parse an I105 literal under the chain sentinel it carries.
    ///
    /// Returns the chain discriminant and the ID. A numeric sentinel
    /// (`n<decimal>`) is read with each canonical sentinel of one to five
    /// digits. Every reading whose payload is no longer than an ID literal's
    /// (66 symbols) is converted to bytes; of the longer readings, which never
    /// yield an ID, only the first that passes the alphabet check is, so a
    /// retired-layout literal still reports its header byte and a corrupted one
    /// its checksum after at most one long conversion. No literal reads as an
    /// ID under two sentinels (section 2.3); the refusal for that case stays.
    ///
    /// # Errors
    ///
    /// The text errors of section 2.4 (checksum, sentinel, alphabet, length,
    /// resource bound) or the parser's errors for the decoded bytes. For a
    /// numeric sentinel, the first parser error of a converted reading, else
    /// the first reading's text error.
    pub fn from_i105(literal: &str) -> Result<(u16, Self), AccountIdBytesError> {
        decode_i105(literal, None)
    }

    /// Parse an I105 literal that must carry the sentinel of `expected`.
    ///
    /// As [`Self::from_i105`], except that for a numeric sentinel the reading
    /// under `expected`, when the literal carries it, is the one long reading
    /// converted, and its text error is reported first.
    ///
    /// # Errors
    ///
    /// [`AccountIdBytesError::UnexpectedNetworkPrefix`] for a valid literal of
    /// another chain; otherwise as [`Self::from_i105`].
    pub fn from_i105_for_discriminant(
        literal: &str,
        expected: u16,
    ) -> Result<Self, AccountIdBytesError> {
        let (found, id) = decode_i105(literal, Some(expected))?;
        if found == expected {
            Ok(id)
        } else {
            Err(AccountIdBytesError::UnexpectedNetworkPrefix { expected, found })
        }
    }
}

impl AsRef<[u8]> for AccountIdBytes {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl TryFrom<&[u8]> for AccountIdBytes {
    type Error = AccountIdBytesError;

    fn try_from(bytes: &[u8]) -> Result<Self, Self::Error> {
        Self::parse(bytes)
    }
}

impl fmt::Debug for AccountIdBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("AccountIdBytes")
            .field(&format_args!("{}", self.to_canonical_hex()))
            .finish()
    }
}

/// Section 2.3 steps on the header byte: extension bit, class, version,
/// normalization version.
fn header_class(header: u8) -> Result<AccountClass, AccountIdBytesError> {
    if header & 1 != 0 {
        return Err(AccountIdBytesError::UnexpectedExtensionFlag);
    }
    let class_bits = (header >> 3) & 0b11;
    let Some(class) = AccountClass::from_bits(class_bits) else {
        return Err(AccountIdBytesError::UnknownAddressClass(class_bits));
    };
    let version = header >> 5;
    if version != HEADER_VERSION {
        return Err(AccountIdBytesError::InvalidHeaderVersion(version));
    }
    let norm_version = (header >> 1) & 0b11;
    if norm_version != ACCOUNT_ID_NORM_VERSION {
        return Err(AccountIdBytesError::InvalidNormVersion(norm_version));
    }
    Ok(class)
}

/// Receives preimage bytes: a buffer for inspection or the hasher, so that the
/// bytes shown are the bytes hashed.
trait PreimageSink {
    fn put(&mut self, bytes: &[u8]);
}

impl PreimageSink for Vec<u8> {
    fn put(&mut self, bytes: &[u8]) {
        self.extend_from_slice(bytes);
    }
}

/// Unkeyed `BLAKE2b`-384 with zero salt and account personalization.
struct DigestSink(Blake2bMac<U48>);

impl DigestSink {
    fn new() -> Self {
        Self(
            Blake2bMac::<U48>::new_with_salt_and_personal(None, &[], ACCOUNT_ID_PERSONALIZATION)
                .expect("an empty salt and a 16-byte personalization are valid BLAKE2b parameters"),
        )
    }

    fn finish(self) -> [u8; ACCOUNT_ID_DIGEST_LEN] {
        let tag = self.0.finalize().into_bytes();
        let mut digest = [0; ACCOUNT_ID_DIGEST_LEN];
        digest.copy_from_slice(&tag);
        digest
    }
}

impl PreimageSink for DigestSink {
    fn put(&mut self, bytes: &[u8]) {
        Mac::update(&mut self.0, bytes);
    }
}

fn write_single_key(
    sink: &mut impl PreimageSink,
    algorithm: Algorithm,
    key: &[u8],
) -> Result<(), CommitmentInputError> {
    let header = AccountClass::SingleKey.header();
    let curve = CurveId::from_algorithm(algorithm).as_u8();
    if let Ok(len) = u8::try_from(key.len()) {
        sink.put(&[header, CONTROLLER_SINGLE_KEY_TAG, curve, len]);
    } else {
        let len = u16::try_from(key.len()).map_err(|_| CommitmentInputError::KeyTooLong)?;
        let [high, low] = len.to_be_bytes();
        sink.put(&[header, CONTROLLER_SINGLE_KEY_EXTENDED_TAG, curve, high, low]);
    }
    sink.put(key);
    Ok(())
}

/// The policy shape rules of `MultisigPolicy::validate_canonical_members`,
/// without key decoding. Returns the member count.
///
/// The members are read twice, in order, and nothing is collected, so a
/// witness's borrowed members are checked in place (step W3): first their key
/// lengths, for the policy's canonical length as a `MultisigPolicy` (the
/// quantity [`MULTISIG_POLICY_MAX_ENCODED_BYTES_V1`](super::MULTISIG_POLICY_MAX_ENCODED_BYTES_V1)
/// bounds), refused before any key is compared; then the member rules.
pub(super) fn check_multisig<'m>(
    version: u8,
    threshold: u16,
    members: impl ExactSizeIterator<Item = CommitmentMember<'m>> + Clone,
) -> Result<u16, CommitmentInputError> {
    if version != MULTISIG_POLICY_VERSION {
        return Err(CommitmentInputError::UnsupportedPolicyVersion(version));
    }
    let count = u16::try_from(members.len())
        .ok()
        .filter(|count| *count != 0)
        .ok_or(CommitmentInputError::MemberCount)?;
    let encoded_bytes =
        super::controller::policy_encoded_len(members.clone().map(|member| member.key.len()));
    if encoded_bytes > super::MULTISIG_POLICY_MAX_ENCODED_BYTES_V1 {
        return Err(CommitmentInputError::PolicyTooLarge);
    }
    let mut total_weight = 0_u32;
    let mut previous: Option<CommitmentMember<'m>> = None;
    for member in members {
        if u16::try_from(member.key.len()).is_err() {
            return Err(CommitmentInputError::KeyTooLong);
        }
        if member.weight == 0 {
            return Err(CommitmentInputError::ZeroWeight);
        }
        if let Some(previous) = previous
            && previous.canonical_order_key() >= member.canonical_order_key()
        {
            return Err(CommitmentInputError::NonCanonicalMemberOrder);
        }
        // At most 65,535 members of weight at most 65,535: below `u32::MAX`.
        total_weight += u32::from(member.weight);
        previous = Some(member);
    }
    if threshold == 0 {
        return Err(CommitmentInputError::ZeroThreshold);
    }
    if u32::from(threshold) > total_weight {
        return Err(CommitmentInputError::ThresholdAboveTotalWeight);
    }
    Ok(count)
}

/// `members` is read twice, by the shape check and by the writer, and never
/// collected.
fn write_multisig<'m>(
    sink: &mut impl PreimageSink,
    version: u8,
    threshold: u16,
    members: impl ExactSizeIterator<Item = CommitmentMember<'m>> + Clone,
) -> Result<(), CommitmentInputError> {
    let count = check_multisig(version, threshold, members.clone())?;
    let [threshold_high, threshold_low] = threshold.to_be_bytes();
    let [count_high, count_low] = count.to_be_bytes();
    sink.put(&[
        AccountClass::Multisig.header(),
        CONTROLLER_MULTISIG_TAG,
        version,
        threshold_high,
        threshold_low,
        count_high,
        count_low,
    ]);
    for member in members {
        let len = u16::try_from(member.key.len()).map_err(|_| CommitmentInputError::KeyTooLong)?;
        let [weight_high, weight_low] = member.weight.to_be_bytes();
        let [len_high, len_low] = len.to_be_bytes();
        sink.put(&[
            CurveId::from_algorithm(member.algorithm).as_u8(),
            weight_high,
            weight_low,
            len_high,
            len_low,
        ]);
        sink.put(member.key);
    }
    Ok(())
}

fn write_protocol(sink: &mut impl PreimageSink, domain: ProtocolDomain, fields: &[&[u8]]) {
    sink.put(&[AccountClass::Protocol.header()]);
    write_frame(sink, domain.as_bytes());
    sink.put(&(fields.len() as u64).to_be_bytes());
    for field in fields {
        write_frame(sink, field);
    }
}

/// `len(bytes):u64 BE · bytes`.
fn write_frame(sink: &mut impl PreimageSink, bytes: &[u8]) {
    sink.put(&(bytes.len() as u64).to_be_bytes());
    sink.put(bytes);
}

/// Base-105 digits of `bytes`, most significant first, with one zero digit per
/// leading zero byte. Returns the digits and their count.
fn base105_digits(bytes: &[u8; ACCOUNT_ID_LEN]) -> ([u8; MAX_ID_DIGITS], usize) {
    let zeros = bytes.iter().take_while(|byte| **byte == 0).count();
    // Horner conversion from big-endian 32-bit words into little-endian
    // groups of four base-105 digits. After each word the groups represent
    // exactly the consumed prefix. Each step computes (group * 2^32 + carry)
    // div/rem 105^4. Both group < 105^4 and carry < 2^32, so u64 suffices.
    const RADIX: u64 = (I105_BASE as u64).pow(4);
    let mut groups = [0_u32; MAX_ID_DIGITS / 4];
    let mut used = 0;
    let (head, words) = bytes.as_rchunks::<4>();
    let first = head.iter().fold(0_u32, |n, &byte| n << 8 | u32::from(byte));
    for word in std::iter::once(first).chain(words.iter().copied().map(u32::from_be_bytes)) {
        let mut carry = u64::from(word);
        for group in &mut groups[..used] {
            let value = (u64::from(*group) << 32) | carry;
            *group = (value % RADIX) as u32;
            carry = value / RADIX;
        }
        while carry != 0 {
            groups[used] = (carry % RADIX) as u32;
            used += 1;
            carry /= RADIX;
        }
    }

    // Pad internal groups to four digits, never the most significant one.
    // Leading zero bytes are a separate part of the spelling, including when
    // the entire number is zero. Fifty bytes need at most 60 digits.
    let mut digits = [0_u8; MAX_ID_DIGITS];
    let mut count = zeros;
    for (i, &group) in groups[..used].iter().rev().enumerate() {
        let mut group = group;
        let mut block = [0; 4];
        for slot in block.iter_mut().rev() {
            *slot = (group % I105_BASE) as u8;
            group /= I105_BASE;
        }
        let skip = if i == 0 {
            block.iter().take_while(|&&digit| digit == 0).count()
        } else {
            0
        };
        digits[count..count + 4 - skip].copy_from_slice(&block[skip..]);
        count += 4 - skip;
    }
    (digits, count)
}

/// Bytes of base-105 `digits` (each below 105), with one zero byte per leading
/// zero digit.
fn base105_to_bytes(digits: &[u8]) -> Result<Vec<u8>, AccountIdBytesError> {
    let zeros = digits.iter().take_while(|digit| **digit == 0).count();
    let significant = &digits[zeros..];
    // Little-endian 32-bit limbs; each digit adds at most 6.72 bits.
    let limb_count = significant.len() / 4 + 1;
    let limb_failure =
        || AccountIdBytesError::i105_allocation_failure(limb_count * size_of::<u32>());
    #[cfg(test)]
    if tests::record_conversion(digits.len()) {
        return Err(limb_failure());
    }
    let mut limbs: Vec<u32> = Vec::new();
    limbs
        .try_reserve_exact(limb_count)
        .map_err(|_| limb_failure())?;
    for &digit in significant {
        let mut carry = u64::from(digit);
        for limb in &mut limbs {
            let value = u64::from(*limb) * u64::from(I105_BASE) + carry;
            let [low @ .., _, _, _, _] = value.to_le_bytes();
            *limb = u32::from_le_bytes(low);
            carry = value >> 32;
        }
        if carry != 0 {
            // The carry out of a limb is below 106.
            let [low @ .., _, _, _, _] = carry.to_le_bytes();
            limbs.push(u32::from_le_bytes(low));
        }
    }
    let mut bytes = Vec::new();
    let capacity = zeros + core::mem::size_of_val(limbs.as_slice());
    bytes
        .try_reserve_exact(capacity)
        .map_err(|_| AccountIdBytesError::i105_allocation_failure(capacity))?;
    bytes.resize(zeros, 0);
    let mut leading = true;
    for limb in limbs.iter().rev() {
        for byte in limb.to_be_bytes() {
            if leading && byte == 0 {
                continue;
            }
            leading = false;
            bytes.push(byte);
        }
    }
    Ok(bytes)
}

/// The section 2.4 checks on an I105 payload that need no base conversion, in
/// order: the resource bound, the alphabet and the minimum length. Returns the
/// symbol count.
fn check_i105_payload(payload: &str) -> Result<usize, AccountIdBytesError> {
    let symbols = payload.chars().count();
    if symbols > MAX_I105_PAYLOAD_SYMBOLS {
        return Err(AccountIdBytesError::DecodeResourceLimit);
    }
    if let Some(symbol) = payload
        .chars()
        .find(|symbol| lookup_i105_digit(*symbol).is_none())
    {
        return Err(AccountIdBytesError::InvalidI105Char(symbol));
    }
    if symbols <= I105_CHECKSUM_LEN {
        return Err(AccountIdBytesError::I105TooShort);
    }
    Ok(symbols)
}

/// Decode an I105 payload (digits then checksum) into bytes whose checksum
/// matches. The parser has not run yet.
fn decode_i105_payload(payload: &str) -> Result<Vec<u8>, AccountIdBytesError> {
    let symbols = check_i105_payload(payload)?;
    let mut digits = Vec::new();
    digits
        .try_reserve_exact(symbols)
        .map_err(|_| AccountIdBytesError::i105_allocation_failure(symbols))?;
    digits.extend(payload.chars().filter_map(lookup_i105_digit));
    let (body, checksum) = digits.split_at(symbols - I105_CHECKSUM_LEN);
    let bytes = base105_to_bytes(body)?;
    if checksum != i105_checksum_digits(&bytes).as_slice() {
        return Err(AccountIdBytesError::ChecksumMismatch);
    }
    Ok(bytes)
}

/// Bound cumulative conversion scratch for a budgeted I105 or JSON parse.
///
/// For a payload of S symbols the digits cost S bytes. The u32 limbs cost
/// at most one byte per significant body digit plus four bytes of
/// rounding. The output adds the leading zero bytes to that bound. Both
/// fit within S because the body excludes the six checksum symbols.
/// UTF-8 length bounds S without another scan of the entire literal.
pub(super) fn i105_decode_scratch(literal: &str) -> Option<usize> {
    let mut symbols = literal.len();
    if let Some(rest) = literal.strip_prefix(NUMERIC_SENTINEL_PREFIX) {
        // Only one reading can be longer than a valid ID. All other
        // conversions fit the short bound, even for an ambiguous sentinel.
        let readings =
            (1..=MAX_NUMERIC_SENTINEL_DIGITS).filter_map(|digits| numeric_sentinel(rest, digits));
        for (_, payload) in readings.skip(1) {
            symbols = symbols.checked_add(payload.len().min(LONGEST_ID_PAYLOAD_SYMBOLS))?;
        }
    }
    symbols.checked_mul(3)
}

fn named_i105_payload(literal: &str) -> Option<(u16, &str)> {
    NAMED_CHAIN_DISCRIMINANTS
        .into_iter()
        .find_map(|discriminant| {
            let mut numeric = [0; 6];
            let sentinel = write_i105_sentinel(discriminant, &mut numeric);
            strip_ascii_prefix(literal, sentinel).map(|payload| (discriminant, payload))
        })
}

/// No conversion scratch is needed until a chain sentinel has been read.
pub(super) fn has_i105_sentinel(literal: &str) -> bool {
    named_i105_payload(literal).is_some()
        || literal
            .strip_prefix(NUMERIC_SENTINEL_PREFIX)
            .is_some_and(|rest| {
                (1..=MAX_NUMERIC_SENTINEL_DIGITS)
                    .any(|digits| numeric_sentinel(rest, digits).is_some())
            })
}

/// Section 2.4 decoding of an I105 literal. For a numeric sentinel, `expected`
/// selects the reading that is converted and reported first.
fn decode_i105(
    literal: &str,
    expected: Option<u16>,
) -> Result<(u16, AccountIdBytes), AccountIdBytesError> {
    if let Some((discriminant, payload)) = named_i105_payload(literal) {
        let bytes = decode_i105_payload(payload)?;
        return AccountIdBytes::parse(&bytes).map(|id| (discriminant, id));
    }
    let Some(rest) = literal.strip_prefix(NUMERIC_SENTINEL_PREFIX) else {
        return Err(AccountIdBytesError::MissingI105Sentinel);
    };
    decode_numeric_i105(rest, expected)
}

/// What one reading of a numeric-sentinel literal gives: its ID, or why none.
type NumericReading = Result<AccountIdBytes, ReadingFault>;

/// Why one reading of a numeric-sentinel literal gives no ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReadingFault {
    /// The payload decodes, and the parser refuses its bytes.
    Refused(AccountIdBytesError),
    /// The payload does not decode.
    Undecodable(AccountIdBytesError),
    /// A payload longer than any ID literal's that was not converted.
    Unread,
}

/// Read `rest`, the text after `n`, under each canonical sentinel of one to
/// five digits (shortest first, so longest payload first) and resolve the
/// readings.
///
/// The resource bound is checked on every reading before any conversion. Each
/// payload no longer than [`LONGEST_ID_PAYLOAD_SYMBOLS`] is converted. Of the
/// longer ones only one is: the reading under `expected` when there is one,
/// otherwise the first that passes the alphabet and length checks. A reading
/// over the bound, or an allocator refusal while converting one, ends the
/// parse before any later conversion. Only an allocation failure carries a
/// refused layout.
fn decode_numeric_i105(
    rest: &str,
    expected: Option<u16>,
) -> Result<(u16, AccountIdBytes), AccountIdBytesError> {
    let candidates: [Option<(u16, &str)>; MAX_NUMERIC_SENTINEL_DIGITS] =
        core::array::from_fn(|index| numeric_sentinel(rest, index + 1));
    let checks =
        candidates.map(|candidate| candidate.map(|(_, payload)| check_i105_payload(payload)));
    // SPEC: §13.4 DM57 converts the remaining readings after one meets the
    // resource bound.
    if !cfg!(all(test, sumeragi_model_mutation = "DM57"))
        && checks
            .iter()
            .flatten()
            .any(|check| *check == Err(AccountIdBytesError::DecodeResourceLimit))
    {
        return Err(AccountIdBytesError::DecodeResourceLimit);
    }
    let long = |index: usize| {
        checks[index]
            .is_some_and(|check| check.is_ok_and(|symbols| symbols > LONGEST_ID_PAYLOAD_SYMBOLS))
    };
    let preferred = (0..MAX_NUMERIC_SENTINEL_DIGITS).find(|index| {
        candidates[*index].is_some_and(|(discriminant, _)| Some(discriminant) == expected)
    });
    let converted_long = preferred
        .filter(|index| long(*index))
        .or_else(|| (0..MAX_NUMERIC_SENTINEL_DIGITS).find(|index| long(*index)));
    let mut readings: [Option<(u16, NumericReading)>; MAX_NUMERIC_SENTINEL_DIGITS] =
        [None; MAX_NUMERIC_SENTINEL_DIGITS];
    for (index, slot) in readings.iter_mut().enumerate() {
        let (Some((discriminant, payload)), Some(check)) = (candidates[index], checks[index])
        else {
            continue;
        };
        let reading = match check {
            Err(error) => Err(ReadingFault::Undecodable(error)),
            Ok(_) if long(index) && Some(index) != converted_long => Err(ReadingFault::Unread),
            Ok(_) => match decode_i105_payload(payload) {
                // An allocator refusal is terminal, as the bound is: no later
                // reading is converted, and no other reading's ID or error
                // replaces it. SPEC: §13.4 DM58 records it as an undecodable
                // reading instead.
                Err(error @ AccountIdBytesError::AllocationFailed { .. })
                    if !cfg!(all(test, sumeragi_model_mutation = "DM58")) =>
                {
                    return Err(error);
                }
                Err(error) => Err(ReadingFault::Undecodable(error)),
                Ok(bytes) => AccountIdBytes::parse(&bytes).map_err(ReadingFault::Refused),
            },
        };
        *slot = Some((discriminant, reading));
    }
    resolve_numeric_readings(&readings, expected)
}

/// The result of a numeric-sentinel literal's readings, shortest sentinel
/// first: its one ID; two IDs are ambiguous; otherwise the text error of the
/// reading under `expected`, the first parser error, the first text error.
fn resolve_numeric_readings(
    readings: &[Option<(u16, NumericReading)>],
    expected: Option<u16>,
) -> Result<(u16, AccountIdBytes), AccountIdBytesError> {
    let mut decoded = None;
    for (discriminant, reading) in readings.iter().flatten() {
        if let Ok(id) = reading
            && decoded.replace((*discriminant, *id)).is_some()
        {
            return Err(AccountIdBytesError::UnsupportedAddressFormat);
        }
    }
    if let Some(found) = decoded {
        return Ok(found);
    }
    let preferred = readings
        .iter()
        .flatten()
        .find(|(discriminant, _)| Some(*discriminant) == expected);
    if let Some((_, Err(ReadingFault::Undecodable(error)))) = preferred {
        return Err(*error);
    }
    let refused = readings
        .iter()
        .flatten()
        .find_map(|(_, reading)| match reading {
            Err(ReadingFault::Refused(error)) => Some(*error),
            _ => None,
        });
    let undecodable = readings
        .iter()
        .flatten()
        .find_map(|(_, reading)| match reading {
            Err(ReadingFault::Undecodable(error)) => Some(*error),
            _ => None,
        });
    Err(refused
        .or(undecodable)
        .unwrap_or(AccountIdBytesError::MissingI105Sentinel))
}

/// A canonical numeric sentinel of `digits` decimal digits at the start of
/// `rest` (the text after `n`), and the payload after it.
fn numeric_sentinel(rest: &str, digits: usize) -> Option<(u16, &str)> {
    let text = rest.get(..digits)?;
    if !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let discriminant: u16 = text.parse().ok()?;
    let mut numeric = [0; 6];
    let canonical = write_i105_sentinel(discriminant, &mut numeric);
    // A leading zero, or a named chain spelled as a number, is not canonical.
    if canonical.split_first() != Some((&b'n', text.as_bytes())) {
        return None;
    }
    Some((discriminant, rest.get(digits..)?))
}

fn strip_ascii_prefix<'a>(text: &'a str, prefix: &[u8]) -> Option<&'a str> {
    if text.as_bytes().starts_with(prefix) {
        text.get(prefix.len()..)
    } else {
        None
    }
}

const fn lower_hex_value(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        _ => None,
    }
}

/// The byte two lowercase hex digits spell.
fn hex_byte(pair: &[u8]) -> Result<u8, AccountIdBytesError> {
    match pair {
        [high, low] => match (lower_hex_value(*high), lower_hex_value(*low)) {
            (Some(high), Some(low)) => Ok((high << 4) | low),
            _ => Err(AccountIdBytesError::InvalidHexAddress),
        },
        _ => Err(AccountIdBytesError::InvalidHexAddress),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::protocol_domains::test_only;
    use core::cell::RefCell;

    std::thread_local! {
        /// Digit counts of this thread's base conversions, in order.
        pub(super) static CONVERSIONS: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
        /// The index, among this thread's conversions, whose allocation is refused.
        static REFUSED_CONVERSION: core::cell::Cell<Option<usize>> =
            const { core::cell::Cell::new(None) };
    }

    /// Record a conversion of `digits` digits; true when its allocation is to
    /// be refused.
    pub(super) fn record_conversion(digits: usize) -> bool {
        let index = CONVERSIONS.with_borrow_mut(|conversions| {
            conversions.push(digits);
            conversions.len() - 1
        });
        REFUSED_CONVERSION.get() == Some(index)
    }

    /// Run `decode` and return its result and the digit counts it converted.
    fn converting<T>(decode: impl FnOnce() -> T) -> (T, Vec<usize>) {
        CONVERSIONS.with_borrow_mut(Vec::clear);
        let result = decode();
        (result, CONVERSIONS.with_borrow_mut(core::mem::take))
    }

    const SORA: u16 = 0x02F1;
    const TEST: u16 = 0x0171;

    /// RFC 8032 section 7.1 TEST 1, TEST 2 and TEST 3 public keys.
    const RFC8032_TEST1: &str = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";
    const RFC8032_TEST2: &str = "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c";
    const RFC8032_TEST3: &str = "fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025";
    /// `fixtures/account/secp256k1_public_key.hex` (vector V2).
    const SECP256K1_KEY: &str =
        "0312273e8810581e58948d3fb8f9e8ad53aaa21492ebb8703915bbb565a21b7fcc";
    /// SEC1 point of the `multisig_wire_v1.json` sm2 case (vectors V9 and V10).
    const SM2_POINT: &str = "04c2d1279ab6af2c040abedfbc0f530b832fa842d201009fc6c433b4906165a4602bd48aaa19f7f2ca46a4eba367fded37d5db06f15300346eb1c6b1dd2877f9b0";

    const V1_ID: &str = "0401e8e885793cf8f8c9b48b2c06414ccadc8ca9490abe2fad797c796e0104e177536156d6a62d923013882c2307bc486e10";

    fn bytes(text: &str) -> Vec<u8> {
        hex::decode(text).expect("test hex")
    }

    fn id(text: &str) -> AccountIdBytes {
        AccountIdBytes::parse(&bytes(text)).expect("test ID parses")
    }

    fn parse_error(text: &str) -> AccountIdBytesError {
        AccountIdBytes::parse(&bytes(text)).expect_err("test ID is refused")
    }

    #[test]
    fn class_headers_are_fixed() {
        let headers = AccountClass::ALL.map(AccountClass::header);
        assert_eq!(headers, [0x04, 0x0C, 0x14]);
        for class in AccountClass::ALL {
            assert_eq!(AccountClass::from_bits(class.bits()), Some(class));
        }
    }

    #[test]
    fn check_value_pins_the_parameter_block() {
        assert_eq!(
            hex::encode(commitment_digest(b"abc")),
            "94288dad9e877de98eb3311679e8c0bdb01ad58327c85972194263470731b4f997b5b20818ab26a410564a1fbfc189c4"
        );
    }

    #[test]
    fn single_key_vector_v1() {
        let key = bytes(RFC8032_TEST1);
        assert_eq!(
            hex::encode(single_key_preimage(Algorithm::Ed25519, &key).unwrap()),
            format!("04000120{RFC8032_TEST1}")
        );
        let account = AccountIdBytes::single_key(Algorithm::Ed25519, &key).unwrap();
        assert_eq!(account, id(V1_ID));
        assert_eq!(account.class(), AccountClass::SingleKey);
        assert_eq!(account.curve_id(), Some(0x01));
        assert_eq!(account.single_key_algorithm(), Ok(Algorithm::Ed25519));
        assert_eq!(&account.as_bytes()[2..], account.digest().as_slice());

        let sora = account.to_i105(SORA);
        assert_eq!(
            sora,
            "soraQｺK1ｽevヰhﾄヰKｱCﾀpFﾊsｾW3mヱSPJﾚqｦﾖｾB2ﾉｿWeﾔﾊhpﾒfQqﾓｷScｺｽｶdﾜﾖｽﾇﾂYQFBX1"
        );
        assert_eq!(sora.chars().count(), 69);
        assert_eq!(account.to_i105(TEST), format!("test{}", &sora[4..]));
        assert_eq!(AccountIdBytes::from_i105(&sora), Ok((SORA, account)));
        assert_eq!(
            AccountIdBytes::from_i105_for_discriminant(&account.to_i105(TEST), TEST),
            Ok(account)
        );
    }

    #[test]
    fn secp256k1_vector_v2_is_not_its_wire_tag_twin_n14() {
        let account =
            AccountIdBytes::single_key(Algorithm::Secp256k1, &bytes(SECP256K1_KEY)).unwrap();
        assert_eq!(
            account,
            id(
                "0404f518be6bbb69a8173171d36cff3b973785a39493868465ea03853a92cc25f79e05fcef4484e50d9dbff09b1004517b11"
            )
        );
        // N14: the same key hashed under curve 0x01, secp256k1's wire tag.
        let twin = id(
            "0401cd62a52feae5f8ae1fb3593d060882aa46ed9b8ca05df5558c599235027bbeded067b99626a799f8a88d4969fb98a881",
        );
        assert_eq!(twin.single_key_algorithm(), Ok(Algorithm::Ed25519));
        assert_ne!(twin, account);
    }

    fn v5_members(keys: &[Vec<u8>; 3]) -> [CommitmentMember<'_>; 3] {
        keys.each_ref()
            .map(|key| CommitmentMember::new(Algorithm::Ed25519, key, 1))
    }

    #[test]
    fn multisig_vector_v5() {
        let keys = [
            bytes(RFC8032_TEST2),
            bytes(RFC8032_TEST1),
            bytes(RFC8032_TEST3),
        ];
        let members = v5_members(&keys);
        assert_eq!(
            hex::encode(multisig_preimage(1, 2, &members).unwrap()),
            format!(
                "0c0101000200030100010020{RFC8032_TEST2}0100010020{RFC8032_TEST1}0100010020{RFC8032_TEST3}"
            )
        );
        let account = AccountIdBytes::multisig(1, 2, &members).unwrap();
        assert_eq!(
            account,
            id(
                "0c00b291ae61e5412a137f0f10381d4fb2e2c7c42357d7148425d204c390042ce0d4d67682b13a50d03649f1ff5a86b7cc92"
            )
        );
        assert_eq!(account.class(), AccountClass::Multisig);
        assert_eq!(account.curve_id(), None);
        assert_eq!(
            account.single_key_algorithm(),
            Err(AccountAlgorithmError::NotSingleKey)
        );
        let sora = account.to_i105(SORA);
        assert_eq!(
            sora,
            "soraｶqQｺmJﾊVｼｸﾒxPwﾎmceｴｼ43ｹ1gWﾚdﾄXｦjｾizﾚﾉ2jﾀMzNFPﾓﾂBﾆkｶTXUseAUヱ694ABA"
        );
        assert_eq!(sora.chars().count(), 69);
        assert_eq!(AccountIdBytes::from_i105(&sora), Ok((SORA, account)));
    }

    #[test]
    fn multisig_shape_rules() {
        let keys = [
            bytes(RFC8032_TEST2),
            bytes(RFC8032_TEST1),
            bytes(RFC8032_TEST3),
        ];
        let members = v5_members(&keys);
        let swapped = [members[1], members[0], members[2]];
        let repeated = [members[0], members[0], members[2]];
        let mut weightless = members;
        weightless[1].weight = 0;
        let cases: [(u8, u16, &[CommitmentMember<'_>], CommitmentInputError); 7] = [
            (
                2,
                2,
                &members,
                CommitmentInputError::UnsupportedPolicyVersion(2),
            ),
            (1, 1, &[], CommitmentInputError::MemberCount),
            (
                1,
                2,
                &swapped,
                CommitmentInputError::NonCanonicalMemberOrder,
            ),
            (
                1,
                2,
                &repeated,
                CommitmentInputError::NonCanonicalMemberOrder,
            ),
            (1, 2, &weightless, CommitmentInputError::ZeroWeight),
            (1, 0, &members, CommitmentInputError::ZeroThreshold),
            (
                1,
                4,
                &members,
                CommitmentInputError::ThresholdAboveTotalWeight,
            ),
        ];
        for (version, threshold, members, expected) in cases {
            assert_eq!(
                AccountIdBytes::multisig(version, threshold, members),
                Err(expected)
            );
            assert_eq!(
                multisig_preimage(version, threshold, members),
                Err(expected)
            );
        }
    }

    #[test]
    fn multisig_member_count_and_key_length_bounds() {
        // 65,536 members are refused by the count before any member is read.
        // 65,535 members pass the count, and their canonical length (even with
        // two-byte keys) is then refused by the policy bound (open item 45).
        let keys: Vec<[u8; 2]> = (0..=u16::MAX).map(u16::to_be_bytes).collect();
        let members: Vec<CommitmentMember<'_>> = keys
            .iter()
            .map(|key| CommitmentMember::new(Algorithm::Ed25519, key, 1))
            .collect();
        assert_eq!(
            AccountIdBytes::multisig(1, 1, &members[..usize::from(u16::MAX)]),
            Err(CommitmentInputError::PolicyTooLarge)
        );
        assert_eq!(
            AccountIdBytes::multisig(1, 1, &members),
            Err(CommitmentInputError::MemberCount)
        );
        assert_eq!(
            multisig_preimage(1, 1, &members),
            Err(CommitmentInputError::MemberCount)
        );
        // A member key fits a 16-bit length.
        let longest = vec![7_u8; usize::from(u16::MAX)];
        let over_long = vec![7_u8; usize::from(u16::MAX) + 1];
        assert!(
            AccountIdBytes::multisig(1, 1, &[CommitmentMember::new(Algorithm::Sm2, &longest, 1)])
                .is_ok()
        );
        let refused = [CommitmentMember::new(Algorithm::Sm2, &over_long, 1)];
        assert_eq!(
            AccountIdBytes::multisig(1, 1, &refused),
            Err(CommitmentInputError::KeyTooLong)
        );
        assert_eq!(
            multisig_preimage(1, 1, &refused),
            Err(CommitmentInputError::KeyTooLong)
        );
    }

    #[test]
    fn multisig_order_is_by_algorithm_name_not_wire_tag() {
        // secp256k1 has wire tag 1 and ML-DSA-65 tag 4, but "ml-dsa" sorts
        // before "secp256k1"; "ml-dsa" also sorts before "ml-dsa-87".
        let key = [7_u8; 4];
        let ml_dsa = CommitmentMember::new(Algorithm::MlDsa, &key, 1);
        let ml_dsa_87 = CommitmentMember::new(Algorithm::MlDsa87, &key, 1);
        let secp256k1 = CommitmentMember::new(Algorithm::Secp256k1, &key, 1);
        assert!(AccountIdBytes::multisig(1, 1, &[ml_dsa, ml_dsa_87, secp256k1]).is_ok());
        assert_eq!(
            AccountIdBytes::multisig(1, 1, &[secp256k1, ml_dsa]),
            Err(CommitmentInputError::NonCanonicalMemberOrder)
        );
        assert_eq!(
            AccountIdBytes::multisig(1, 1, &[ml_dsa_87, ml_dsa]),
            Err(CommitmentInputError::NonCanonicalMemberOrder)
        );
    }

    #[test]
    fn protocol_vector_v7() {
        let fields: [&[u8]; 2] = [b"alpha", b"beta"];
        assert_eq!(
            hex::encode(protocol_preimage(test_only::PROTOCOL_ACCOUNT, &fields)),
            "14000000000000001e69726f68613a746573743a70726f746f636f6c2d6163636f756e743a763100000000000000020000000000000005616c706861000000000000000462657461"
        );
        let account = AccountIdBytes::protocol(test_only::PROTOCOL_ACCOUNT, &fields);
        assert_eq!(
            account,
            id(
                "1400c43571be6a78de4d2fc273cc6718008f0d8d55896059944e7ee646c33ac42f2b05d98e4091debef1a984af56fb1dfed3"
            )
        );
        assert_eq!(account.class(), AccountClass::Protocol);
        let sora = account.to_i105(SORA);
        assert_eq!(
            sora,
            "sora2FAkNjｱｱﾏaﾒ1mA5ﾉﾁヰ4eGﾊwpﾚﾊEuﾉｼｷcﾉCkﾃｿﾈﾌvvRﾇtﾈﾐfﾐヱ3ﾛTS3ﾆｵV1ヰﾎHWDX8Q"
        );
        assert_eq!(sora.chars().count(), 70);
        assert_eq!(AccountIdBytes::from_i105(&sora), Ok((SORA, account)));
        // Field framing: moving a byte across a field boundary changes the ID.
        let shifted: [&[u8]; 2] = [b"alph", b"abeta"];
        assert_ne!(
            AccountIdBytes::protocol(test_only::PROTOCOL_ACCOUNT, &shifted),
            account
        );
    }

    #[test]
    fn sm2_keys_switch_to_the_long_form_above_255_bytes() {
        let point = bytes(SM2_POINT);
        let sm2_key = |distid_len: u16| {
            let mut key = distid_len.to_be_bytes().to_vec();
            key.extend(std::iter::repeat_n(b'a', usize::from(distid_len)));
            key.extend_from_slice(&point);
            key
        };
        let short = sm2_key(188);
        assert_eq!(short.len(), 255);
        let preimage = single_key_preimage(Algorithm::Sm2, &short).unwrap();
        assert_eq!(preimage[..4], [0x04, 0x00, 0x0F, 0xFF]);
        assert_eq!(
            AccountIdBytes::single_key(Algorithm::Sm2, &short).unwrap(),
            id(
                "040fdeaa3cac66b2495ea19cd8398dabdc37d26df417435bcad8b573f29d1bdc4a6cb2d4f469ec80ba25304e6cb0056db2ec"
            )
        );
        let long = sm2_key(189);
        assert_eq!(long.len(), 256);
        let preimage = single_key_preimage(Algorithm::Sm2, &long).unwrap();
        assert_eq!(preimage[..5], [0x04, 0x02, 0x0F, 0x01, 0x00]);
        assert_eq!(
            AccountIdBytes::single_key(Algorithm::Sm2, &long).unwrap(),
            id(
                "040f3e2e63b1c0f3c702031bf58dd58381fa37f9ddeb310b0c3ced1df3135ef9eb4d3f94740d71174f7983f3e47f9460d80e"
            )
        );
        assert_eq!(
            AccountIdBytes::single_key(Algorithm::Sm2, &[0; 65_536]),
            Err(CommitmentInputError::KeyTooLong)
        );
    }

    #[test]
    fn parser_negative_vectors() {
        let v1 = bytes(V1_ID);
        let with = |header: u8, curve: u8| {
            let mut changed = v1.clone();
            changed[0] = header;
            changed[1] = curve;
            changed
        };
        let mut appended = v1.clone();
        appended.push(0x00);
        let cases: [(Vec<u8>, AccountIdBytesError); 10] = [
            (Vec::new(), AccountIdBytesError::InvalidLength),
            (v1[..49].to_vec(), AccountIdBytesError::InvalidLength),
            (appended, AccountIdBytesError::InvalidLength),
            (
                with(0x05, 0x01),
                AccountIdBytesError::UnexpectedExtensionFlag,
            ),
            (with(0x06, 0x01), AccountIdBytesError::InvalidNormVersion(3)),
            (
                with(0x24, 0x01),
                AccountIdBytesError::InvalidHeaderVersion(1),
            ),
            (
                with(0x1C, 0x01),
                AccountIdBytesError::UnknownAddressClass(3),
            ),
            (
                with(0x04, 0x00),
                AccountIdBytesError::InvalidCurveByte(0x00),
            ),
            (
                with(0x0C, 0x01),
                AccountIdBytesError::InvalidCurveByte(0x01),
            ),
            (
                with(0x14, 0x01),
                AccountIdBytesError::InvalidCurveByte(0x01),
            ),
        ];
        for (input, expected) in cases {
            assert_eq!(AccountIdBytes::parse(&input), Err(expected));
        }
        // N12: V1's key hashed under curve 0x00, Ed25519's wire tag.
        assert_eq!(
            parse_error(
                "0400eca3f275e92bb703ef0df290e5929a40743d5f5baa5467cb5e402076787c0ce9146f85a1f32b04c948998187737a2d78"
            ),
            AccountIdBytesError::InvalidCurveByte(0x00)
        );
        // A header fault is reported before the length.
        assert_eq!(
            AccountIdBytes::parse(&[0x1C]),
            Err(AccountIdBytesError::UnknownAddressClass(3))
        );
    }

    #[test]
    fn parser_reads_no_algorithm_registry_n10() {
        // The assigned curves of `specs/account_id_commitment.md` section 10
        // (the fixture's `algorithms` table).
        const ASSIGNED: [(u8, Algorithm); 13] = [
            (0x01, Algorithm::Ed25519),
            (0x02, Algorithm::MlDsa),
            (0x03, Algorithm::BlsNormal),
            (0x04, Algorithm::Secp256k1),
            (0x05, Algorithm::BlsSmall),
            (0x0A, Algorithm::Gost3410_2012_256ParamSetA),
            (0x0B, Algorithm::Gost3410_2012_256ParamSetB),
            (0x0C, Algorithm::Gost3410_2012_256ParamSetC),
            (0x0D, Algorithm::Gost3410_2012_512ParamSetA),
            (0x0E, Algorithm::Gost3410_2012_512ParamSetB),
            (0x0F, Algorithm::Sm2),
            (0x10, Algorithm::MlDsa87),
            (0x11, Algorithm::AigisSig2Sm3),
        ];
        let mut changed = bytes(V1_ID);
        for curve in 1..=u8::MAX {
            changed[1] = curve;
            let account = AccountIdBytes::parse(&changed).expect("any non-zero curve parses");
            assert_eq!(account.curve_id(), Some(curve));
            let expected = ASSIGNED
                .iter()
                .find(|(assigned, _)| *assigned == curve)
                .map(|(_, algorithm)| *algorithm)
                .ok_or(AccountAlgorithmError::UnassignedCurve(curve));
            assert_eq!(
                account.single_key_algorithm(),
                expected,
                "curve {curve:#04x}"
            );
        }
        changed[1] = 0x06;
        assert_eq!(
            AccountIdBytes::parse(&changed)
                .unwrap()
                .single_key_algorithm(),
            Err(AccountAlgorithmError::UnassignedCurve(0x06))
        );
    }

    #[test]
    fn text_negative_vectors_n7_and_n11() {
        // N7: V1's key in the retired embedded-controller layout (header 0x02).
        let retired = "sorauﾛ1PｺfMﾇﾘｾﾄoﾂﾊﾔH7ZdﾘhﾚmAｸdnｳu1ｱﾄ1ｺﾋuSﾑﾀﾇﾐuHEB5DP";
        let error = AccountIdBytes::from_i105_for_discriminant(retired, SORA).unwrap_err();
        assert_eq!(error, AccountIdBytesError::InvalidNormVersion(1));
        assert_eq!(error.code(), "ERR_INVALID_NORM_VERSION");
        // N11: V1 with the plain Bech32 checksum.
        let bech32 = "soraQｺK1ｽevヰhﾄヰKｱCﾀpFﾊsｾW3mヱSPJﾚqｦﾖｾB2ﾉｿWeﾔﾊhpﾒfQqﾓｷScｺｽｶdﾜﾖｽﾇﾂBCX7U3";
        let error = AccountIdBytes::from_i105_for_discriminant(bech32, SORA).unwrap_err();
        assert_eq!(error, AccountIdBytesError::ChecksumMismatch);
        assert_eq!(error.code(), "ERR_CHECKSUM_MISMATCH");
    }

    #[test]
    fn json_scratch_bounds_named_and_ambiguous_numeric_readings() {
        let named = format!("sora{}", "2".repeat(66));
        assert_eq!(i105_decode_scratch(&named), Some(3 * named.len()));
        let short = "n123ABCXYZABC";
        assert_eq!(
            i105_decode_scratch(short),
            Some(3 * (short.len() + "3ABCXYZABC".len() + "ABCXYZABC".len()))
        );
        let long = format!("n65535{}", "Z".repeat(500));
        assert_eq!(
            i105_decode_scratch(&long),
            Some(3 * (long.len() + 4 * LONGEST_ID_PAYLOAD_SYMBOLS))
        );
    }

    #[test]
    fn sentinels() {
        let account = id(V1_ID);
        let sora = account.to_i105(SORA);
        assert_eq!(
            AccountIdBytes::from_i105_for_discriminant(&sora, TEST),
            Err(AccountIdBytesError::UnexpectedNetworkPrefix {
                expected: TEST,
                found: SORA
            })
        );
        assert!(account.to_i105(0).starts_with("devQ"));
        assert_eq!(
            AccountIdBytes::from_i105(&account.to_i105(0)),
            Ok((0, account))
        );
        for discriminant in [42, 421, 7, 65_535] {
            for account in [
                id(V1_ID),
                AccountIdBytes::protocol(test_only::PROTOCOL_ACCOUNT, &[]),
            ] {
                let literal = account.to_i105(discriminant);
                assert!(literal.starts_with(&format!("n{discriminant}")));
                assert_eq!(
                    AccountIdBytes::from_i105(&literal),
                    Ok((discriminant, account))
                );
                assert_eq!(
                    AccountIdBytes::from_i105_for_discriminant(&literal, discriminant),
                    Ok(account)
                );
            }
        }
        assert_eq!(
            AccountIdBytes::from_i105_for_discriminant(&account.to_i105(421), 42),
            Err(AccountIdBytesError::UnexpectedNetworkPrefix {
                expected: 42,
                found: 421
            })
        );
        assert_eq!(
            AccountIdBytes::from_i105(&sora[4..]),
            Err(AccountIdBytesError::MissingI105Sentinel)
        );
        assert_eq!(
            AccountIdBytes::from_i105("sora"),
            Err(AccountIdBytesError::I105TooShort)
        );
        // A numeric spelling with a leading zero is no sentinel here: this
        // decoder reports the missing sentinel, which `AccountId::parse_encoded`
        // reports as `InvalidFormat`.
        assert_eq!(
            AccountIdBytes::from_i105(&sora.replacen("sora", "n0753", 1)),
            Err(AccountIdBytesError::MissingI105Sentinel)
        );
        let mut invalid: Vec<char> = sora.chars().collect();
        let last = invalid.len() - 1;
        invalid[last] = '0';
        assert_eq!(
            AccountIdBytes::from_i105(&invalid.into_iter().collect::<String>()),
            Err(AccountIdBytesError::InvalidI105Char('0'))
        );
        let oversized = format!("sora{}", "2".repeat(MAX_I105_PAYLOAD_SYMBOLS + 1));
        assert_eq!(
            AccountIdBytes::from_i105(&oversized),
            Err(AccountIdBytesError::DecodeResourceLimit)
        );
    }

    #[test]
    fn i105_resource_bound_is_inclusive() {
        let at_bound = format!("sora{}", "2".repeat(MAX_I105_PAYLOAD_SYMBOLS));
        let (result, conversions) = converting(|| AccountIdBytes::from_i105(&at_bound));
        assert_eq!(result, Err(AccountIdBytesError::ChecksumMismatch));
        assert_eq!(conversions, [MAX_I105_PAYLOAD_SYMBOLS - I105_CHECKSUM_LEN]);
        let over = format!("sora{}", "2".repeat(MAX_I105_PAYLOAD_SYMBOLS + 1));
        let (result, conversions) = converting(|| AccountIdBytes::from_i105(&over));
        assert_eq!(result, Err(AccountIdBytesError::DecodeResourceLimit));
        assert!(conversions.is_empty());
    }

    #[test]
    fn numeric_sentinels_meet_the_resource_bound_before_any_conversion() {
        // In `n42…` the reading `n4` has the longest payload, one symbol more
        // than the reading `n42`; `n422`, `n4222` and `n42222` follow.
        let over = format!("n42{}", "2".repeat(MAX_I105_PAYLOAD_SYMBOLS));
        let (result, conversions) =
            converting(|| AccountIdBytes::from_i105_for_discriminant(&over, 42));
        assert_eq!(result, Err(AccountIdBytesError::DecodeResourceLimit));
        assert!(conversions.is_empty());

        // At the bound every reading is long, and exactly one is converted.
        let at_bound = format!("n42{}", "2".repeat(MAX_I105_PAYLOAD_SYMBOLS - 1));
        let (result, conversions) = converting(|| AccountIdBytes::from_i105(&at_bound));
        assert_eq!(result, Err(AccountIdBytesError::ChecksumMismatch));
        assert_eq!(conversions, [MAX_I105_PAYLOAD_SYMBOLS - I105_CHECKSUM_LEN]);
        let (result, conversions) =
            converting(|| AccountIdBytes::from_i105_for_discriminant(&at_bound, 42));
        assert_eq!(result, Err(AccountIdBytesError::ChecksumMismatch));
        assert_eq!(
            conversions,
            [MAX_I105_PAYLOAD_SYMBOLS - 1 - I105_CHECKSUM_LEN]
        );
    }

    #[test]
    fn i105_allocation_failure_preserves_the_refused_layout_and_exact_retry() {
        use crate::account::address::{AccountAddress, AccountAddressError};
        use norito::core::DecodeResourceError;

        let original = id(V1_ID);
        let literal = original.to_i105(SORA);
        let read = || AccountAddress::from_i105_for_discriminant(&literal, Some(SORA));
        assert_eq!(read().unwrap().id_bytes(), &original);
        REFUSED_CONVERSION.set(Some(0));
        let (result, conversions) = converting(read);
        REFUSED_CONVERSION.set(None);
        // Vector 1 has 59 digits without leading zeros and needs 15 u32 limbs.
        assert_eq!(conversions, [59]);
        let error = result.unwrap_err();
        assert_eq!(error.code_str(), "ERR_DECODE_RESOURCE_LIMIT");
        assert!(
            matches!(
                error,
                AccountAddressError::DecodeResource(DecodeResourceError::AllocationFailed {
                    bytes: 60
                })
            ),
            "I105 allocation failure must preserve the original limb layout"
        );
        assert_eq!(read().unwrap().id_bytes(), &original);
        let over = format!("sora{}", "2".repeat(MAX_I105_PAYLOAD_SYMBOLS + 1));
        assert!(matches!(
            AccountAddress::from_i105_for_discriminant(&over, Some(SORA)),
            Err(AccountAddressError::DecodeResourceLimit)
        ));
    }

    #[test]
    fn numeric_conversion_refusal_ends_the_parse_before_a_later_reading() {
        let single = id(V1_ID);
        // `n4` reads one symbol more than `n42` and converts first.
        let literal = single.to_i105(42);
        let (result, conversions) = converting(|| AccountIdBytes::from_i105(&literal));
        assert_eq!(result, Ok((42, single)));
        assert!(conversions.len() >= 2, "{conversions:?}");
        for expected in [None, Some(4), Some(42)] {
            REFUSED_CONVERSION.set(Some(0));
            let (result, conversions) = converting(|| match expected {
                Some(expected) => AccountIdBytes::from_i105_for_discriminant(&literal, expected)
                    .map(|id| (expected, id)),
                None => AccountIdBytes::from_i105(&literal),
            });
            REFUSED_CONVERSION.set(None);
            // The allocator's refusal of one reading decides the parse: no
            // later reading is converted, and its ID is not returned.
            assert!(matches!(
                result,
                Err(AccountIdBytesError::AllocationFailed { .. })
            ));
            assert_eq!(conversions.len(), 1);
            assert_eq!(AccountIdBytes::from_i105(&literal), Ok((42, single)));
        }
    }

    #[test]
    fn numeric_readings_convert_every_short_payload_and_one_long_one() {
        // `n123A…`: the readings `n1`, `n12` and `n123` have payloads of 68,
        // 67 and 66 symbols; 66 is the longest ID literal payload.
        let literal = format!("n123A{}", "2".repeat(LONGEST_ID_PAYLOAD_SYMBOLS - 1));
        let (result, conversions) = converting(|| AccountIdBytes::from_i105(&literal));
        assert!(result.is_err());
        assert_eq!(
            conversions,
            [68 - I105_CHECKSUM_LEN, 66 - I105_CHECKSUM_LEN]
        );
        let (result, conversions) =
            converting(|| AccountIdBytes::from_i105_for_discriminant(&literal, 12));
        assert!(result.is_err());
        assert_eq!(
            conversions,
            [67 - I105_CHECKSUM_LEN, 66 - I105_CHECKSUM_LEN]
        );
    }

    #[test]
    fn numeric_retired_literal_reports_its_normalization_version() {
        // N7 under the sentinel `n123`: the readings `n1` and `n12` fail their
        // checksum, and `n123` decodes to the retired header byte.
        let retired = "sorauﾛ1PｺfMﾇﾘｾﾄoﾂﾊﾔH7ZdﾘhﾚmAｸdnｳu1ｱﾄ1ｺﾋuSﾑﾀﾇﾐuHEB5DP";
        let respelled = retired.replacen("sora", "n123", 1);
        assert_eq!(
            AccountIdBytes::from_i105(&respelled),
            Err(AccountIdBytesError::InvalidNormVersion(1))
        );
        assert_eq!(
            AccountIdBytes::from_i105_for_discriminant(&respelled, 123),
            Err(AccountIdBytesError::InvalidNormVersion(1))
        );
        assert_eq!(
            AccountIdBytes::from_i105_for_discriminant(&respelled, 1),
            Err(AccountIdBytesError::ChecksumMismatch)
        );
        // `n753` spells the named chain `sora` as a number, so it is no
        // reading: only `n7` and `n75` are, and both fail their checksum.
        let named = retired.replacen("sora", "n753", 1);
        assert_eq!(
            AccountIdBytes::from_i105(&named),
            Err(AccountIdBytesError::ChecksumMismatch)
        );
    }

    #[test]
    fn two_ids_under_two_sentinels_are_ambiguous() {
        let single = id(V1_ID);
        let protocol = AccountIdBytes::protocol(test_only::PROTOCOL_ACCOUNT, &[]);
        let both = [
            Some((4, Ok(protocol))),
            Some((42, Ok(single))),
            None,
            None,
            None,
        ];
        for expected in [None, Some(4), Some(42)] {
            assert_eq!(
                resolve_numeric_readings(&both, expected),
                Err(AccountIdBytesError::UnsupportedAddressFormat)
            );
        }
        let one = [
            Some((
                4,
                Err(ReadingFault::Undecodable(
                    AccountIdBytesError::ChecksumMismatch,
                )),
            )),
            Some((42, Ok(single))),
            None,
            None,
            None,
        ];
        assert_eq!(resolve_numeric_readings(&one, Some(4)), Ok((42, single)));
    }

    #[test]
    fn numeric_errors_prefer_the_expected_reading_then_parser_errors() {
        let readings = [
            Some((
                4,
                Err(ReadingFault::Undecodable(
                    AccountIdBytesError::ChecksumMismatch,
                )),
            )),
            Some((
                42,
                Err(ReadingFault::Refused(
                    AccountIdBytesError::InvalidNormVersion(1),
                )),
            )),
            Some((422, Err(ReadingFault::Unread))),
            Some((
                4222,
                Err(ReadingFault::Undecodable(
                    AccountIdBytesError::InvalidI105Char('0'),
                )),
            )),
            None,
        ];
        let refused = Err(AccountIdBytesError::InvalidNormVersion(1));
        assert_eq!(resolve_numeric_readings(&readings, None), refused);
        assert_eq!(resolve_numeric_readings(&readings, Some(42)), refused);
        assert_eq!(resolve_numeric_readings(&readings, Some(422)), refused);
        assert_eq!(
            resolve_numeric_readings(&readings, Some(4222)),
            Err(AccountIdBytesError::InvalidI105Char('0'))
        );
        let undecodable = [readings[0], readings[3], None, None, None];
        assert_eq!(
            resolve_numeric_readings(&undecodable, None),
            Err(AccountIdBytesError::ChecksumMismatch)
        );
        assert_eq!(
            resolve_numeric_readings(&[None; MAX_NUMERIC_SENTINEL_DIGITS], None),
            Err(AccountIdBytesError::MissingI105Sentinel)
        );
    }

    #[test]
    fn no_literal_reads_as_an_id_under_two_sentinels() {
        // Two readings of one literal differ by one sentinel digit, so their
        // payloads differ by one symbol, and ID payloads have 65 or 66 symbols
        // (section 2.4). The 66-symbol reading must be a protocol ID, whose
        // first digit is 1; the 65-symbol reading is its other 59 digits, the
        // protocol ID less 105^59. Over the lowest and the highest protocol ID,
        // and so over every one between, that number has the header byte 0x02
        // or 0x03, which no class has.
        for digest in [0x00, 0xff] {
            let mut protocol = [digest; ACCOUNT_ID_LEN];
            protocol[..2].copy_from_slice(&[AccountClass::Protocol.header(), 0x00]);
            let (digits, count) = base105_digits(&protocol);
            assert_eq!(count, LONGEST_ID_PAYLOAD_SYMBOLS - I105_CHECKSUM_LEN);
            assert_eq!(digits[0], 1);
            let rest = base105_to_bytes(&digits[1..count]).unwrap();
            assert_eq!(rest.len(), ACCOUNT_ID_LEN);
            assert!(matches!(rest[0], 0x02 | 0x03), "header {:#04x}", rest[0]);
            assert!(AccountIdBytes::parse(&rest).is_err());
        }
    }

    #[test]
    fn grouped_i105_digits_preserve_radix_boundaries_and_all_zero_prefixes() {
        fn check(bytes: [u8; ACCOUNT_ID_LEN]) {
            let (digits, count) = base105_digits(&bytes);
            assert!(count <= 60);
            assert!(
                digits[..count]
                    .iter()
                    .all(|&digit| u32::from(digit) < I105_BASE)
            );
            assert_eq!(base105_to_bytes(&digits[..count]).unwrap(), bytes);
        }
        // Every transition in significant length, including zero-filled
        // internal groups and carries through several 32-bit words.
        for power in 0..60 {
            let mut digits = [0_u8; 60];
            digits[0] = 1;
            let bytes = base105_to_bytes(&digits[..=power]).unwrap();
            let mut input = [0_u8; ACCOUNT_ID_LEN];
            input[ACCOUNT_ID_LEN - bytes.len()..].copy_from_slice(&bytes);
            check(input);
            if power > 0 {
                digits[..power].fill((I105_BASE - 1) as u8);
                let bytes = base105_to_bytes(&digits[..power]).unwrap();
                let mut below = [0_u8; ACCOUNT_ID_LEN];
                below[ACCOUNT_ID_LEN - bytes.len()..].copy_from_slice(&bytes);
                check(below);
            }
        }
        for start in 0..=ACCOUNT_ID_LEN {
            let mut input = [0_u8; ACCOUNT_ID_LEN];
            input[start..].fill(0xff);
            check(input);
            for (i, byte) in input[start..].iter_mut().enumerate() {
                *byte = (i as u8).wrapping_mul(113).wrapping_add(71);
            }
            check(input);
        }
    }

    #[test]
    fn base105_round_trips_leading_zero_bytes() {
        let mut number = [0xff_u8; ACCOUNT_ID_LEN];
        number[..3].fill(0);
        let (digits, count) = base105_digits(&number);
        assert_eq!(digits[..3], [0, 0, 0]);
        assert_eq!(base105_to_bytes(&digits[..count]).unwrap(), number);
        let zero = [0_u8; ACCOUNT_ID_LEN];
        let (digits, count) = base105_digits(&zero);
        assert_eq!(count, ACCOUNT_ID_LEN);
        assert_eq!(base105_to_bytes(&digits[..count]).unwrap(), zero);
    }

    #[test]
    fn canonical_hex_is_strict() {
        let account = id(V1_ID);
        let text = account.to_canonical_hex();
        assert_eq!(text, format!("0x{V1_ID}"));
        assert_eq!(text.len(), 102);
        assert_eq!(AccountIdBytes::from_canonical_hex(&text), Ok(account));
        for refused in [
            V1_ID.to_owned(),
            text.to_uppercase().replacen("0X", "0x", 1),
            format!("{text}0"),
            format!("0x{}g", &V1_ID[..99]),
        ] {
            assert_eq!(
                AccountIdBytes::from_canonical_hex(&refused),
                Err(AccountIdBytesError::InvalidHexAddress)
            );
        }
        assert_eq!(
            AccountIdBytes::from_canonical_hex("0x"),
            Err(AccountIdBytesError::InvalidLength)
        );
        assert_eq!(
            AccountIdBytes::from_canonical_hex(&format!("0x{V1_ID}00")),
            Err(AccountIdBytesError::InvalidLength)
        );
        // The spelling is checked before the parser, so a bad digit past the
        // 100th is still a spelling fault.
        assert_eq!(
            AccountIdBytes::from_canonical_hex(&format!("0x1c{}g0", "00".repeat(60))),
            Err(AccountIdBytesError::InvalidHexAddress)
        );
    }

    #[test]
    fn canonical_hex_reports_the_header_before_the_length() {
        // Any digit count other than 100 gives the parser's error for that
        // many bytes, header first, as `parse` does.
        let cases = [
            (
                "0x1c".to_owned(),
                AccountIdBytesError::UnknownAddressClass(3),
            ),
            (
                "0x05".to_owned(),
                AccountIdBytesError::UnexpectedExtensionFlag,
            ),
            ("0x04".to_owned(), AccountIdBytesError::InvalidLength),
            (
                format!("0x02{}", &V1_ID[2..]),
                AccountIdBytesError::InvalidNormVersion(1),
            ),
            (
                format!("0x24{}00", &V1_ID[2..]),
                AccountIdBytesError::InvalidHeaderVersion(1),
            ),
            (
                format!("0x{}", &V1_ID[..98]),
                AccountIdBytesError::InvalidLength,
            ),
        ];
        for (text, expected) in cases {
            assert_eq!(
                AccountIdBytes::from_canonical_hex(&text),
                Err(expected),
                "{text}"
            );
            let bytes = hex::decode(&text[2..]).unwrap();
            assert_eq!(AccountIdBytes::parse(&bytes), Err(expected), "{text}");
        }
    }

    #[test]
    fn every_error_has_a_distinct_code() {
        // Both resource causes expose the same code. Core needs the typed
        // distinction to defer only an unfinished conversion.
        assert_eq!(
            AccountIdBytesError::AllocationFailed { bytes: 60 }.code(),
            AccountIdBytesError::DecodeResourceLimit.code()
        );
        let errors = [
            AccountIdBytesError::InvalidLength,
            AccountIdBytesError::UnexpectedExtensionFlag,
            AccountIdBytesError::UnknownAddressClass(3),
            AccountIdBytesError::InvalidHeaderVersion(1),
            AccountIdBytesError::InvalidNormVersion(1),
            AccountIdBytesError::InvalidCurveByte(0),
            AccountIdBytesError::ChecksumMismatch,
            AccountIdBytesError::UnexpectedNetworkPrefix {
                expected: 1,
                found: 2,
            },
            AccountIdBytesError::MissingI105Sentinel,
            AccountIdBytesError::I105TooShort,
            AccountIdBytesError::InvalidI105Char('0'),
            AccountIdBytesError::UnsupportedAddressFormat,
            AccountIdBytesError::InvalidHexAddress,
            AccountIdBytesError::DecodeResourceLimit,
        ];
        let codes: std::collections::BTreeSet<&str> =
            errors.map(AccountIdBytesError::code).into_iter().collect();
        assert_eq!(codes.len(), errors.len());
        assert!(codes.iter().all(|code| code.starts_with("ERR_")));
    }
}
