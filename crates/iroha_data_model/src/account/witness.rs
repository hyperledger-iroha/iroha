//! Transaction authority witnesses (`specs/account_id_commitment.md` section
//! 5.2).
//!
//! A witness is an authority's controller as algorithm-tagged key bytes. Unlike
//! [`AccountController`], whose `PublicKey` members decode their points as they
//! are built, a witness decodes no key: its structure is checked first (step
//! W3, `iroha_crypto::validate_public_key_structure`), its binding is a hash
//! over the bytes as given (step W4), and admission builds a `PublicKey` only
//! for the keys a transaction uses (step A).
//!
//! [`AuthorityWitness`] owns the bytes; [`AuthorityWitnessRef`] borrows them.
//! A transaction yields its witness's view only after steps W1 to W4
//! (`SignedTransaction::bound_authority_witness`); its carried value is
//! otherwise opaque (`SignedTransaction::carried_authority_witness`).
//!
//! [`AuthorityWitnessRef::single_public_key`] and [`CommitmentMember::public_key`]
//! are step A's one conversion of witness bytes into a `PublicKey`: call them
//! only for the keys a transaction uses, after the binding is checked.
//!
//! The owned types have the Norito codec of their section 5.2 layout, whose
//! decoder checks the framing and the `Algorithm` wire tag and validates no
//! key, and the JSON form of `AccountController` read without decoding a key
//! (section 11 item 10; `json`). [`AuthorityWitnessRef::check_structure`] is
//! step W3.
//!
//! `SignedTransaction` carries its authority's witness as its
//! `authority_witness` field. `SignedTransaction::bound_authority_witness`
//! borrows it after steps W1 to W4; `SignedTransaction::carried_authority_witness`
//! exposes it unchecked, for encoding and size accounting, without its keys.
//! [`AuthorityWitnessRef::binds`] compares the witness's commitment with the
//! authority's ID bytes.

use iroha_crypto::{Algorithm, PublicKey, UnsupportedImplementation, error::ParseError};
use iroha_schema::IntoSchema;
use norito::codec::{Decode, Encode};
use thiserror::Error;

use super::{
    AccountController, AccountId, MultisigMember, MultisigPolicy,
    commitment::{
        AccountClass, AccountIdBytes, CommitmentInputError, CommitmentMember, check_multisig,
    },
};

#[cfg(test)]
mod codec_tests;
mod json;

/// A transaction authority's controller as algorithm-tagged key bytes.
///
/// Nothing is validated on construction or by the Norito and JSON decoders:
/// the bytes are the ones encoded, and step W3
/// ([`AuthorityWitnessRef::check_structure`]) checks their structure.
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
    norito::NoritoSchema,
)]
#[norito(decode_from_slice)]
#[norito_schema(name = "iroha_data_model::account::witness::AuthorityWitness")]
pub enum AuthorityWitness {
    /// One key.
    #[codec(index = 0)]
    Single {
        /// Signing algorithm of the key.
        algorithm: Algorithm,
        /// Key payload without its algorithm tag (`PublicKey::to_bytes`).
        key: Vec<u8>,
    },
    /// A multisig policy.
    #[codec(index = 1)]
    Multisig(AuthorityWitnessPolicy),
}

/// The policy of a multisig witness, with its members in the order encoded.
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
    norito::NoritoSchema,
)]
#[norito(decode_from_slice)]
#[norito_schema(name = "iroha_data_model::account::witness::AuthorityWitnessPolicy")]
pub struct AuthorityWitnessPolicy {
    version: u8,
    threshold: u16,
    members: Vec<AuthorityWitnessMember>,
}

/// One member of a multisig witness.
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
    norito::NoritoSchema,
)]
#[norito(decode_from_slice)]
#[norito_schema(name = "iroha_data_model::account::witness::AuthorityWitnessMember")]
pub struct AuthorityWitnessMember {
    algorithm: Algorithm,
    key: Vec<u8>,
    weight: u16,
}

