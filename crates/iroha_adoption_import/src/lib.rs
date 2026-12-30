//! One-time adoption checks for Minamoto and Taira.
//!
//! The `taira-proof-export` binary converts the predecessor BLS
//! certificate container into untrusted, current-format proof files. It never
//! authorizes a checkpoint. [`taira_parliament`] checks two archived decisions,
//! their SCCP effects and the original wallet records. Remove the Taira tools
//! after adoption.
//!
//! Minamoto retains XOR balances and SORA 2 claim rights.
//! See `specs/account_id_commitment.md` sections 9.3.2 through 9.3.6.
//!
//! `R` maps a predecessor account ID (`specs/account_structure.md` §2.3:
//! header `0x02` or `0x0A`, then the embedded controller payload) to a 50-byte
//! commitment ID:
//!
//! - an old ID of the derived table `D` maps to the protocol ID that the
//!   adoption release's owner function computes from the imported row
//!   ([`AdoptionRekey::insert_derived`]);
//! - every other old ID must carry a controller that the predecessor decoder
//!   accepts (section 3.2's key and policy rules), in its canonical encoding,
//!   and maps to `header · curve · BLAKE2b-384(header · old[1..])` with header
//!   `0x04` and the old curve byte for a single key, or header `0x0C` and curve
//!   `0x00` for a multisig policy ([`rekey_controller_id`]).
//!
//! [`xor_checkpoint`] joins the XOR ledger at the certified checkpoint
//! with verified SORA 2 burns and payment history. A single [`AccountTable`]
//! binds the holdings, paid destinations and eligible version 1 recipients.
//! [`xor_balances`] checks each imported holding and the independent total.
//! [`sora2_claim`] keeps paid and reserved burns out of the payable set.
//!
//! The predecessor decoder ([`predecessor`]) reads the retired layout from
//! bytes. New IDs come only from the data model's commitment constructors
//! ([`AccountIdBytes::single_key`], [`AccountIdBytes::multisig`],
//! [`AccountIdBytes::protocol`]).
//!
//! This crate is the adoption import module of section 9.3.6. No node, Torii
//! route, SDK or other workspace crate depends on it
//! (`tests/no_dependents.rs`).
//!
//! TODO: delete this crate after Minamoto's adoption. `AGENTS.md` requires
//! every bridge or import used up to and including adoption to be deleted
//! afterwards. Delete the version 1 parser once the final recipient table
//! has been reproduced and frozen (plan step 6). The independent
//! [`iroha_claim_issuer`] library retains the approved lookup and current
//! issuance logic. No retired decoder is needed for a restart.

use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};

use iroha_crypto::Algorithm;
use iroha_data_model::{
    account::{
        AccountController, MULTISIG_POLICY_MAX_ENCODED_BYTES_V1, MultisigPolicyError,
        commitment::{
            ACCOUNT_ID_LEN, AccountClass, AccountIdBytes, CommitmentInputError, CommitmentMember,
            commitment_digest,
        },
        curve::CurveId,
        protocol_domains::{self, ProtocolDomain},
    },
    smart_contract::ContractAddress,
};
use thiserror::Error;

use self::predecessor::{
    PREDECESSOR_MULTISIG_HEADER, PREDECESSOR_SINGLE_KEY_HEADER, PredecessorAddressError,
    predecessor_contract_subject_key, predecessor_controller, predecessor_decode_i105,
    predecessor_i105, predecessor_id_bytes, predecessor_non_signing_key,
};

pub mod genesis_stakes;

#[cfg(test)]
use iroha_data_model::archive_fixture;

pub mod issued_assets;
pub mod predecessor;
pub mod retained_history;
pub mod sora2_claim;
pub mod taira_cut;
pub mod taira_parliament;
/// ABI commitment for the ordinary contract host in the Taira account migration
/// draft. A historical signature cannot authorize a replacement executable.
/// This comparison is necessary but does not admit code or prove deployment.
pub const TAIRA_DRAFT_HOST_ABI: [u8; 32] = [
    0x53, 0x70, 0x4f, 0x53, 0xd8, 0xca, 0x5e, 0xef, 0x21, 0x07, 0x7f, 0x3f, 0x67, 0x8b, 0x89, 0xdc,
    0xd3, 0xd2, 0x48, 0xa7, 0xad, 0x25, 0xeb, 0x5e, 0x33, 0x51, 0x47, 0x43, 0xdc, 0xd7, 0x2c, 0xa5,
];
pub mod transition_consensus;
pub mod xor_balances;
pub mod xor_checkpoint;

