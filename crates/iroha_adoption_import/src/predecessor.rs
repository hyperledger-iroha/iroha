//! The predecessor's account ID layout and its I105 literals, decoded and
//! encoded from bytes (`specs/account_structure.md` §2.3;
//! `specs/account_id_commitment.md` section 9.3.6).
//!
//! The cutover deletes the data model's retired-layout decoder; the adoption
//! import recreates it here under `predecessor_…` names. A predecessor ID is a
//! header byte (`0x02` for a single key, `0x0A` for a multisig policy) followed
//! by the embedded controller payload. A controller is accepted exactly when
//! the predecessor accepted it: keys go through the data model's key admission
//! ([`CurveId::admit_public_key`]) and policies through
//! [`MultisigPolicy::from_serialized`], and every check runs in the
//! predecessor's order, so a refusal carries the predecessor's error code. The
//! I105 alphabet, checksum and chain sentinels are the data model's, which the
//! commitment literals keep using.
//!
//! The predecessor's derivations of protocol-owned keys, which the cutover
//! deletes with the layout (`iroha_crypto`'s non-signing Ed25519 key and the
//! contract subject's hash-to-point key), are here too.
//!
//! Only the import and the claim path read this module: no node, Torii route
//! or SDK resolves an account through it.

use iroha_crypto::{Hash, PublicKey, UnsupportedImplementation, ed25519_public_key_is_valid};
use iroha_data_model::{
    account::{
        AccountAddressError, AccountController, MULTISIG_POLICY_MAX_ENCODED_BYTES_V1,
        MultisigMember, MultisigPolicy, MultisigPolicyError,
        address::{I105_SYMBOLS, i105_checksum_digits, write_i105_sentinel},
        curve::CurveId,
    },
    smart_contract::ContractAddress,
};
use sha2::{Digest as _, Sha512};
use thiserror::Error;

#[cfg(test)]
mod tests;

/// Header of a predecessor single-key ID: version 0, class 0, normalization 1.
pub const PREDECESSOR_SINGLE_KEY_HEADER: u8 = 0x02;
/// Header of a predecessor multisig ID: version 0, class 1, normalization 1.
pub const PREDECESSOR_MULTISIG_HEADER: u8 = 0x0A;
/// The most I105 symbols the payload of a literal in a SORA 2 claim may have
/// (about 53 KiB of ID bytes, enough for a policy of twenty ML-DSA-87 members;
/// `specs/account_id_commitment.md` section 9.3.5). The claim path checks it
/// before it calls this module.
pub const PREDECESSOR_MAX_I105_PAYLOAD_SYMBOLS: usize = 1 << 16;
/// The most I105 symbols a literal's payload may have here. A longer literal
/// is a resource refusal, a local bound on the work one literal can ask for and
/// never a property of an ID.
///
/// The predecessor had no such bound, and anybody could register an account
/// with a large policy there. So every policy that this release can hold must
/// pass. Its literal always has fewer symbols than the policy has encoded
/// bytes: the encoding writes a length before each byte of a key, the ID writes
/// the bytes alone, and a symbol carries more than six bits.
pub const PREDECESSOR_MAX_DECODED_I105_SYMBOLS: usize = MULTISIG_POLICY_MAX_ENCODED_BYTES_V1;

const HEADER_VERSION: u8 = 0;
const HEADER_NORM_VERSION: u8 = 1;
const CLASS_SINGLE_KEY: u8 = 0;
const CLASS_MULTISIG: u8 = 1;
const SINGLE_KEY_TAG: u8 = 0x00;
const MULTISIG_TAG: u8 = 0x01;
const SINGLE_KEY_EXTENDED_TAG: u8 = 0x02;
const I105_BASE: u64 = 105;
const I105_CHECKSUM_LEN: usize = 6;
/// The chains with a named sentinel, in the order the predecessor tried them:
/// `sora`, `test`, `dev`.
pub(crate) const NAMED_CHAINS: [u16; 3] = [0x02F1, 0x0171, 0x0000];
/// The prefix of a numeric sentinel (`n` followed by the discriminant).
const NUMERIC_SENTINEL_PREFIX: &str = "n";
/// The longest decimal discriminant of a numeric sentinel.
const NUMERIC_SENTINEL_DIGITS: usize = 5;
const NON_SIGNING_ED25519_TRANSCRIPT_V1: &[u8] = b"iroha:non-signing-ed25519-public-point:v1";
const CONTRACT_SUBJECT_HASH_TO_POINT_TAG_V1: &[u8] = b"iroha:contract-subject:hash-to-point:v1:";