/// Why a witness fails step W3 of section 5.3: its structure, checked without
/// decoding any key.
///
/// Admission refuses every one as `MalformedAuthorityWitness`; the variants
/// only say which rule failed.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum WitnessStructureError {
    /// A key breaks its algorithm's structural envelope
    /// (`iroha_crypto::validate_public_key_structure`).
    #[error("malformed {algorithm} witness key: {reason}")]
    MalformedKey {
        /// The key's algorithm.
        algorithm: Algorithm,
        /// The envelope rule the key breaks.
        reason: String,
    },
    /// A multisig policy breaks a shape rule of the commitment (section 3.2):
    /// its version, member count, a member key over 65,535 bytes, member
    /// order, a weight or the threshold.
    #[error("malformed multisig witness: {0}")]
    Policy(CommitmentInputError),
}

/// Why a witness key cannot become a [`PublicKey`]
/// (`specs/account_id_commitment.md` section 5.3, step A).
///
/// Admission refuses each with its own error: [`Self::NotSingleKey`] as
/// `AuthorityWitnessMismatch` (step W2), [`Self::UnsupportedImplementation`]
/// as `TransactionSignatureError::UnsupportedImplementation`, and
/// [`Self::MalformedKey`] as `MalformedAuthorityWitness`.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum WitnessKeyError {
    /// The witness is a multisig witness, which has no single key.
    #[error("authority witness is not a single-key witness")]
    NotSingleKey,
    /// This build does not implement the key's algorithm. The key may be
    /// well formed: no build reports a key it cannot decode as malformed.
    #[error("{0}")]
    UnsupportedImplementation(UnsupportedImplementation),
    /// The key bytes do not decode canonically as a key of their algorithm.
    #[error("malformed {algorithm} witness key: {reason}")]
    MalformedKey {
        /// The key's algorithm.
        algorithm: Algorithm,
        /// Why the bytes were refused.
        reason: String,
    },
}

/// Borrowed view of a transaction authority's witness.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthorityWitnessRef<'a> {
    /// One key.
    Single {
        /// Signing algorithm of the key.
        algorithm: Algorithm,
        /// Key payload without its algorithm tag.
        key: &'a [u8],
    },
    /// A multisig policy.
    Multisig(AuthorityWitnessPolicyRef<'a>),
}

/// Borrowed view of a multisig witness policy.
///
/// Two views are equal when their version, threshold and members, in order,
/// are equal, whatever they borrow from.
#[derive(Clone, Copy, Debug)]
pub struct AuthorityWitnessPolicyRef<'a> {
    version: u8,
    threshold: u16,
    members: MemberSource<'a>,
}

#[derive(Clone, Copy, Debug)]
enum MemberSource<'a> {
    Witness(&'a [AuthorityWitnessMember]),
    /// Members of a validated policy whose keys were all checked to expose
    /// their parts when the view was built: the views built from a controller
    /// record (`specs/account_id_commitment.md` section 7.1).
    Controller(&'a [MultisigMember]),
}

impl AuthorityWitnessMember {
    /// A member with `algorithm`, key payload `key` and `weight`.
    pub fn new(algorithm: Algorithm, key: Vec<u8>, weight: u16) -> Self {
        Self {
            algorithm,
            key,
            weight,
        }
    }

    /// Signing algorithm of the member key.
    pub fn algorithm(&self) -> Algorithm {
        self.algorithm
    }

    /// Key payload without its algorithm tag.
    pub fn key(&self) -> &[u8] {
        &self.key
    }

    /// Voting weight.
    pub fn weight(&self) -> u16 {
        self.weight
    }

    /// The member as the commitment hashes it.
    pub fn as_commitment_member(&self) -> CommitmentMember<'_> {
        CommitmentMember::new(self.algorithm, &self.key, self.weight)
    }
}

impl AuthorityWitnessPolicy {
    /// A policy as encoded. Its shape is checked by admission (step W3) and by
    /// [`AuthorityWitnessRef::commitment_id_bytes`], not here.
    pub fn new(version: u8, threshold: u16, members: Vec<AuthorityWitnessMember>) -> Self {
        Self {
            version,
            threshold,
            members,
        }
    }

    /// Policy version.
    pub fn version(&self) -> u8 {
        self.version
    }

    /// Approval weight required.
    pub fn threshold(&self) -> u16 {
        self.threshold
    }