#[cfg(test)]
mod tests;

/// The largest text of an old Taira State that a tool of this crate reads. The converted State has
/// the same limit, because it holds almost the same rows.
///
/// The State at 22,508 has about 200 MB. Any account can store a program of 16 MiB for a small fee,
/// and its text takes up to four times as much. So a low limit would let a stranger stop the
/// conversion. Before the last old block is chosen, the operators compare the size of the
/// snapshot with that of the last trial.
pub const OLD_SNAPSHOT_LIMIT: usize = 4 << 30;

/// Controller tag of a retired single-key payload whose key fits a `u8` length.
const RETIRED_SINGLE_KEY_TAG: u8 = 0x00;
/// Length of an Ed25519 key payload.
const ED25519_KEY_LEN: u8 = 32;

/// The category of a refusal of `R`, as the re-keying vectors name it
/// (`fixtures/account/rekey_vectors.json`, `refusals`; sections 9.3.2 and
/// 9.3.5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RetiredRefusalCategory {
    /// A non-canonical retired encoding (header, length, tag, trailing bytes,
    /// or a literal that is not the canonical spelling).
    NonCanonicalEncoding,
    /// The key fails its algorithm's validation.
    InvalidKey,
    /// The curve byte names no algorithm of section 3.2.
    UnassignedCurve,
    /// The multisig policy breaks the rules of section 3.2.
    InvalidMultisigPolicy,
    /// The literal is not an I105 literal.
    MalformedLiteral,
    /// The I105 checksum fails.
    BadChecksum,
    /// The literal carries another chain's sentinel.
    WrongNetwork,
    /// The literal is in the commitment form, which a version 1 remark never
    /// carries (the version 1 parser never falls back to the commitment
    /// parser).
    CommitmentFormLiteral,
    /// This build lacks the algorithm's implementation. The adoption release
    /// ships every implementation, so its import never reports this.
    UnsupportedImplementation,
    /// A decode bound or an allocation refused the work: a local condition,
    /// not a property of the ID.
    ResourceLimit,
}

impl RetiredRefusalCategory {
    /// The category of a predecessor decoder refusal.
    #[must_use]
    pub fn of(error: &PredecessorAddressError) -> Self {
        if error.is_resource_limit() {
            return Self::ResourceLimit;
        }
        match error {
            PredecessorAddressError::InvalidNormVersion(2)
            | PredecessorAddressError::UnknownAddressClass(2) => Self::CommitmentFormLiteral,
            PredecessorAddressError::InvalidPublicKey => Self::InvalidKey,
            PredecessorAddressError::UnknownCurve(_) => Self::UnassignedCurve,
            PredecessorAddressError::InvalidMultisigPolicy(_) => Self::InvalidMultisigPolicy,
            PredecessorAddressError::ChecksumMismatch => Self::BadChecksum,
            PredecessorAddressError::UnexpectedNetworkPrefix { .. } => Self::WrongNetwork,
            PredecessorAddressError::InvalidI105Char(_)
            | PredecessorAddressError::I105TooShort
            | PredecessorAddressError::MissingI105Sentinel => Self::MalformedLiteral,
            PredecessorAddressError::UnsupportedImplementation(_) => {
                Self::UnsupportedImplementation
            }
            _ => Self::NonCanonicalEncoding,
        }
    }

    /// The name the re-keying vectors use.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NonCanonicalEncoding => "non_canonical_encoding",
            Self::InvalidKey => "invalid_key",
            Self::UnassignedCurve => "unassigned_curve",
            Self::InvalidMultisigPolicy => "invalid_multisig_policy",
            Self::MalformedLiteral => "malformed_literal",
            Self::BadChecksum => "bad_checksum",
            Self::WrongNetwork => "wrong_network",
            Self::CommitmentFormLiteral => "commitment_form_literal",
            Self::UnsupportedImplementation => "unsupported_implementation",
            Self::ResourceLimit => "resource_limit",
        }
    }
}