/// A refusal of the predecessor decoder or encoder. The codes are the
/// predecessor's (`AccountAddressErrorCode` before the cutover), which the
/// re-keying vectors record.
// The multisig policy refusal carries the data model's error, whose member
// count makes it the largest variant.
#[allow(variant_size_differences)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum PredecessorAddressError {
    /// This build lacks the key's algorithm.
    #[error("{0}")]
    UnsupportedImplementation(UnsupportedImplementation),
    /// The key payload fails its algorithm's validation.
    #[error("invalid public key payload for declared curve")]
    InvalidPublicKey,
    /// The curve byte names no algorithm.
    #[error("unknown curve identifier: {0}")]
    UnknownCurve(u8),
    /// The header's version is not 0.
    #[error("invalid address header version: {0}")]
    InvalidHeaderVersion(u8),
    /// The header's normalization version is not 1.
    #[error("invalid normalization version: {0}")]
    InvalidNormVersion(u8),
    /// The bytes end inside a field, or a key length has a longer form than
    /// it needs.
    #[error("invalid length for address payload")]
    InvalidLength,
    /// The I105 checksum does not match.
    #[error("i105 checksum mismatch")]
    ChecksumMismatch,
    /// The literal names another chain.
    #[error("unexpected i105 chain discriminant: expected {expected}, found {found}")]
    UnexpectedNetworkPrefix {
        /// The chain the caller expects.
        expected: u16,
        /// The chain the literal names.
        found: u16,
    },
    /// The header's class is neither single key nor multisig.
    #[error("unknown address class: {0}")]
    UnknownAddressClass(u8),
    /// The header's extension bit is set.
    #[error("address header reserves extension flag but it was set")]
    UnexpectedExtensionFlag,
    /// The controller payload starts with an unknown tag.
    #[error("unknown controller payload tag: {0}")]
    UnknownControllerTag(u8),
    /// A decode bound or an allocation refused the work: a local condition,
    /// not a property of the ID.
    #[error("account address decode resource limit exceeded")]
    DecodeResourceLimit,
    /// Bytes follow the controller payload.
    #[error("unexpected trailing bytes in canonical payload")]
    UnexpectedTrailingBytes,
    /// The literal has no chain sentinel.
    #[error("i105 address is missing the expected chain-discriminant sentinel")]
    MissingI105Sentinel,
    /// The literal has no more symbols than its checksum.
    #[error("i105 address too short")]
    I105TooShort,
    /// The literal has a symbol outside the I105 alphabet.
    #[error("invalid character `{0}` in i105 address")]
    InvalidI105Char(char),
    /// The input decodes but is not the canonical form: the header class
    /// differs from the payload's, or the literal is not the canonical
    /// spelling of its bytes.
    #[error("unsupported account address format")]
    UnsupportedAddressFormat,
    /// The multisig policy breaks the policy rules.
    #[error("invalid multisig policy: {0}")]
    InvalidMultisigPolicy(MultisigPolicyError),
    /// A key payload is longer than 65,535 bytes, which the layout cannot
    /// encode.
    #[error("key payload longer than 65,535 bytes")]
    KeyPayloadTooLong,
    /// A policy has more than 65,535 members, which the layout cannot encode.
    #[error("multisig policy has more than 65,535 members")]
    MultisigMemberOverflow,
}