    /// Members in the order encoded.
    pub fn members(&self) -> &[AuthorityWitnessMember] {
        &self.members
    }
}

impl AuthorityWitness {
    /// The witness of one key: `algorithm` and its payload `key`.
    pub fn single(algorithm: Algorithm, key: Vec<u8>) -> Self {
        Self::Single { algorithm, key }
    }

    /// The witness of the single key `key`, copying its payload: the witness
    /// a transaction signed by `key` alone carries.
    ///
    /// # Errors
    ///
    /// [`CommitmentInputError::MalformedKey`] when `key` cannot expose its
    /// algorithm and payload.
    pub fn try_from_key(key: &PublicKey) -> Result<Self, CommitmentInputError> {
        let (algorithm, payload) = key
            .borrowed_parts()
            .map_err(|_| CommitmentInputError::MalformedKey)?;
        Ok(Self::single(algorithm, payload.to_vec()))
    }

    /// The witness of `controller`, copying its key bytes.
    ///
    /// # Errors
    ///
    /// [`CommitmentInputError::MalformedKey`] when a stored key cannot expose
    /// its algorithm and payload.
    pub fn try_from_controller(
        controller: &AccountController,
    ) -> Result<Self, CommitmentInputError> {
        AuthorityWitnessRef::try_from_controller(controller).map(|view| view.to_witness())
    }

    /// Length of the bare canonical Norito value, without the frame header
    /// or a containing field's prefix (section 5.8). This counts bytes under
    /// the caller's encode-work budget without allocating an encoded copy.
    ///
    /// # Errors
    ///
    /// Returns the original Norito error if encoding cannot complete.
    pub fn try_encoded_len(&self) -> Result<usize, norito::Error> {
        // The V1 single-key variant frames the algorithm tag and a byte
        // vector. For the same tag and key width, changing the key changes
        // no length prefix. Share only a successful count, never key bytes
        // or evidence that this witness was checked.
        static SINGLE_ED25519: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        let reusable = matches!(self, Self::Single { algorithm: Algorithm::Ed25519, key } if key.len() == 32)
            && norito::core::unmetered_encode_root()
            && norito::core::effective_decode_flags().is_none()
            && !norito::core::prepaid_validation_active()
            && norito::core::default_encode_flags() == norito::core::header_flags::COMPACT_LEN;
        if reusable && let Some(&len) = SINGLE_ED25519.get() {
            return Ok(len);
        }
        let _canonical_flags =
            norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
        let len = norito::core::encoded_payload_len(self)?;
        if reusable {
            let _ = SINGLE_ED25519.set(len);
        }
        Ok(len)
    }

    /// Borrow the witness.
    pub fn view(&self) -> AuthorityWitnessRef<'_> {
        match self {
            Self::Single { algorithm, key } => AuthorityWitnessRef::Single {
                algorithm: *algorithm,
                key,
            },
            Self::Multisig(policy) => AuthorityWitnessRef::Multisig(AuthorityWitnessPolicyRef {
                version: policy.version,
                threshold: policy.threshold,
                members: MemberSource::Witness(&policy.members),
            }),
        }
    }

    /// As [`AuthorityWitnessRef::class`].
    pub fn class(&self) -> AccountClass {
        self.view().class()
    }

    /// As [`AuthorityWitnessRef::commitment_id_bytes`]; check a binding with
    /// [`Self::binds`], never by comparing these bytes.
    ///
    /// # Errors
    ///
    /// As [`AuthorityWitnessRef::commitment_id_bytes`].
    pub fn commitment_id_bytes(&self) -> Result<AccountIdBytes, CommitmentInputError> {
        self.view().commitment_id_bytes()
    }

    /// As [`AuthorityWitnessRef::binds`].
    pub fn binds(&self, account: &AccountId) -> bool {
        self.view().binds(account)
    }

    /// As [`AuthorityWitnessRef::single_public_key`].
    ///
    /// # Errors
    ///
    /// As [`AuthorityWitnessRef::single_public_key`].
    pub fn single_public_key(&self) -> Result<PublicKey, WitnessKeyError> {
        self.view().single_public_key()
    }

    /// As [`AuthorityWitnessRef::check_structure`].
    ///
    /// # Errors
    ///
    /// As [`AuthorityWitnessRef::check_structure`].
    pub fn check_structure(&self) -> Result<(), WitnessStructureError> {
        self.view().check_structure()
    }
}