/// `R`'s single-key and multisig step (section 9.3.2) on retired ID bytes.
///
/// The predecessor decoder validates the controller the bytes carry, as the
/// predecessor did; the bytes must be its canonical encoding. The result is
/// `header · curve · BLAKE2b-384(header · retired[1..])`, which is the
/// commitment of the decoded controller, because section 3.2's preimages are
/// the retired controller payloads; it is cross-checked against
/// [`commitment_of_controller`]. Reads no State. An old ID of the derived table
/// `D` maps through [`AdoptionRekey::rekey`] instead.
///
/// # Errors
///
/// The predecessor decoder's refusal, in its check order. A decodable encoding
/// that is not canonical gives
/// [`PredecessorAddressError::UnsupportedAddressFormat`], the refusal the
/// claim path gives a non-canonical literal.
pub fn rekey_controller_id(retired: &[u8]) -> Result<AccountIdBytes, PredecessorAddressError> {
    let controller = predecessor_controller(retired)?;
    if predecessor_id_bytes(&controller)? != retired {
        return Err(PredecessorAddressError::UnsupportedAddressFormat);
    }
    let (header, curve) = match retired {
        [PREDECESSOR_SINGLE_KEY_HEADER, _, curve, ..] => (AccountClass::SingleKey.header(), *curve),
        [PREDECESSOR_MULTISIG_HEADER, ..] => (AccountClass::Multisig.header(), 0),
        _ => return Err(PredecessorAddressError::UnsupportedAddressFormat),
    };
    let mut preimage = Vec::with_capacity(retired.len());
    preimage.push(header);
    preimage.extend_from_slice(&retired[1..]);
    let mut id = [0_u8; ACCOUNT_ID_LEN];
    id[0] = header;
    id[1] = curve;
    id[2..].copy_from_slice(&commitment_digest(&preimage));
    let new_id = AccountIdBytes::parse(&id)
        .map_err(|_| PredecessorAddressError::UnsupportedAddressFormat)?;
    // The canonical encoding above makes the two equal; a difference would mean
    // the retired payload is not the section 3.2 preimage of its controller.
    match commitment_of_controller(&controller) {
        Ok(committed) if committed == new_id => Ok(new_id),
        _ => Err(PredecessorAddressError::UnsupportedAddressFormat),
    }
}

/// The commitment ID of a controller, computed with the section 2 and 3
/// constructors themselves: [`AccountIdBytes::single_key`] over the key's
/// algorithm and payload, or [`AccountIdBytes::multisig`] over the policy's
/// version, threshold and members in their stored order.
///
/// This is the ID that `AccountId::new` and `AccountId::new_multisig` give
/// after the flip, and the one a wallet computes from the keys it holds. It
/// never goes through `AccountId`, which embeds its controller until the
/// flip, so the result is the same before and after it.
///
/// # Errors
///
/// [`CommitmentInputError`] when the controller breaks a shape rule of section
/// 3.2 (a key longer than 65,535 bytes, a policy without members or out of
/// canonical order). A controller the predecessor decoder accepted never does.
pub fn commitment_of_controller(
    controller: &AccountController,
) -> Result<AccountIdBytes, CommitmentInputError> {
    match controller {
        AccountController::Single(key) => {
            let (algorithm, payload) = key.to_bytes();
            AccountIdBytes::single_key(algorithm, payload)
        }
        AccountController::Multisig(policy) => {
            let members: Vec<CommitmentMember<'_>> = policy
                .members()
                .iter()
                .map(|member| {
                    let (algorithm, payload) = member.public_key().to_bytes();
                    CommitmentMember::new(algorithm, payload, member.weight())
                })
                .collect();
            AccountIdBytes::multisig(policy.version(), policy.threshold(), &members)
        }
    }
}