impl PredecessorAddressError {
    /// The predecessor's error code, as the re-keying vectors record it.
    #[must_use]
    pub const fn code_str(&self) -> &'static str {
        match self {
            Self::UnsupportedImplementation(_) => "ERR_UNSUPPORTED_IMPLEMENTATION",
            Self::InvalidPublicKey => "ERR_INVALID_PUBLIC_KEY",
            Self::UnknownCurve(_) => "ERR_UNKNOWN_CURVE",
            Self::InvalidHeaderVersion(_) => "ERR_INVALID_HEADER_VERSION",
            Self::InvalidNormVersion(_) => "ERR_INVALID_NORM_VERSION",
            Self::InvalidLength => "ERR_INVALID_LENGTH",
            Self::ChecksumMismatch => "ERR_CHECKSUM_MISMATCH",
            Self::UnexpectedNetworkPrefix { .. } => "ERR_UNEXPECTED_NETWORK_PREFIX",
            Self::UnknownAddressClass(_) => "ERR_UNKNOWN_ADDRESS_CLASS",
            Self::UnexpectedExtensionFlag => "ERR_UNEXPECTED_EXTENSION_FLAG",
            Self::UnknownControllerTag(_) => "ERR_UNKNOWN_CONTROLLER_TAG",
            Self::DecodeResourceLimit => "ERR_DECODE_RESOURCE_LIMIT",
            Self::UnexpectedTrailingBytes => "ERR_UNEXPECTED_TRAILING_BYTES",
            Self::MissingI105Sentinel => "ERR_MISSING_I105_SENTINEL",
            Self::I105TooShort => "ERR_I105_TOO_SHORT",
            Self::InvalidI105Char(_) => "ERR_INVALID_I105_CHAR",
            Self::UnsupportedAddressFormat => "ERR_UNSUPPORTED_ADDRESS_FORMAT",
            Self::InvalidMultisigPolicy(_) => "ERR_INVALID_MULTISIG_POLICY",
            Self::KeyPayloadTooLong => "ERR_KEY_PAYLOAD_TOO_LONG",
            Self::MultisigMemberOverflow => "ERR_MULTISIG_MEMBER_OVERFLOW",
        }
    }

    /// Whether this is a local resource refusal rather than a property of the
    /// input.
    #[must_use]
    pub const fn is_resource_limit(&self) -> bool {
        matches!(self, Self::DecodeResourceLimit)
    }

    /// The refusal of the data model's key admission.
    fn of_key_admission(error: &AccountAddressError) -> Self {
        match error {
            AccountAddressError::UnsupportedImplementation(unsupported) => {
                Self::UnsupportedImplementation(*unsupported)
            }
            AccountAddressError::UnknownCurve(curve) => Self::UnknownCurve(*curve),
            AccountAddressError::DecodeResourceLimit
            | AccountAddressError::DecodeResource(_)
            | AccountAddressError::ScopedDecodeResource(_) => Self::DecodeResourceLimit,
            _ => Self::InvalidPublicKey,
        }
    }
}

/// The controller that predecessor ID bytes embed, validated as the
/// predecessor validated it.
///
/// Checks, in the predecessor's order: the header (extension bit, class,
/// version, normalization version), the controller payload (tag, curve bytes,
/// lengths, keys, member weights, then the policy rules), trailing bytes, and
/// that the header's class is the payload's.
///
/// # Errors
///
/// The first failed check.
pub fn predecessor_controller(bytes: &[u8]) -> Result<AccountController, PredecessorAddressError> {
    let header = *bytes
        .first()
        .ok_or(PredecessorAddressError::InvalidLength)?;
    let class = header_class(header)?;
    let mut reader = Reader { bytes, cursor: 1 };
    let (payload_class, controller) = read_controller(&mut reader)?;
    if reader.cursor != bytes.len() {
        return Err(PredecessorAddressError::UnexpectedTrailingBytes);
    }
    if payload_class != class {
        return Err(PredecessorAddressError::UnsupportedAddressFormat);
    }
    Ok(controller)
}