impl<'a> AuthorityWitnessRef<'a> {
    /// View `controller` as a witness, borrowing its key bytes.
    ///
    /// # Errors
    ///
    /// [`CommitmentInputError::MalformedKey`] when a stored key cannot expose
    /// its algorithm and payload.
    pub fn try_from_controller(
        controller: &'a AccountController,
    ) -> Result<Self, CommitmentInputError> {
        match controller {
            AccountController::Single(public_key) => {
                let (algorithm, key) = public_key
                    .borrowed_parts()
                    .map_err(|_| CommitmentInputError::MalformedKey)?;
                Ok(Self::Single { algorithm, key })
            }
            AccountController::Multisig(policy) => {
                AuthorityWitnessPolicyRef::try_from_policy(policy).map(Self::Multisig)
            }
        }
    }

    /// The class of account the witness controls: single key or multisig.
    pub fn class(&self) -> AccountClass {
        match self {
            Self::Single { .. } => AccountClass::SingleKey,
            Self::Multisig(_) => AccountClass::Multisig,
        }
    }

    /// The commitment ID of the witness bytes as given (section 3.2).
    ///
    /// No key is decoded or checked for structure. Check a witness with
    /// [`Self::check_structure`] and [`Self::binds`], and a controller with
    /// [`AccountId::is_bound_to`].
    ///
    /// # Errors
    ///
    /// A [`CommitmentInputError`] for a key over 65,535 bytes or a policy
    /// that breaks a shape rule, members out of canonical order included.
    pub fn commitment_id_bytes(&self) -> Result<AccountIdBytes, CommitmentInputError> {
        match self {
            Self::Single { algorithm, key } => AccountIdBytes::single_key(*algorithm, key),
            Self::Multisig(policy) => AccountIdBytes::multisig_of_members(
                policy.version,
                policy.threshold,
                policy.members(),
            ),
        }
    }

    /// Step W3 of section 5.3: the witness's structure, decoding no key.
    ///
    /// A single key must pass its algorithm's structural envelope
    /// (`iroha_crypto::validate_public_key_structure`: the exact length of
    /// every fixed-length algorithm; for SM2 the identifier prefix, the UTF-8
    /// identifier, the length and the SEC1 tag). A policy must have version 1,
    /// 1 to 65,535 members strictly increasing in canonical order (algorithm
    /// name, then key bytes), non-zero weights and a non-zero threshold at most
    /// the total weight, checked by the commitment's own shape rules (section
    /// 3.2), and then every member key must pass its envelope. So a witness
    /// that passes always has a commitment for step W4.
    ///
    /// The verdict needs no cryptographic implementation and is the same in
    /// every build. The members are read in place, twice, and nothing is
    /// allocated for a witness that passes.
    ///
    /// # Errors
    ///
    /// [`WitnessStructureError::MalformedKey`] for a key, and
    /// [`WitnessStructureError::Policy`] for a policy shape rule.
    pub fn check_structure(&self) -> Result<(), WitnessStructureError> {
        match self {
            Self::Single { algorithm, key } => check_key_structure(*algorithm, key),
            Self::Multisig(policy) => {
                check_multisig(policy.version, policy.threshold, policy.members())
                    .map_err(WitnessStructureError::Policy)?;
                policy
                    .members()
                    .try_for_each(|member| check_key_structure(member.algorithm, member.key))
            }
        }
    }

    /// Whether this witness binds to `account` (section 5.1): whether its
    /// commitment is the ID bytes. No key is decoded; a witness that breaks a
    /// commitment shape rule binds to nothing.
    pub fn binds(&self, account: &AccountId) -> bool {
        self.commitment_id_bytes()
            .is_ok_and(|committed| committed == *account.id_bytes())
    }