/// Read a retired I105 literal as the claim path reads
/// `sora_nexus_claim_recipient` before the cutover (`iroha_core` `block.rs`
/// `parse_account_literal_with_world`, a literal without `@`): decode it for
/// `chain_discriminant`, validate its controller, then require its canonical
/// spelling. Returns the retired ID bytes.
///
/// # Errors
///
/// The predecessor decoder's refusal, in the claim path's order; a
/// non-canonical spelling gives
/// [`PredecessorAddressError::UnsupportedAddressFormat`].
pub fn decode_retired_literal(
    literal: &str,
    chain_discriminant: u16,
) -> Result<Vec<u8>, PredecessorAddressError> {
    let (_, bytes) = predecessor_decode_i105(literal, Some(chain_discriminant))?;
    let retired = predecessor_id_bytes(&predecessor_controller(&bytes)?)?;
    if predecessor_i105(&retired, chain_discriminant) != literal {
        return Err(PredecessorAddressError::UnsupportedAddressFormat);
    }
    Ok(retired)
}

/// The controller a retired ID carries, which its controller record holds
/// after adoption (section 9.3.1, step 3).
///
/// # Errors
///
/// The predecessor decoder's refusal.
pub fn retired_controller(retired: &[u8]) -> Result<AccountController, PredecessorAddressError> {
    predecessor_controller(retired)
}

/// The retired I105 literal of retired ID bytes, for the table `T`.
///
/// # Errors
///
/// The predecessor decoder's refusal.
pub fn retired_literal(
    retired: &[u8],
    chain_discriminant: u16,
) -> Result<String, PredecessorAddressError> {
    let canonical = predecessor_id_bytes(&predecessor_controller(retired)?)?;
    Ok(predecessor_i105(&canonical, chain_discriminant))
}

/// The retired ID of a single Ed25519 key: `0x02 · 0x00 · curve 0x01 · 32 ·
/// key`, which `AccountId::new(key)` encoded to before the cutover.
#[must_use]
pub fn retired_ed25519_id(key: &[u8; 32]) -> Vec<u8> {
    let mut retired = Vec::with_capacity(4 + key.len());
    retired.extend_from_slice(&[
        PREDECESSOR_SINGLE_KEY_HEADER,
        RETIRED_SINGLE_KEY_TAG,
        CurveId::from_algorithm(Algorithm::Ed25519).as_u8(),
        ED25519_KEY_LEN,
    ]);
    retired.extend_from_slice(key);
    retired
}

/// How the predecessor derived an account of the derived table `D` (section
/// 9.3.2, the "old ID").
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PredecessorDerivation {
    /// `AccountId::new(derive_non_signing_ed25519_public_key(domain, fields))`
    /// before the cutover ([`predecessor_non_signing_key`]), with the fields as
    /// the predecessor encoded them.
    NonSigningKey(Vec<Vec<u8>>),
    /// The contract subject: the hash-to-point key of the contract address
    /// (`ContractAddress::subject_id` before the cutover,
    /// [`predecessor_contract_subject_key`]). Only for
    /// [`protocol_domains::CONTRACT_SUBJECT`].
    ContractSubject(ContractAddress),
}

impl PredecessorDerivation {
    /// The retired ID the predecessor derived under `domain`.
    #[must_use]
    pub fn retired_id(&self, domain: ProtocolDomain) -> Vec<u8> {
        let key = match self {
            Self::NonSigningKey(fields) => {
                let fields: Vec<&[u8]> = fields.iter().map(Vec::as_slice).collect();
                predecessor_non_signing_key(domain.as_bytes(), &fields)
            }
            Self::ContractSubject(address) => predecessor_contract_subject_key(address),
        };
        retired_ed25519_id(&key)
    }
}

/// One account of the derived table `D`, as the import enumerates it from a
/// row of State at `H` or from a code constant (section 9.3.2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DerivedRow {
    /// The registered domain the account is derived under.
    pub domain: ProtocolDomain,
    /// How the predecessor derived it.
    pub predecessor: PredecessorDerivation,
    /// The fields that the adoption release's owner function reads from the
    /// imported row, in order. They differ from the predecessor's where a field
    /// is a Norito encoding, an account (`encode_canonical(R(operations))`) or
    /// a contract subject.
    pub fields: Vec<Vec<u8>>,
    /// The derived account the row stores (`custody`, `custody_account_id`,
    /// `subject`), as retired ID bytes; `None` for a candidate of a domain with
    /// no State source.
    pub stored: Option<Vec<u8>>,
}