/// The predecessor ID bytes of `controller`: the header, then the controller
/// payload (a single key with a one-byte length when it fits, otherwise the
/// extended form with a two-byte length; a policy's version, threshold, member
/// count and members in their stored order).
///
/// # Errors
///
/// [`PredecessorAddressError::KeyPayloadTooLong`] or
/// [`PredecessorAddressError::MultisigMemberOverflow`] for a controller the
/// layout cannot encode.
pub fn predecessor_id_bytes(
    controller: &AccountController,
) -> Result<Vec<u8>, PredecessorAddressError> {
    match controller {
        AccountController::Single(key) => {
            let (algorithm, payload) = key.to_bytes();
            let curve = CurveId::from_algorithm(algorithm).as_u8();
            let mut bytes = Vec::with_capacity(payload.len() + 5);
            bytes.push(PREDECESSOR_SINGLE_KEY_HEADER);
            if let Ok(length) = u8::try_from(payload.len()) {
                bytes.extend_from_slice(&[SINGLE_KEY_TAG, curve, length]);
            } else {
                let length = u16::try_from(payload.len())
                    .map_err(|_| PredecessorAddressError::KeyPayloadTooLong)?;
                bytes.extend_from_slice(&[SINGLE_KEY_EXTENDED_TAG, curve]);
                bytes.extend_from_slice(&length.to_be_bytes());
            }
            bytes.extend_from_slice(payload);
            Ok(bytes)
        }
        AccountController::Multisig(policy) => {
            let count = u16::try_from(policy.members().len())
                .map_err(|_| PredecessorAddressError::MultisigMemberOverflow)?;
            let mut bytes = vec![PREDECESSOR_MULTISIG_HEADER, MULTISIG_TAG, policy.version()];
            bytes.extend_from_slice(&policy.threshold().to_be_bytes());
            bytes.extend_from_slice(&count.to_be_bytes());
            for member in policy.members() {
                let (algorithm, key) = member.public_key().to_bytes();
                let length = u16::try_from(key.len())
                    .map_err(|_| PredecessorAddressError::KeyPayloadTooLong)?;
                bytes.push(CurveId::from_algorithm(algorithm).as_u8());
                bytes.extend_from_slice(&member.weight().to_be_bytes());
                bytes.extend_from_slice(&length.to_be_bytes());
                bytes.extend_from_slice(key);
            }
            Ok(bytes)
        }
    }
}

/// The I105 literal of `bytes` for `chain_discriminant`: the chain's sentinel,
/// the base-105 digits of the bytes, then the six checksum digits.
#[must_use]
pub fn predecessor_i105(bytes: &[u8], chain_discriminant: u16) -> String {
    let mut literal = sentinel(chain_discriminant);
    for digit in bytes_to_digits(bytes)
        .into_iter()
        .chain(i105_checksum_digits(bytes))
    {
        literal.push_str(I105_SYMBOLS[usize::from(digit)]);
    }
    literal
}

/// Decode an I105 literal into the bytes it spells and the chain it names, as
/// the predecessor's `AccountAddress::from_i105_for_discriminant` did before
/// reading the bytes. A literal with a numeric sentinel counts only when the
/// bytes it spells are a predecessor ID and the literal is their canonical
/// spelling. With `expected_chain`, a literal of another chain is refused,
/// and a literal under the expected chain's sentinel reports its own payload
/// error.
///
/// The bytes are not validated as an ID: [`predecessor_controller`] does that.
///
/// # Errors
///
/// The predecessor's refusal: no sentinel, a symbol outside the alphabet, a
/// literal too short or too long, a failed checksum, or another chain.
pub fn predecessor_decode_i105(
    literal: &str,
    expected_chain: Option<u16>,
) -> Result<(u16, Vec<u8>), PredecessorAddressError> {
    match decode_with_embedded_chain(literal) {
        Ok((found, bytes)) => match expected_chain {
            Some(expected) if found != expected => {
                Err(PredecessorAddressError::UnexpectedNetworkPrefix { expected, found })
            }
            _ => Ok((found, bytes)),
        },
        Err(error) => {
            if error.is_resource_limit() {
                return Err(error);
            }
            let Some(expected) = expected_chain else {
                return Err(error);
            };
            let Some(payload) = literal.strip_prefix(sentinel(expected).as_str()) else {
                return Err(error);
            };
            match decode_payload(payload) {
                Err(exact) => Err(exact),
                Ok(_) => Err(error),
            }
        }
    }
}