    /// The key of a single-key witness as a [`PublicKey`]: step A of section
    /// 5.3, the only place a witness key is decoded.
    ///
    /// Call it only for a key the transaction uses, after its binding
    /// ([`Self::binds`]) is checked. The key is decoded canonically: the
    /// decoded key's payload is the witness bytes, byte for byte.
    ///
    /// # Errors
    ///
    /// [`WitnessKeyError::NotSingleKey`] for a multisig witness;
    /// [`WitnessKeyError::UnsupportedImplementation`] when this build does not
    /// implement the algorithm; [`WitnessKeyError::MalformedKey`] otherwise.
    pub fn single_public_key(&self) -> Result<PublicKey, WitnessKeyError> {
        match self {
            Self::Single { algorithm, key } => witness_public_key(*algorithm, key),
            Self::Multisig(_) => Err(WitnessKeyError::NotSingleKey),
        }
    }

    /// Copy the witness bytes.
    pub fn to_witness(self) -> AuthorityWitness {
        match self {
            Self::Single { algorithm, key } => AuthorityWitness::single(algorithm, key.to_vec()),
            Self::Multisig(policy) => AuthorityWitness::Multisig(AuthorityWitnessPolicy::new(
                policy.version,
                policy.threshold,
                policy
                    .members()
                    .map(|member| {
                        AuthorityWitnessMember::new(
                            member.algorithm,
                            member.key.to_vec(),
                            member.weight,
                        )
                    })
                    .collect(),
            )),
        }
    }
}

impl<'a> AuthorityWitnessPolicyRef<'a> {
    /// Borrow `policy` as a witness view, checking that every member key
    /// exposes its parts. Allocates nothing.
    pub(super) fn try_from_policy(
        policy: &'a MultisigPolicy,
    ) -> Result<Self, CommitmentInputError> {
        for member in policy.members() {
            member
                .public_key()
                .borrowed_parts()
                .map_err(|_| CommitmentInputError::MalformedKey)?;
        }
        Ok(Self {
            version: policy.version(),
            threshold: policy.threshold(),
            members: MemberSource::Controller(policy.members()),
        })
    }

    /// Policy version.
    pub fn version(&self) -> u8 {
        self.version
    }

    /// Approval weight required.
    pub fn threshold(&self) -> u16 {
        self.threshold
    }

    /// Number of members.
    pub fn member_count(&self) -> usize {
        match self.members {
            MemberSource::Witness(members) => members.len(),
            MemberSource::Controller(members) => members.len(),
        }
    }

    /// The member at `index` in the order encoded, or `None` past the end.
    pub fn member(&self, index: usize) -> Option<CommitmentMember<'a>> {
        match self.members {
            MemberSource::Witness(members) => members.get(index).map(witness_member),
            MemberSource::Controller(members) => members.get(index).map(controller_member),
        }
    }

    /// Members in the order encoded, borrowed in place.
    pub fn members(&self) -> impl ExactSizeIterator<Item = CommitmentMember<'a>> + Clone + use<'a> {
        let members = self.members;
        (0..self.member_count()).map(move |index| match members {
            MemberSource::Witness(members) => witness_member(&members[index]),
            MemberSource::Controller(members) => controller_member(&members[index]),
        })
    }
}

impl PartialEq for AuthorityWitnessPolicyRef<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.version == other.version
            && self.threshold == other.threshold
            && self.member_count() == other.member_count()
            && self.members().eq(other.members())
    }
}

impl Eq for AuthorityWitnessPolicyRef<'_> {}

impl CommitmentMember<'_> {
    /// The member key as a [`PublicKey`]: step A of section 5.3 for a member
    /// the multisig bundle references, and the only place a member key of a
    /// witness is decoded.
    ///
    /// The key is decoded canonically: the decoded key's payload is the member
    /// bytes, byte for byte.
    ///
    /// # Errors
    ///
    /// [`WitnessKeyError::UnsupportedImplementation`] when this build does not
    /// implement the algorithm; [`WitnessKeyError::MalformedKey`] otherwise.
    pub fn public_key(&self) -> Result<PublicKey, WitnessKeyError> {
        witness_public_key(self.algorithm, self.key)
    }
}

/// Step W3 for one key: its algorithm's structural envelope.
fn check_key_structure(algorithm: Algorithm, key: &[u8]) -> Result<(), WitnessStructureError> {
    iroha_crypto::validate_public_key_structure(algorithm, key).map_err(|error| {
        WitnessStructureError::MalformedKey {
            algorithm,
            reason: error.to_string(),
        }
    })
}