/// An entry of the derived table `D`: the protocol ID an old ID maps to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DerivedEntry {
    /// The domain.
    pub domain: ProtocolDomain,
    /// The adoption release's fields.
    pub fields: Vec<Vec<u8>>,
    /// `AccountIdBytes::protocol(domain, fields)`.
    pub new_id: AccountIdBytes,
}

/// A reason the import refuses adoption (sections 9.3.1, step 4, and 9.3.2).
#[derive(Clone, Debug, Error)]
pub enum RekeyRefusal {
    /// An old ID's controller fails the validation of section 3.2.
    #[error("account {} is refused by the predecessor decoder: {error}", hex::encode(.retired))]
    Controller {
        /// The retired ID bytes.
        retired: Vec<u8>,
        /// The predecessor decoder's refusal.
        error: PredecessorAddressError,
    },
    /// An owner cannot recover from State the derivation fields of an account
    /// it derived (open item 14). Reported by the import, which knows the
    /// sources.
    #[error("the derivation fields of {} accounts are not in State", domain_text(.domain))]
    UnrecoverableFields {
        /// The domain.
        domain: ProtocolDomain,
    },
    /// The domain is not a production domain: test-only domains have no `D`
    /// entry.
    #[error("{} is not a production protocol domain", domain_text(.domain))]
    UnregisteredDomain {
        /// The domain.
        domain: ProtocolDomain,
    },
    /// A contract-subject derivation under another domain, or another
    /// derivation under the contract-subject domain.
    #[error("the predecessor derivation does not belong to {}", domain_text(.domain))]
    DerivationDomainMismatch {
        /// The domain.
        domain: ProtocolDomain,
    },
    /// A row's stored derived account differs from the old ID derived from
    /// its fields.
    #[error(
        "the stored {} account {} is not the account {} derived from the row's fields",
        domain_text(.domain),
        hex::encode(.stored),
        hex::encode(.derived)
    )]
    StoredAccountMismatch {
        /// The domain.
        domain: ProtocolDomain,
        /// The account the row stores.
        stored: Vec<u8>,
        /// The account the predecessor derives from the row's fields.
        derived: Vec<u8>,
    },
    /// An owner enumerates one old ID with two different field sets.
    #[error(
        "derived account {} is enumerated with two different field sets",
        hex::encode(.retired)
    )]
    DerivedConflict {
        /// The old ID.
        retired: Vec<u8>,
    },
    /// Two old IDs map to one new ID: `R` is not injective over State.
    #[error(
        "accounts {} and {} both map to {new_id:?}",
        hex::encode(.first),
        hex::encode(.second)
    )]
    Collision {
        /// The new ID.
        new_id: AccountIdBytes,
        /// The first old ID.
        first: Vec<u8>,
        /// The second old ID.
        second: Vec<u8>,
    },
    /// One keyed table names the same old key twice.
    #[error("account {} keys two rows of one table", hex::encode(.retired))]
    DuplicateKey {
        /// The old ID.
        retired: Vec<u8>,
    },
    /// A multisig account's policy encodes above
    /// [`MULTISIG_POLICY_MAX_ENCODED_BYTES_V1`]: it is not imported (section
    /// 9.3.3, I6; open item 45).
    #[error(
        "multisig account {} has a policy of {encoded_len} encoded bytes, above {bound}",
        hex::encode(.retired),
        bound = MULTISIG_POLICY_MAX_ENCODED_BYTES_V1
    )]
    OversizePolicy {
        /// The old ID.
        retired: Vec<u8>,
        /// The policy's canonical Norito length.
        encoded_len: usize,
    },
    /// A store names an account that the account table does not hold: the
    /// table was not built from every ID in State.
    #[error("account {} is not in the account table", hex::encode(.retired))]
    NotInAccountTable {
        /// The old ID.
        retired: Vec<u8>,
    },
}