/// The non-signing Ed25519 key the predecessor derived for a protocol-owned
/// account (`iroha_crypto::derive_non_signing_ed25519_public_key` before the
/// cutover): the first candidate of a domain-separated SHA-512 transcript
/// over `domain`, the field count and the length-framed `fields`, with a
/// 64-bit retry counter, that is a canonical point of the prime-order subgroup.
///
/// # Panics
///
/// Never in practice: only if every one of the 2^64 candidates fails, as for
/// the predecessor.
#[must_use]
pub fn predecessor_non_signing_key(domain: &[u8], fields: &[&[u8]]) -> [u8; 32] {
    for counter in 0_u64..=u64::MAX {
        let mut hasher = Sha512::new();
        update_framed(&mut hasher, NON_SIGNING_ED25519_TRANSCRIPT_V1);
        update_framed(&mut hasher, domain);
        hasher.update(
            u64::try_from(fields.len())
                .expect("a field count fits u64")
                .to_be_bytes(),
        );
        for field in fields {
            update_framed(&mut hasher, field);
        }
        hasher.update(counter.to_be_bytes());
        let digest = hasher.finalize();
        let mut candidate = [0_u8; 32];
        candidate.copy_from_slice(&digest[..32]);
        if ed25519_public_key_is_valid(&candidate) {
            return candidate;
        }
    }
    unreachable!("a SHA-512 transcript yields a valid Ed25519 subgroup point")
}

/// The Ed25519 key of a contract's subject account before the cutover
/// (`ContractAddress::subject_id`): the first BLAKE2b-256 candidate over the
/// version 1 tag, the address literal and a 32-bit big-endian retry counter
/// that is a canonical point of the prime-order subgroup.
///
/// # Panics
///
/// When every counter value fails, as the predecessor did.
#[must_use]
pub fn predecessor_contract_subject_key(address: &ContractAddress) -> [u8; 32] {
    let address = address.as_str().as_bytes();
    let mut counter = 0_u32;
    loop {
        let candidate: [u8; 32] = Hash::new_from_chunks(&[
            CONTRACT_SUBJECT_HASH_TO_POINT_TAG_V1,
            address,
            &counter.to_be_bytes(),
        ])
        .into();
        if ed25519_public_key_is_valid(&candidate) {
            return candidate;
        }
        counter = counter
            .checked_add(1)
            .expect("contract subject hash-to-point retry counter exhausted");
    }
}

fn update_framed(hasher: &mut Sha512, bytes: &[u8]) {
    hasher.update(
        u64::try_from(bytes.len())
            .expect("an in-memory length fits u64")
            .to_be_bytes(),
    );
    hasher.update(bytes);
}

/// The class bits of a predecessor header, checking the extension bit, the
/// class, the version and the normalization version in that order.
fn header_class(header: u8) -> Result<u8, PredecessorAddressError> {
    if header & 1 == 1 {
        return Err(PredecessorAddressError::UnexpectedExtensionFlag);
    }
    let class = (header >> 3) & 0b11;
    if class != CLASS_SINGLE_KEY && class != CLASS_MULTISIG {
        return Err(PredecessorAddressError::UnknownAddressClass(class));
    }
    let version = header >> 5;
    if version != HEADER_VERSION {
        return Err(PredecessorAddressError::InvalidHeaderVersion(version));
    }
    let norm_version = (header >> 1) & 0b11;
    if norm_version != HEADER_NORM_VERSION {
        return Err(PredecessorAddressError::InvalidNormVersion(norm_version));
    }
    Ok(class)
}