/// Decode `key` as a key of `algorithm`, canonically.
fn witness_public_key(algorithm: Algorithm, key: &[u8]) -> Result<PublicKey, WitnessKeyError> {
    let public_key = PublicKey::from_bytes(algorithm, key)
        .map_err(|error| witness_key_error(algorithm, error))?;
    match public_key.borrowed_parts() {
        Ok((decoded, payload)) if decoded == algorithm && payload == key => Ok(public_key),
        _ => Err(WitnessKeyError::MalformedKey {
            algorithm,
            reason: "the decoded key does not re-encode to the witness bytes".to_owned(),
        }),
    }
}

fn witness_key_error(algorithm: Algorithm, error: ParseError) -> WitnessKeyError {
    match error {
        ParseError::UnsupportedImplementation(original) => {
            WitnessKeyError::UnsupportedImplementation(original)
        }
        ParseError::Invalid(reason) => WitnessKeyError::MalformedKey { algorithm, reason },
    }
}

fn witness_member(member: &AuthorityWitnessMember) -> CommitmentMember<'_> {
    member.as_commitment_member()
}

fn controller_member(member: &MultisigMember) -> CommitmentMember<'_> {
    let (algorithm, key) = member
        .public_key()
        .borrowed_parts()
        .expect("member keys were checked when the policy view was built");
    CommitmentMember::new(algorithm, key, member.weight())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::PublicKey;

    /// RFC 8032 section 7.1 TEST 1, TEST 2 and TEST 3 public keys.
    const RFC8032_TEST1: &str = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";
    const RFC8032_TEST2: &str = "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c";
    const RFC8032_TEST3: &str = "fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025";
    /// Vectors V1 and V5 of `specs/account_id_commitment.md` section 10.
    const V1_ID: &str = "0401e8e885793cf8f8c9b48b2c06414ccadc8ca9490abe2fad797c796e0104e177536156d6a62d923013882c2307bc486e10";
    const V5_ID: &str = "0c00b291ae61e5412a137f0f10381d4fb2e2c7c42357d7148425d204c390042ce0d4d67682b13a50d03649f1ff5a86b7cc92";

    fn key(text: &str) -> PublicKey {
        PublicKey::from_bytes(Algorithm::Ed25519, &hex::decode(text).unwrap()).unwrap()
    }

    fn v5_policy() -> MultisigPolicy {
        let members = [RFC8032_TEST1, RFC8032_TEST2, RFC8032_TEST3]
            .map(|text| MultisigMember::new(key(text), 1).unwrap());
        MultisigPolicy::new(2, members.to_vec()).unwrap()
    }

    #[test]
    fn fee_witness_length_is_the_bare_canonical_encoding_for_both_classes() {
        for controller in [
            AccountController::single(key(RFC8032_TEST1)),
            AccountController::multisig(v5_policy()),
        ] {
            let witness = AuthorityWitness::try_from_controller(&controller).unwrap();
            assert_eq!(
                witness.try_encoded_len().unwrap(),
                norito::codec::encode_adaptive(&witness).len()
            );
        }
    }

    #[test]
    fn single_key_witness_of_vector_v1() {
        let controller = AccountController::single(key(RFC8032_TEST1));
        let account = AccountId::new(key(RFC8032_TEST1));
        let view = AuthorityWitnessRef::try_from_controller(&controller).unwrap();
        let key_bytes = hex::decode(RFC8032_TEST1).unwrap();
        assert_eq!(
            view,
            AuthorityWitnessRef::Single {
                algorithm: Algorithm::Ed25519,
                key: &key_bytes,
            }
        );
        assert_eq!(view.class(), AccountClass::SingleKey);
        assert_eq!(hex::encode(view.commitment_id_bytes().unwrap()), V1_ID);
        assert!(view.binds(&account));
        assert!(!view.binds(&AccountId::new(key(RFC8032_TEST2))));
        let owned = view.to_witness();
        assert_eq!(
            owned,
            AuthorityWitness::single(Algorithm::Ed25519, key_bytes)
        );
        assert_eq!(owned.view(), view);
        assert_eq!(
            AuthorityWitness::try_from_controller(&controller),
            Ok(owned)
        );
    }

    #[test]
    fn multisig_witness_of_vector_v5() {
        let controller = AccountController::multisig(v5_policy());
        let account = AccountId::new_multisig(v5_policy());
        let view = AuthorityWitnessRef::try_from_controller(&controller).unwrap();
        let AuthorityWitnessRef::Multisig(policy) = view else {
            panic!("a multisig controller gives a multisig witness");
        };
        assert_eq!((policy.version(), policy.threshold()), (1, 2));
        assert_eq!(policy.member_count(), 3);
        // Canonical order: algorithm name, then key bytes.
        let keys: Vec<String> = policy
            .members()
            .map(|member| hex::encode(member.key))
            .collect();
        assert_eq!(keys, [RFC8032_TEST2, RFC8032_TEST1, RFC8032_TEST3]);
        assert_eq!(policy.member(1).map(|member| member.weight), Some(1));
        assert_eq!(policy.member(3), None);
        assert_eq!(view.class(), AccountClass::Multisig);
        assert_eq!(hex::encode(view.commitment_id_bytes().unwrap()), V5_ID);
        assert!(view.binds(&account));
        assert!(!view.binds(&AccountId::new(key(RFC8032_TEST1))));

        let owned = view.to_witness();
        assert_eq!(owned.view(), view);
        assert_eq!(owned.class(), AccountClass::Multisig);
        assert!(owned.binds(&account));
        assert_eq!(hex::encode(owned.commitment_id_bytes().unwrap()), V5_ID);
    }

    #[test]
    fn a_reordered_witness_neither_binds_nor_commits() {
        let account = AccountId::new_multisig(v5_policy());
        let AuthorityWitness::Multisig(policy) =
            AuthorityWitness::try_from_controller(&AccountController::multisig(v5_policy()))
                .unwrap()
        else {
            panic!("multisig witness");
        };
        let mut members = policy.members().to_vec();
        members.swap(0, 1);
        let reordered = AuthorityWitness::Multisig(AuthorityWitnessPolicy::new(
            policy.version(),
            policy.threshold(),
            members,
        ));
        assert!(!reordered.binds(&account));
        assert_eq!(
            reordered.commitment_id_bytes(),
            Err(CommitmentInputError::NonCanonicalMemberOrder)
        );
    }

    #[test]
    fn a_witness_of_another_class_does_not_bind() {
        let single = AccountId::new(key(RFC8032_TEST1));
        let multisig = AccountId::new_multisig(v5_policy());
        let single_witness =
            AuthorityWitness::try_from_controller(&AccountController::single(key(RFC8032_TEST1)))
                .unwrap();
        let multisig_witness =
            AuthorityWitness::try_from_controller(&AccountController::multisig(v5_policy()))
                .unwrap();
        assert!(single_witness.binds(&single));
        assert!(multisig_witness.binds(&multisig));
        assert!(!single_witness.binds(&multisig));
        assert!(!multisig_witness.binds(&single));
    }

    #[test]
    fn a_key_witness_equals_its_controller_witness() {
        let witness = AuthorityWitness::try_from_key(&key(RFC8032_TEST1)).unwrap();
        assert_eq!(
            witness,
            AuthorityWitness::try_from_controller(&AccountController::single(key(RFC8032_TEST1)))
                .unwrap()
        );
        assert!(witness.binds(&AccountId::new(key(RFC8032_TEST1))));
        let mut wiped = key(RFC8032_TEST1);
        wiped.zeroize_for_confidential_discard();
        assert_eq!(
            AuthorityWitness::try_from_key(&wiped),
            Err(CommitmentInputError::MalformedKey)
        );
    }

    #[test]
    fn a_wiped_key_has_no_witness() {
        let mut controller = AccountController::single(key(RFC8032_TEST1));
        controller.zeroize_for_confidential_discard();
        assert_eq!(
            AuthorityWitnessRef::try_from_controller(&controller),
            Err(CommitmentInputError::MalformedKey)
        );
        let mut account = AccountId::new(key(RFC8032_TEST1));
        account.zeroize_for_confidential_discard();
        assert_eq!(account.id_bytes().as_bytes(), &[0; 50]);
        let witness =
            AuthorityWitness::single(Algorithm::Ed25519, hex::decode(RFC8032_TEST1).unwrap());
        assert!(!witness.binds(&account));
    }

    #[test]
    fn witness_keys_round_trip_through_their_controller() {
        let single = AccountController::single(key(RFC8032_TEST1));
        let view = AuthorityWitnessRef::try_from_controller(&single).unwrap();
        assert_eq!(
            view.single_public_key().as_ref(),
            Ok(single.single_signatory().unwrap())
        );
        assert_eq!(
            view.to_witness().single_public_key().as_ref(),
            Ok(single.single_signatory().unwrap())
        );

        let multisig = AccountController::multisig(v5_policy());
        let view = AuthorityWitnessRef::try_from_controller(&multisig).unwrap();
        let AuthorityWitnessRef::Multisig(policy) = view else {
            panic!("multisig witness");
        };
        let decoded: Vec<PublicKey> = policy
            .members()
            .map(|member| member.public_key().unwrap())
            .collect();
        let stored: Vec<PublicKey> = v5_policy()
            .members()
            .iter()
            .map(|member| member.public_key().clone())
            .collect();
        assert_eq!(decoded, stored);
        assert_eq!(
            policy.member(1).map(|member| member.public_key()),
            Some(Ok(stored[1].clone()))
        );
    }

    #[test]
    fn a_multisig_witness_has_no_single_key() {
        let multisig = AccountController::multisig(v5_policy());
        let view = AuthorityWitnessRef::try_from_controller(&multisig).unwrap();
        assert_eq!(view.single_public_key(), Err(WitnessKeyError::NotSingleKey));
        assert_eq!(
            view.to_witness().single_public_key(),
            Err(WitnessKeyError::NotSingleKey)
        );
    }

    #[test]
    fn a_malformed_witness_key_is_refused_at_step_a() {
        let short = &hex::decode(RFC8032_TEST1).unwrap()[..31];
        let witness = AuthorityWitnessRef::Single {
            algorithm: Algorithm::Ed25519,
            key: short,
        };
        assert!(matches!(
            witness.single_public_key(),
            Err(WitnessKeyError::MalformedKey {
                algorithm: Algorithm::Ed25519,
                ..
            })
        ));
        let member = CommitmentMember::new(Algorithm::Secp256k1, &[0x05; 33], 1);
        assert!(matches!(
            member.public_key(),
            Err(WitnessKeyError::MalformedKey {
                algorithm: Algorithm::Secp256k1,
                ..
            })
        ));
    }

    #[test]
    fn an_unimplemented_algorithm_is_not_a_malformed_key() {
        let original = UnsupportedImplementation {
            algorithm: Algorithm::Sm2,
            operation: iroha_crypto::CryptoOperation::ParsePublicKey,
        };
        assert_eq!(
            witness_key_error(
                Algorithm::Sm2,
                ParseError::UnsupportedImplementation(original)
            ),
            WitnessKeyError::UnsupportedImplementation(original)
        );
        assert_eq!(
            witness_key_error(Algorithm::Sm2, ParseError::Invalid("bad".to_owned())),
            WitnessKeyError::MalformedKey {
                algorithm: Algorithm::Sm2,
                reason: "bad".to_owned(),
            }
        );
    }

    #[test]
    fn member_accessors_return_the_encoded_bytes() {
        let member = AuthorityWitnessMember::new(Algorithm::Sm2, vec![1, 2, 3], 7);
        assert_eq!(member.algorithm(), Algorithm::Sm2);
        assert_eq!(member.key(), &[1, 2, 3]);
        assert_eq!(member.weight(), 7);
        assert_eq!(
            member.as_commitment_member(),
            CommitmentMember::new(Algorithm::Sm2, &[1, 2, 3], 7)
        );
        let policy = AuthorityWitnessPolicy::new(1, 7, vec![member.clone()]);
        assert_eq!(
            (policy.version(), policy.threshold(), policy.members()),
            (1, 7, &[member][..])
        );
    }
}