impl RekeyRefusal {
    /// The old ID a refusal names first; empty for a refusal about a domain.
    fn subject(&self) -> &[u8] {
        match self {
            Self::Controller { retired, .. }
            | Self::DerivedConflict { retired }
            | Self::DuplicateKey { retired }
            | Self::OversizePolicy { retired, .. }
            | Self::NotInAccountTable { retired } => retired,
            Self::StoredAccountMismatch { stored, .. } => stored,
            Self::Collision { first, .. } => first,
            Self::UnrecoverableFields { .. }
            | Self::UnregisteredDomain { .. }
            | Self::DerivationDomainMismatch { .. } => &[],
        }
    }
}

/// Put refusals in the order the import lists them, which does not depend on
/// the order of its input: by the old ID each names, then by its text.
fn sort_refusals(refusals: &mut [RekeyRefusal]) {
    refusals.sort_by_cached_key(|refusal| (refusal.subject().to_vec(), refusal.to_string()));
}

fn domain_text(domain: &ProtocolDomain) -> std::borrow::Cow<'static, str> {
    String::from_utf8_lossy(domain.as_bytes())
}

/// One account row of the table `T` (section 9.3.2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RekeyTableRow {
    /// The old ID bytes.
    pub retired: Vec<u8>,
    /// The old literal.
    pub retired_i105: String,
    /// The new ID.
    pub new_id: AccountIdBytes,
    /// The new literal.
    pub new_i105: String,
    /// The new ID's class: [`AccountClass::Protocol`] exactly for a derived
    /// account.
    pub class: AccountClass,
    /// For a derived account: its domain (which names its owner) and fields.
    pub derived: Option<DerivedEntry>,
}

/// `R` with its derived table `D` (section 9.3.2).
///
/// Built once from State at `H`: first every derived account, then the other
/// IDs map through [`rekey_controller_id`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AdoptionRekey {
    derived: BTreeMap<Vec<u8>, DerivedEntry>,
}

impl AdoptionRekey {
    /// `R` with an empty `D`.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Enter the account that `row` derives in `D`, returning its old ID.
    ///
    /// # Errors
    ///
    /// [`RekeyRefusal::UnregisteredDomain`] for a domain outside
    /// [`protocol_domains::ALL`]; [`RekeyRefusal::DerivationDomainMismatch`]
    /// when the derivation does not belong to the domain;
    /// [`RekeyRefusal::StoredAccountMismatch`] when the row stores another
    /// account than the one derived from its fields;
    /// [`RekeyRefusal::DerivedConflict`] when the old ID is already in `D` with
    /// another domain or other fields.
    pub fn insert_derived(&mut self, row: DerivedRow) -> Result<Vec<u8>, RekeyRefusal> {
        let DerivedRow {
            domain,
            predecessor,
            fields,
            stored,
        } = row;
        if !protocol_domains::ALL.contains(&domain) {
            return Err(RekeyRefusal::UnregisteredDomain { domain });
        }
        let is_subject_domain = domain == protocol_domains::CONTRACT_SUBJECT;
        let is_subject_derivation =
            matches!(predecessor, PredecessorDerivation::ContractSubject(_));
        if is_subject_domain != is_subject_derivation {
            return Err(RekeyRefusal::DerivationDomainMismatch { domain });
        }
        let retired = predecessor.retired_id(domain);
        if let Some(stored) = stored
            && stored != retired
        {
            return Err(RekeyRefusal::StoredAccountMismatch {
                domain,
                stored,
                derived: retired,
            });
        }
        let field_slices: Vec<&[u8]> = fields.iter().map(Vec::as_slice).collect();
        let entry = DerivedEntry {
            domain,
            new_id: AccountIdBytes::protocol(domain, &field_slices),
            fields,
        };
        match self.derived.get(&retired) {
            Some(existing) if *existing == entry => {}
            Some(_) => return Err(RekeyRefusal::DerivedConflict { retired }),
            None => {
                self.derived.insert(retired.clone(), entry);
            }
        }
        Ok(retired)
    }