/// A cursor over predecessor ID bytes; reading past the end is
/// [`PredecessorAddressError::InvalidLength`].
struct Reader<'a> {
    bytes: &'a [u8],
    cursor: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, length: usize) -> Result<&'a [u8], PredecessorAddressError> {
        let end = self
            .cursor
            .checked_add(length)
            .ok_or(PredecessorAddressError::InvalidLength)?;
        let taken = self
            .bytes
            .get(self.cursor..end)
            .ok_or(PredecessorAddressError::InvalidLength)?;
        self.cursor = end;
        Ok(taken)
    }

    fn byte(&mut self) -> Result<u8, PredecessorAddressError> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, PredecessorAddressError> {
        let taken = self.take(2)?;
        Ok(u16::from_be_bytes([taken[0], taken[1]]))
    }

    fn curve(&mut self) -> Result<CurveId, PredecessorAddressError> {
        let curve = self.byte()?;
        CurveId::try_from(curve).map_err(|_| PredecessorAddressError::UnknownCurve(curve))
    }
}

fn admit_key(curve: CurveId, payload: &[u8]) -> Result<PublicKey, PredecessorAddressError> {
    curve
        .admit_public_key(payload)
        .map_err(|error| PredecessorAddressError::of_key_admission(&error))
}

/// Read one controller payload, returning its class bits.
fn read_controller(
    reader: &mut Reader<'_>,
) -> Result<(u8, AccountController), PredecessorAddressError> {
    match reader.byte()? {
        SINGLE_KEY_TAG => {
            let curve = reader.curve()?;
            let length = usize::from(reader.byte()?);
            let key = admit_key(curve, reader.take(length)?)?;
            Ok((CLASS_SINGLE_KEY, AccountController::single(key)))
        }
        SINGLE_KEY_EXTENDED_TAG => {
            let curve = reader.curve()?;
            let length = reader.u16()?;
            // A key that fits a one-byte length has only the short form.
            if u8::try_from(length).is_ok() {
                return Err(PredecessorAddressError::InvalidLength);
            }
            let key = admit_key(curve, reader.take(usize::from(length))?)?;
            Ok((CLASS_SINGLE_KEY, AccountController::single(key)))
        }
        MULTISIG_TAG => {
            let version = reader.byte()?;
            let threshold = reader.u16()?;
            let count = usize::from(reader.u16()?);
            preflight_members(reader.bytes, reader.cursor, count)?;
            let mut members = Vec::with_capacity(count);
            for _ in 0..count {
                let curve = reader.curve()?;
                let weight = reader.u16()?;
                let length = usize::from(reader.u16()?);
                let key = admit_key(curve, reader.take(length)?)?;
                // The predecessor refused a zero weight before reading the next
                // member.
                if weight == 0 {
                    return Err(PredecessorAddressError::InvalidMultisigPolicy(
                        MultisigPolicyError::MemberWeightZero,
                    ));
                }
                members.push(
                    MultisigMember::new(key, weight)
                        .map_err(PredecessorAddressError::InvalidMultisigPolicy)?,
                );
            }
            let policy = MultisigPolicy::from_serialized(version, threshold, members)
                .map_err(PredecessorAddressError::InvalidMultisigPolicy)?;
            Ok((CLASS_MULTISIG, AccountController::multisig(policy)))
        }
        other => Err(PredecessorAddressError::UnknownControllerTag(other)),
    }
}

/// Check every member's curve byte and lengths before any key is admitted, as
/// the predecessor did.
fn preflight_members(
    bytes: &[u8],
    cursor: usize,
    count: usize,
) -> Result<(), PredecessorAddressError> {
    let mut reader = Reader { bytes, cursor };
    for _ in 0..count {
        reader.curve()?;
        // The weight is not read here; a missing weight fails the key length.
        reader.cursor = reader
            .cursor
            .checked_add(2)
            .ok_or(PredecessorAddressError::InvalidLength)?;
        let length = usize::from(reader.u16()?);
        reader.take(length)?;
    }
    Ok(())
}

/// The sentinel of `chain_discriminant`.
fn sentinel(chain_discriminant: u16) -> String {
    let mut numeric = [0; 6];
    core::str::from_utf8(write_i105_sentinel(chain_discriminant, &mut numeric))
        .expect("chain sentinels are ASCII")
        .to_owned()
}