    /// Enter a candidate of a domain with no State source (profile custody,
    /// keyless roles, SCCP route escrows) when its old ID occurs in State.
    /// Returns whether it was entered.
    ///
    /// # Errors
    ///
    /// As [`Self::insert_derived`].
    pub fn insert_candidate(
        &mut self,
        row: DerivedRow,
        ids_in_state: &BTreeSet<Vec<u8>>,
    ) -> Result<bool, RekeyRefusal> {
        if !ids_in_state.contains(&row.predecessor.retired_id(row.domain)) {
            return Ok(false);
        }
        self.insert_derived(row).map(|_| true)
    }

    /// The `D` entry of an old ID.
    #[must_use]
    pub fn derived_entry(&self, retired: &[u8]) -> Option<&DerivedEntry> {
        self.derived.get(retired)
    }

    /// `R`: the `D` entry first, otherwise [`rekey_controller_id`].
    ///
    /// # Errors
    ///
    /// As [`rekey_controller_id`].
    pub fn rekey(&self, retired: &[u8]) -> Result<AccountIdBytes, PredecessorAddressError> {
        match self.derived.get(retired) {
            Some(entry) => Ok(entry.new_id),
            None => rekey_controller_id(retired),
        }
    }

    /// Build the injective mapping for all XOR holders, applied mint
    /// destinations and resolved version 1 recipients, including those with
    /// no current balance. Repeated subjects share a row. Rows are ordered by
    /// the new ID and use the literals of `chain_discriminant`.
    ///
    /// A multisig policy is measured before its literal is rendered, so an
    /// oversize policy costs no quadratic conversion.
    ///
    /// # Errors
    ///
    /// Every refusal, in the order of [`RekeyRefusal`]'s old IDs: a policy
    /// above [`MULTISIG_POLICY_MAX_ENCODED_BYTES_V1`] (listed with its length), an
    /// ID that `R` refuses, and two IDs that map to one.
    pub fn account_table(
        &self,
        ids_in_state: impl IntoIterator<Item = Vec<u8>>,
        chain_discriminant: u16,
    ) -> Result<AccountTable, Vec<RekeyRefusal>> {
        let ids: BTreeSet<Vec<u8>> = ids_in_state.into_iter().collect();
        let mut by_new: BTreeMap<AccountIdBytes, Vec<u8>> = BTreeMap::new();
        let mut refusals = Vec::new();
        for retired in ids {
            match self.rekey(&retired) {
                // The canonical policy constructor reports its exact payload
                // length before constructing an oversized controller.
                Err(PredecessorAddressError::InvalidMultisigPolicy(
                    MultisigPolicyError::PolicyTooLarge { encoded_bytes, .. },
                )) => refusals.push(RekeyRefusal::OversizePolicy {
                    retired,
                    encoded_len: encoded_bytes,
                }),
                Err(error) => refusals.push(RekeyRefusal::Controller { retired, error }),
                Ok(new_id) => match by_new.entry(new_id) {
                    Entry::Occupied(occupied) => refusals.push(RekeyRefusal::Collision {
                        new_id,
                        first: occupied.get().clone(),
                        second: retired,
                    }),
                    Entry::Vacant(vacant) => {
                        vacant.insert(retired);
                    }
                },
            }
        }
        if !refusals.is_empty() {
            sort_refusals(&mut refusals);
            return Err(refusals);
        }
        let mut table = AccountTable::default();
        for (new_id, retired) in by_new {
            match retired_literal(&retired, chain_discriminant) {
                Ok(retired_i105) => {
                    table.by_retired.insert(retired.clone(), new_id);
                    table.rows.push(RekeyTableRow {
                        retired_i105,
                        new_id,
                        new_i105: new_id.to_i105(chain_discriminant),
                        class: new_id.class(),
                        derived: self.derived.get(&retired).cloned(),
                        retired,
                    });
                }
                Err(error) => refusals.push(RekeyRefusal::Controller { retired, error }),
            }
        }
        if refusals.is_empty() {
            Ok(table)
        } else {
            sort_refusals(&mut refusals);
            Err(refusals)
        }
    }
}