/// Decode a literal with whichever sentinel it carries.
fn decode_with_embedded_chain(literal: &str) -> Result<(u16, Vec<u8>), PredecessorAddressError> {
    for chain in NAMED_CHAINS {
        if let Some(payload) = literal.strip_prefix(sentinel(chain).as_str()) {
            return decode_payload(payload).map(|bytes| (chain, bytes));
        }
    }
    let Some(rest) = literal.strip_prefix(NUMERIC_SENTINEL_PREFIX) else {
        return Err(PredecessorAddressError::MissingI105Sentinel);
    };
    let mut decoded: Option<(u16, Vec<u8>)> = None;
    let mut first_error = None;
    let mut structural_error = None;
    for digits in 1..=NUMERIC_SENTINEL_DIGITS {
        let Some((chain, payload)) = numeric_candidate(rest, digits) else {
            continue;
        };
        match decode_payload(payload) {
            Ok(bytes) => {
                let checked = predecessor_controller(&bytes).and_then(|_| {
                    if predecessor_i105(&bytes, chain) == literal {
                        Ok(())
                    } else {
                        Err(PredecessorAddressError::UnsupportedAddressFormat)
                    }
                });
                if let Err(error) = checked {
                    if error.is_resource_limit() {
                        return Err(error);
                    }
                    structural_error.get_or_insert(error);
                    continue;
                }
                if decoded.replace((chain, bytes)).is_some() {
                    return Err(PredecessorAddressError::UnsupportedAddressFormat);
                }
            }
            Err(error) => {
                if error.is_resource_limit() {
                    return Err(error);
                }
                first_error.get_or_insert(error);
            }
        }
    }
    decoded.ok_or_else(|| {
        structural_error
            .or(first_error)
            .unwrap_or(PredecessorAddressError::MissingI105Sentinel)
    })
}

/// The numeric sentinel of `digits` decimal digits at the start of `rest`, if
/// those digits are exactly the sentinel of their discriminant.
fn numeric_candidate(rest: &str, digits: usize) -> Option<(u16, &str)> {
    let end = rest
        .char_indices()
        .take(digits)
        .try_fold(0, |_, (index, symbol)| {
            symbol.is_ascii_digit().then_some(index + symbol.len_utf8())
        })?;
    if end == 0 || rest[..end].chars().count() != digits {
        return None;
    }
    let chain = rest[..end].parse::<u16>().ok()?;
    if sentinel(chain).strip_prefix(NUMERIC_SENTINEL_PREFIX)? != &rest[..end] {
        return None;
    }
    Some((chain, &rest[end..]))
}

/// The bytes an I105 payload (digits, then the checksum) spells.
fn decode_payload(payload: &str) -> Result<Vec<u8>, PredecessorAddressError> {
    if payload.chars().count() > PREDECESSOR_MAX_DECODED_I105_SYMBOLS {
        return Err(PredecessorAddressError::DecodeResourceLimit);
    }
    let digits = payload
        .chars()
        .map(|symbol| digit_of(symbol).ok_or(PredecessorAddressError::InvalidI105Char(symbol)))
        .collect::<Result<Vec<u8>, _>>()?;
    if digits.len() <= I105_CHECKSUM_LEN {
        return Err(PredecessorAddressError::I105TooShort);
    }
    let (value, checksum) = digits.split_at(digits.len() - I105_CHECKSUM_LEN);
    let bytes = digits_to_bytes(value);
    if checksum != i105_checksum_digits(&bytes) {
        return Err(PredecessorAddressError::ChecksumMismatch);
    }
    Ok(bytes)
}

/// The digit of an I105 symbol.
fn digit_of(symbol: char) -> Option<u8> {
    let mut encoded = [0; 4];
    let symbol = symbol.encode_utf8(&mut encoded);
    I105_SYMBOLS
        .iter()
        .position(|candidate| *candidate == symbol)
        .map(|digit| u8::try_from(digit).expect("the alphabet has 105 symbols"))
}