/// The checked account mapping shared by holdings and claim rights.
/// Every subject maps once. An unknown account or oversized policy blocks import.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccountTable {
    by_retired: BTreeMap<Vec<u8>, AccountIdBytes>,
    rows: Vec<RekeyTableRow>,
}

impl AccountTable {
    /// The rows of the table `T`, in new ID order.
    #[must_use]
    pub fn rows(&self) -> &[RekeyTableRow] {
        &self.rows
    }

    /// Look up a holder or claim destination in the checked mapping.
    ///
    /// # Errors
    ///
    /// [`RekeyRefusal::NotInAccountTable`] for an ID the table lacks.
    pub fn new_id(&self, retired: &[u8]) -> Result<AccountIdBytes, RekeyRefusal> {
        self.by_retired
            .get(retired)
            .copied()
            .ok_or_else(|| RekeyRefusal::NotInAccountTable {
                retired: retired.to_vec(),
            })
    }

    /// Map a table keyed by account and rebuild it in the new key order
    /// (section 9.3.3, I1; section 7.2). `map_value` maps each value: the
    /// checkpoint reader enumerates the account fields nested in it and maps
    /// each with [`Self::new_id`]; a value with none returns it unchanged.
    ///
    /// # Errors
    ///
    /// Every refusal, in a fixed order: a key the table lacks, a key that
    /// repeats, and every refusal of `map_value`.
    pub fn rekey_account_keyed<V, W>(
        &self,
        rows: impl IntoIterator<Item = (Vec<u8>, V)>,
        map_value: impl FnMut(V) -> Result<W, Vec<RekeyRefusal>>,
    ) -> Result<BTreeMap<AccountIdBytes, W>, Vec<RekeyRefusal>> {
        self.rekey_account_part_keyed(
            rows.into_iter()
                .map(|(retired, value)| ((retired, ()), value)),
            map_value,
        )
        .map(|rows| {
            rows.into_iter()
                .map(|((id, ()), value)| (id, value))
                .collect()
        })
    }

    /// Map a table keyed by an account and another part, for example an asset
    /// ID's definition and scope (section 9.3.3, I2), and rebuild it in the
    /// new key order. The other part keeps its value; the value goes through
    /// `map_value` as in [`Self::rekey_account_keyed`].
    ///
    /// # Errors
    ///
    /// As [`Self::rekey_account_keyed`].
    pub fn rekey_account_part_keyed<P: Ord, V, W>(
        &self,
        rows: impl IntoIterator<Item = ((Vec<u8>, P), V)>,
        mut map_value: impl FnMut(V) -> Result<W, Vec<RekeyRefusal>>,
    ) -> Result<BTreeMap<(AccountIdBytes, P), W>, Vec<RekeyRefusal>> {
        let mut rebuilt: BTreeMap<(AccountIdBytes, P), (Vec<u8>, W)> = BTreeMap::new();
        let mut refusals = Vec::new();
        for ((retired, part), value) in rows {
            let new_id = match self.new_id(&retired) {
                Ok(new_id) => new_id,
                Err(refusal) => {
                    refusals.push(refusal);
                    continue;
                }
            };
            let value = match map_value(value) {
                Ok(value) => value,
                Err(mut more) => {
                    refusals.append(&mut more);
                    continue;
                }
            };
            match rebuilt.entry((new_id, part)) {
                Entry::Occupied(occupied) if occupied.get().0 == retired => {
                    refusals.push(RekeyRefusal::DuplicateKey { retired });
                }
                // The table is injective, so two old keys never meet here.
                Entry::Occupied(occupied) => refusals.push(RekeyRefusal::Collision {
                    new_id,
                    first: occupied.get().0.clone(),
                    second: retired,
                }),
                Entry::Vacant(vacant) => {
                    vacant.insert((retired, value));
                }
            }
        }
        if refusals.is_empty() {
            Ok(rebuilt
                .into_iter()
                .map(|(key, (_, value))| (key, value))
                .collect())
        } else {
            sort_refusals(&mut refusals);
            Err(refusals)
        }
    }
}