/// The largest power of 105 that fits a `u64`, and its exponent.
const fn digit_group() -> (u64, usize) {
    let mut radix = I105_BASE;
    let mut width = 1;
    while let Some(next) = radix.checked_mul(I105_BASE) {
        radix = next;
        width += 1;
    }
    (radix, width)
}

/// The bytes of base-105 `digits`: one zero byte per leading zero digit, then
/// the minimal big-endian bytes of the remaining value.
fn digits_to_bytes(digits: &[u8]) -> Vec<u8> {
    let zeros = digits.iter().take_while(|&&digit| digit == 0).count();
    let significant = &digits[zeros..];
    let mut bytes = vec![0; zeros];
    if significant.is_empty() {
        return bytes;
    }
    let (_, width) = digit_group();
    // Little-endian 64-bit limbs of the value.
    let mut limbs: Vec<u64> = Vec::new();
    let first = significant.len() % width;
    let mut cursor = 0;
    while cursor < significant.len() {
        let take = if cursor == 0 && first != 0 {
            first
        } else {
            width
        };
        let mut chunk = 0_u64;
        let mut multiplier = 1_u64;
        for &digit in &significant[cursor..cursor + take] {
            chunk = chunk * I105_BASE + u64::from(digit);
            multiplier *= I105_BASE;
        }
        let mut carry = u128::from(chunk);
        for limb in &mut limbs {
            let product = u128::from(*limb) * u128::from(multiplier) + carry;
            *limb = u64::try_from(product & u128::from(u64::MAX)).expect("masked to 64 bits");
            carry = product >> 64;
        }
        if carry != 0 {
            limbs.push(u64::try_from(carry).expect("one carry limb"));
        }
        cursor += take;
    }
    let mut value = Vec::with_capacity(limbs.len() * 8);
    for limb in limbs.iter().rev() {
        value.extend_from_slice(&limb.to_be_bytes());
    }
    let leading = value.iter().take_while(|&&byte| byte == 0).count();
    bytes.extend_from_slice(&value[leading..]);
    bytes
}

/// The base-105 digits of `bytes`: one zero digit per leading zero byte, then
/// the minimal digits of the remaining value; a single zero digit for no
/// bytes.
fn bytes_to_digits(bytes: &[u8]) -> Vec<u8> {
    if bytes.is_empty() {
        return vec![0];
    }
    let zeros = bytes.iter().take_while(|&&byte| byte == 0).count();
    let significant = &bytes[zeros..];
    if significant.is_empty() {
        return vec![0; zeros];
    }
    // Big-endian 64-bit limbs of the value; the first may be partial.
    let first = significant.len() % 8;
    let mut limbs: Vec<u64> = Vec::with_capacity(significant.len().div_ceil(8));
    let mut cursor = 0;
    while cursor < significant.len() {
        let take = if cursor == 0 && first != 0 { first } else { 8 };
        let limb = significant[cursor..cursor + take]
            .iter()
            .fold(0_u64, |limb, &byte| (limb << 8) | u64::from(byte));
        limbs.push(limb);
        cursor += take;
    }
    let (radix, width) = digit_group();
    let base = u128::from(I105_BASE);
    let mut digits = Vec::new();
    while !limbs.is_empty() {
        let mut remainder = 0_u128;
        for limb in &mut limbs {
            let value = (remainder << 64) | u128::from(*limb);
            *limb = u64::try_from(value / u128::from(radix)).expect("one quotient limb");
            remainder = value % u128::from(radix);
        }
        let nonzero = limbs
            .iter()
            .position(|&limb| limb != 0)
            .unwrap_or(limbs.len());
        limbs.drain(..nonzero);
        let emitted = if limbs.is_empty() {
            let mut value = remainder;
            let mut count = 1;
            while value >= base {
                value /= base;
                count += 1;
            }
            count
        } else {
            width
        };
        for _ in 0..emitted {
            digits.push(u8::try_from(remainder % base).expect("a digit below 105"));
            remainder /= base;
        }
    }
    digits.resize(digits.len() + zeros, 0);
    digits.reverse();
    digits
}
