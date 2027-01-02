//! Solana light client (`specs/sccp_solana.md` §5).
//!
//! **Stored set:** the validators whose stake counts in one epoch (the set id), with their BLS
//! keys and stakes. The epoch of a slot follows from the profile's compiled schedule.
//!
//! **Finality:** a block is final when validators with at least 80% of the stake sign one
//! notarization of its block id, or when at least 60% sign a notarization and at least 60% a
//! finalization of its slot. An aggregate may name signers outside the stored set, whose key
//! differs from the recorded one: each proves possession of its key, unless the set of the epoch
//! before holds it, and its stake counts zero.
//!
//! **Block:** a certificate, at most 32 parent links down to an older block, and the footer of
//! that block with its leader's clock, which validators bound against the parent's.
//!
//! **Proof:** Solana commits to no event or receipt. The SCCP program records each event in an
//! account of its own, and creates, only for a recorded event, a nonce account at an address
//! derived from the event (a *witness*). A block that spends the nonce of that account shows that
//! the account exists, because validators refuse a block with an invalid nonce transaction. The
//! proof opens such a transaction in the block. It rests on that rule: a profile's
//! `supported_until_ms` must end before any Solana release that relaxes it (§5.3).
//!
//! **Advance:** a newer finalized block, or the validator set of the next epoch. The program
//! records the set during the epoch before, so the validators that it replaces certify it.
//!
//! **Equivocation:** two finalized blocks of one slot.

use core::fmt;

use iroha_crypto::{
    bls_pop_verify_possession, ethereum_bls_pop_fast_aggregate_verify as verify_aggregate,
};
use iroha_data_model::{
    bridge::SccpNetworkV1,
    sccp::{
        inbound::SccpSourceLocatorV1,
        light_client::{
            SccpLcEquivocationFreezeV1, SccpLcFreezeReasonV1, SccpLcHeadV1, SccpLcPointV1,
            SccpLightClientParamsV1, SccpLightClientV1,
        },
        outbound::SccpVoidKindV1,
    },
};

#[cfg(test)]
use super::state::{SccpLcInitialStateV1, SccpLcPurgeV1, state_hash};
use super::{
    SccpLcConflictV1, SccpLcError, SccpVerifierWorkV1,
    prepared::{LcMemory, LcSetOwner, SccpLcAttemptErrorV1, SccpNativeEventV1, SccpSourceSenderV1},
    profile::{
        MAX_SOURCE_FUTURE_MS, SOLANA_MAX_EXTRA_SIGNERS, SOLANA_MAX_PARENT_LINKS,
        SOLANA_MAX_VALIDATORS, SolanaChainProfileV1,
    },
    proof::{SccpLcSetDataV1, SccpNormalizedEventV1, SccpSourceEmitterV1, SccpVerifiedProofV1},
    set_ref::{SetFrameRef, SolanaEpochRef},
    state::{
        SccpLcConsensusSetRefV1, SccpLcDeltaV1, SccpLcStateView, SccpLcSupersessionV1,
        is_set_fresh, writer::DeltaWriter,
    },
};
use crate::{
    native_memory::Buffer,
    solana_native::{
        DataShred, SHREDS_PER_SET, footer_time, header_parent, nonce_of, opens_parent, opens_set,
        program_address, set_root, set_root_of, shred_leaf, transaction_at,
    },
    v1::{
        constants::{CODEC_SOLANA_ACCOUNT32, MAX_VOID_FROZEN_RANGE_SOLANA},
        hashes::{keccak256, payload_hash},
        network::tag,
        payload::SccpTransferPayloadRefV1,
    },
};

/// Bytes of a validator in [`SolanaEpochV1::validators`]: BLS key and big-endian stake.
pub const SOLANA_VALIDATOR_BYTES: usize = 48 + 8;
/// Bytes of a staked vote account in [`SolanaSetHandoverV1::accounts`]: its address, node
/// identity, BLS key and big-endian stake. An account without a BLS key has zeros for the node
/// and the key. One in a format that the SCCP program does not know has the key [`UNREADABLE_KEY`].
pub const SOLANA_ACCOUNT_BYTES: usize = 32 + 32 + SOLANA_VALIDATOR_BYTES;
/// Stands for the key of a vote account that the SCCP program could not read. It is no point of
/// the curve, so nobody signs with it, but its stake counts in the total.
pub(crate) const UNREADABLE_KEY: [u8; 48] = [0xff; 48];

// ---------------------------------------------------------------------------------------------
// Frames
// ---------------------------------------------------------------------------------------------

/// The validators whose votes count in one epoch.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
    norito::derive::JsonSerialize,
    norito::derive::JsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_sccp::light_client::solana::SolanaEpochV1")]
pub struct SolanaEpochV1 {
    /// Epoch (the set id).
    #[norito(with = "crate::json_utils::u64_string")]
    pub epoch: u64,
    /// The program whose validator-set events hand over to the next epoch.
    #[norito(with = "crate::json_utils::hex32")]
    pub set_program: [u8; 32],
    /// Shred version of the cluster, which every vote signs.
    pub shred_version: u16,
    /// [`SOLANA_VALIDATOR_BYTES`] for each validator. Certificates name validators by their
    /// position here.
    #[norito(with = "crate::json_utils::bytes_hex")]
    pub validators: Vec<u8>,
}

/// A signer whose key is not the recorded one. Its stake counts zero, but its signature is part
/// of the aggregate.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
    norito::derive::JsonSerialize,
    norito::derive::JsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_sccp::light_client::solana::SolanaExtraSignerV1")]
pub struct SolanaExtraSignerV1 {
    /// Vote account.
    #[norito(with = "crate::json_utils::hex32")]
    pub vote: [u8; 32],
    /// Its 48-byte compressed BLS12-381 key.
    #[norito(with = "crate::json_utils::bytes_hex")]
    pub key: Vec<u8>,
    /// The 96-byte proof of possession that the vote program checked, or nothing for a key that the
    /// stored set of the epoch before holds.
    #[norito(with = "crate::json_utils::bytes_hex")]
    pub possession: Vec<u8>,
}

/// An aggregate signature over one vote.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
    norito::derive::JsonSerialize,
    norito::derive::JsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_sccp::light_client::solana::SolanaAggregateV1")]
pub struct SolanaAggregateV1 {
    /// 96-byte compressed BLS12-381 signature.
    #[norito(with = "crate::json_utils::bytes_hex")]
    pub signature: Vec<u8>,
    /// One bit for each validator of the stored set and then for each
    /// [extra signer](SolanaCertificateV1::extra), lowest bit first.
    #[norito(with = "crate::json_utils::bytes_hex")]
    pub signers: Vec<u8>,
}

/// The votes that finalize a block.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
    norito::derive::JsonSerialize,
    norito::derive::JsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(tag = "kind", content = "votes", rename_all = "snake_case")]
#[norito_schema(name = "iroha_sccp::light_client::solana::SolanaVotesV1")]
pub enum SolanaVotesV1 {
    /// Notarizations of at least 80% of the stake.
    Fast(SolanaAggregateV1),
    /// Notarizations and finalizations of at least 60% each.
    Slow(SolanaSlowVotesV1),
}

/// The two rounds of a slowly finalized block.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
    norito::derive::JsonSerialize,
    norito::derive::JsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_sccp::light_client::solana::SolanaSlowVotesV1")]
pub struct SolanaSlowVotesV1 {
    /// Votes for the block.
    pub notarize: SolanaAggregateV1,
    /// Votes to finalize its slot.
    pub finalize: SolanaAggregateV1,
}

/// A finalized block.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
    norito::derive::JsonSerialize,
    norito::derive::JsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_sccp::light_client::solana::SolanaCertificateV1")]
pub struct SolanaCertificateV1 {
    /// Slot of the block.
    #[norito(with = "crate::json_utils::u64_string")]
    pub slot: u64,
    /// Block id.
    #[norito(with = "crate::json_utils::hex32")]
    pub block_id: [u8; 32],
    /// Its votes.
    pub votes: SolanaVotesV1,
    /// Signers with other keys than the recorded ones.
    pub extra: Vec<SolanaExtraSignerV1>,
}

/// The last leaf of a block id: the parent of the block and the number of its FEC sets.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
    norito::derive::JsonSerialize,
    norito::derive::JsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_sccp::light_client::solana::SolanaParentLinkV1")]
pub struct SolanaParentLinkV1 {
    /// Slot of the parent.
    #[norito(with = "crate::json_utils::u64_string")]
    pub parent_slot: u64,
    /// Block id of the parent.
    #[norito(with = "crate::json_utils::hex32")]
    pub parent_id: [u8; 32],
    /// FEC sets of the block.
    pub set_count: u32,
    /// 20-byte siblings up to the block id.
    #[norito(with = "crate::json_utils::bytes_hex")]
    pub path: Vec<u8>,
}

/// One data shred of a block.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
    norito::derive::JsonSerialize,
    norito::derive::JsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_sccp::light_client::solana::SolanaShredV1")]
pub struct SolanaShredV1 {
    /// The bytes that its Merkle leaf covers.
    #[norito(with = "crate::json_utils::bytes_hex")]
    pub signed: Vec<u8>,
    /// 20-byte siblings up to the root of its FEC set.
    #[norito(with = "crate::json_utils::bytes_hex")]
    pub proof: Vec<u8>,
    /// 20-byte siblings from that root up to the block id.
    #[norito(with = "crate::json_utils::bytes_hex")]
    pub path: Vec<u8>,
}

/// The footer of a block, which carries its leader's clock.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
    norito::derive::JsonSerialize,
    norito::derive::JsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_sccp::light_client::solana::SolanaFooterV1")]
pub struct SolanaFooterV1 {
    /// The shred before the footer. It ends a component, so the footer starts one.
    pub before: SolanaShredV1,
    /// First shred of the footer.
    pub first: SolanaShredV1,
}

/// A finalized block, or one of its near ancestors, and its time.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
    norito::derive::JsonSerialize,
    norito::derive::JsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_sccp::light_client::solana::SolanaBlockProofV1")]
pub struct SolanaBlockProofV1 {
    /// Certificate of the proven block or of a descendant.
    pub certificate: SolanaCertificateV1,
    /// One link for each block from the certified one down to the proven one.
    pub links: Vec<SolanaParentLinkV1>,
    /// First shred of the proven block, naming its parent.
    pub header: SolanaShredV1,
    /// Footer of the proven block.
    pub footer: SolanaFooterV1,
}

/// All data shreds of one FEC set.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
    norito::derive::JsonSerialize,
    norito::derive::JsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_sccp::light_client::solana::SolanaFecSetV1")]
pub struct SolanaFecSetV1 {
    /// The covered bytes of its 32 data shreds, which have one length.
    #[norito(with = "crate::json_utils::bytes_hex")]
    pub shreds: Vec<u8>,
    /// First 20 bytes of the node over its coding shreds.
    #[norito(with = "crate::json_utils::bytes_hex")]
    pub coding: Vec<u8>,
    /// 20-byte siblings from its root up to the block id.
    #[norito(with = "crate::json_utils::bytes_hex")]
    pub path: Vec<u8>,
}

/// Solana source proof: a transaction that spends the nonce of an event's witness account.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
    norito::derive::JsonSerialize,
    norito::derive::JsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_sccp::light_client::solana::SolanaSourceProofV1")]
pub struct SolanaSourceProofV1 {
    /// The block that holds the transaction.
    pub block: SolanaBlockProofV1,
    /// The shred before the entry batch.
    pub before: SolanaShredV1,
    /// FEC sets from the start of the entry batch through the transaction.
    pub batch: Vec<SolanaFecSetV1>,
    /// Entry of the batch.
    pub entry: u32,
    /// Transaction of the entry.
    pub transaction: u32,
    /// The SCCP program.
    #[norito(with = "crate::json_utils::hex32")]
    pub program: [u8; 32],
    /// The bridge account that recorded the event, or zeros for a validator set.
    #[norito(with = "crate::json_utils::hex32")]
    pub bridge: [u8; 32],
    /// Kind byte and body of the event.
    #[norito(with = "crate::json_utils::bytes_hex")]
    pub event: Vec<u8>,
    /// Nonce authority of the witness account.
    #[norito(with = "crate::json_utils::hex32")]
    pub authority: [u8; 32],
    /// Bump seed of the witness address.
    pub bump: u8,
    /// The blockhash from which the spent nonce derives.
    #[norito(with = "crate::json_utils::hex32")]
    pub nonce_preimage: [u8; 32],
}

/// The validator set of the next epoch.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
    norito::derive::JsonSerialize,
    norito::derive::JsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_sccp::light_client::solana::SolanaSetHandoverV1")]
pub struct SolanaSetHandoverV1 {
    /// Proof of the set program's event.
    pub proof: SolanaSourceProofV1,
    /// [`SOLANA_ACCOUNT_BYTES`] for each staked vote account, in ascending order of addresses.
    #[norito(with = "crate::json_utils::bytes_hex")]
    pub accounts: Vec<u8>,
}

/// Solana light-client advance.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
    norito::derive::JsonSerialize,
    norito::derive::JsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(tag = "kind", content = "value", rename_all = "snake_case")]
#[norito_schema(name = "iroha_sccp::light_client::solana::SolanaLcAdvanceV1")]
#[allow(
    clippy::large_enum_variant,
    reason = "consensus wire type: Norito encodes `Box<T>` as a length-prefixed owned payload, so boxing a variant would change the canonical frame"
)]
pub enum SolanaLcAdvanceV1 {
    /// A newer finalized block.
    Finalized(SolanaBlockProofV1),
    /// The validator set of the next epoch.
    Handover(SolanaSetHandoverV1),
}

/// One Solana equivocation record.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
    norito::derive::JsonSerialize,
    norito::derive::JsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_sccp::light_client::solana::SolanaLcEvidenceV1")]
pub struct SolanaLcEvidenceV1 {
    /// A finalized block.
    pub certificate: SolanaCertificateV1,
}

/// Solana weak-subjectivity bootstrap (`SccpLcBootstrapV1.bytes`): a trusted validator set and a
/// block that it certified.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
    norito::derive::JsonSerialize,
    norito::derive::JsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_sccp::light_client::solana::SolanaLcBootstrapV1")]
pub struct SolanaLcBootstrapV1 {
    /// Validators of the block's epoch.
    pub set: SolanaEpochV1,
    /// A recent finalized block.
    pub block: SolanaBlockProofV1,
}

// ---------------------------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------------------------

/// Solana-specific verification failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SolanaLcError {
    /// A block is later than the compiled `supported_until`.
    UnsupportedFork {
        /// Block time (ms).
        time_ms: u64,
    },
    /// A slot is before the first epoch of regular length.
    UnsupportedSlot {
        /// Slot.
        slot: u64,
    },
    /// A stored set does not decode as the Solana set of its epoch.
    MalformedStoredSet {
        /// Set id.
        set_id: u64,
    },
    /// An aggregate names no such validators, or an extra signer does not hold its key.
    InvalidSigners,
    /// An aggregate signature does not verify.
    InvalidAggregateSignature,
    /// The signers hold too little stake to finalize a block.
    InsufficientStake {
        /// Percent of the stake that the vote needs.
        required_percent: u8,
    },
    /// A parent link does not open the block above it.
    BrokenAncestry {
        /// Index of the offending link.
        index: usize,
    },
    /// A shred is malformed or not the named part of the block.
    InvalidShred,
    /// The header or footer is missing, or the leader replaced the parent within the block, which
    /// discards transactions before the change.
    InvalidMarker,
    /// The batch holds no such transaction, or a transaction of an unknown format before it.
    InvalidTransaction,
    /// The transaction does not spend the nonce of the event's witness account.
    WitnessMismatch,
    /// The event is malformed or not of a kind that this call accepts.
    MalformedEvent,
    /// The accounts are not the validator set that the event names.
    InvalidSet,
    /// The set is neither stored nor the one after the newest stored set.
    NotNextSet {
        /// Epoch of the set.
        epoch: u64,
    },
    /// Local memory for verification is exhausted.
    ResourceLimit,
}

impl fmt::Display for SolanaLcError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedFork { time_ms } => write!(
                formatter,
                "block time {time_ms} ms is after the compiled Solana supported_until"
            ),
            Self::UnsupportedSlot { slot } => {
                write!(formatter, "slot {slot} is before the first regular epoch")
            }
            Self::MalformedStoredSet { set_id } => {
                write!(
                    formatter,
                    "stored set {set_id} is not a Solana validator set"
                )
            }
            Self::InvalidSigners => formatter.write_str("invalid signers of a Solana vote"),
            Self::InvalidAggregateSignature => {
                formatter.write_str("invalid aggregate signature of a Solana vote")
            }
            Self::InsufficientStake { required_percent } => write!(
                formatter,
                "the signers hold less than {required_percent}% of the stake"
            ),
            Self::BrokenAncestry { index } => {
                write!(formatter, "parent link {index} does not open its block")
            }
            Self::InvalidShred => formatter.write_str("a shred is not the named part of the block"),
            Self::InvalidMarker => formatter.write_str("invalid header or footer of the block"),
            Self::InvalidTransaction => {
                formatter.write_str("the entry batch holds no such transaction")
            }
            Self::WitnessMismatch => formatter
                .write_str("the transaction does not spend the nonce of the event's witness"),
            Self::MalformedEvent => formatter.write_str("malformed SCCP Solana event"),
            Self::InvalidSet => {
                formatter.write_str("the accounts are not the validator set of the event")
            }
            Self::NotNextSet { epoch } => write!(
                formatter,
                "epoch {epoch} does not follow the newest stored validator set"
            ),
            Self::ResourceLimit => formatter.write_str("local verification memory is exhausted"),
        }
    }
}

impl std::error::Error for SolanaLcError {}

impl From<SolanaLcError> for SccpLcError {
    fn from(value: SolanaLcError) -> Self {
        Self::Solana(value)
    }
}

impl From<SolanaLcError> for SccpLcAttemptErrorV1 {
    fn from(value: SolanaLcError) -> Self {
        SccpLcError::from(value).into()
    }
}

fn detached_error(error: &SccpLcAttemptErrorV1) -> SccpLcError {
    match error {
        SccpLcAttemptErrorV1::Protocol(error) => *error,
        _ => SolanaLcError::ResourceLimit.into(),
    }
}

/// Scratch backing, or the pool's original refusal.
fn backed<T>(
    memory: &LcMemory<'_>,
    buffer: Option<Buffer<T>>,
) -> Result<Buffer<T>, SccpLcAttemptErrorV1> {
    memory
        .native()
        .finish(buffer.ok_or(SolanaLcError::ResourceLimit))
        .map_err(Into::into)
}

// ---------------------------------------------------------------------------------------------
// Validator sets
// ---------------------------------------------------------------------------------------------

/// Key and stake of each validator, or `None` for bytes of another length.
fn members(validators: &[u8]) -> Option<impl ExactSizeIterator<Item = ([u8; 48], u64)> + '_> {
    let (records, rest) = validators.as_chunks::<SOLANA_VALIDATOR_BYTES>();
    rest.is_empty().then(|| {
        records.iter().map(|record| {
            let (key, stake) = record.split_at(48);
            (
                key.try_into().expect("key bytes"),
                u64::from_be_bytes(stake.try_into().expect("stake bytes")),
            )
        })
    })
}

/// Total stake of a set with 1 to [`SOLANA_MAX_VALIDATORS`] validators, all with stake.
fn total_stake(validators: &[u8]) -> Option<u64> {
    let mut members = members(validators)?;
    if !(1..=SOLANA_MAX_VALIDATORS).contains(&members.len()) {
        return None;
    }
    members.try_fold(0_u64, |total, (_, stake)| {
        (stake != 0).then_some(total)?.checked_add(stake)
    })
}

fn decode_set(
    network: SccpNetworkV1,
    set: &SccpLcConsensusSetRefV1<'_>,
    memory: &LcMemory<'_>,
) -> Result<LcSetOwner, SccpLcAttemptErrorV1> {
    let malformed = SccpLcError::from(SolanaLcError::MalformedStoredSet { set_id: set.set_id });
    let owner = memory
        .decode_set(set.set_bytes, set.set_bytes.len())
        .map_err(|error| match error {
            SccpLcAttemptErrorV1::Protocol(SccpLcError::MalformedFrame(_)) => malformed.into(),
            other => other,
        })?;
    if owner.get().network() != network
        || !matches!(owner.get(), SccpLcSetDataV1::SolanaTestnet(value) if value.epoch == set.set_id)
    {
        return Err(malformed.into());
    }
    Ok(owner)
}

fn epoch_data(owner: &LcSetOwner) -> Result<&SolanaEpochV1, SccpLcAttemptErrorV1> {
    match owner.get() {
        SccpLcSetDataV1::SolanaTestnet(epoch) => Ok(epoch),
        _ => Err(SccpLcAttemptErrorV1::Invariant("Solana set owner tag")),
    }
}

/// The accounts of a validator-set event as the validators whose votes count.
///
/// Solana ranks a validator only if it has a BLS key and shares neither the key nor its node
/// identity with another account that has one, and it measures its thresholds against the stake
/// of the ranked validators alone. A stricter total here would refuse valid certificates, a
/// laxer one would accept too few signers, so this is the same rule.
///
/// Accounts that the SCCP program could not read may be ranked. They stay in the set, so that the
/// few accounts that remain in an old format can never finalize a block alone.
fn ranked(accounts: &[u8], memory: &LcMemory<'_>) -> Result<Buffer<u8>, SccpLcAttemptErrorV1> {
    let (records, _) = accounts.as_chunks::<SOLANA_ACCOUNT_BYTES>();
    let has_key = |at: usize| records[at][64..112] != [0; 48];
    let is_read = |at: usize| records[at][64..112] != UNREADABLE_KEY;
    let mut order = backed(memory, memory.native().buffer::<usize>(records.len()))?;
    let mut ranked = 0;
    for at in (0..records.len()).filter(|at| has_key(*at)) {
        ranked += 1;
        if is_read(at) {
            order.push(at).ok_or(SolanaLcError::ResourceLimit)?;
        }
    }
    let mut shared = backed(memory, memory.native().filled(records.len(), false))?;
    mark_shared(&mut order, &mut shared, |at| &records[at][32..64]);
    mark_shared(&mut order, &mut shared, |at| &records[at][64..112]);
    let mut out = backed(
        memory,
        memory
            .native()
            .buffer::<u8>(ranked * SOLANA_VALIDATOR_BYTES),
    )?;
    for at in (0..records.len()).filter(|at| has_key(*at) && !shared[*at]) {
        out.extend_from_slice(&records[at][64..])
            .ok_or(SolanaLcError::ResourceLimit)?;
    }
    Ok(out)
}

/// Mark every record of `order` whose `field` equals another one's.
fn mark_shared<'a>(order: &mut [usize], shared: &mut [bool], field: impl Fn(usize) -> &'a [u8]) {
    order.sort_unstable_by(|a, b| field(*a).cmp(field(*b)));
    for pair in order.windows(2) {
        if field(pair[0]) == field(pair[1]) {
            shared[pair[0]] = true;
            shared[pair[1]] = true;
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Certificates
// ---------------------------------------------------------------------------------------------

/// Check that `certificate` finalizes its block under the validators of `epoch`, as the light
/// client does. The caller picks the set of the certificate's slot, and `previous`, the stored set
/// of the epoch before it.
///
/// # Errors
///
/// Returns the verifier's rejection.
pub fn check_certificate(
    epoch: &SolanaEpochV1,
    previous: Option<&SolanaEpochV1>,
    certificate: &SolanaCertificateV1,
) -> Result<(), SccpLcError> {
    verify_certificate(epoch, previous, certificate, &LcMemory::detached())
        .map_err(|error| detached_error(&error))
}

/// Whether a signer refers to the set of the epoch before for the possession of its key.
fn is_known_before(signer: &SolanaExtraSignerV1) -> bool {
    signer.possession.is_empty()
}

/// Check that `certificate` finalizes its block under the validators of `epoch`. `previous` is
/// the set of the epoch before, which only signers [known before](is_known_before) need.
fn verify_certificate(
    epoch: &SolanaEpochV1,
    previous: Option<&SolanaEpochV1>,
    certificate: &SolanaCertificateV1,
    memory: &LcMemory<'_>,
) -> Result<(), SccpLcAttemptErrorV1> {
    let slot = certificate.slot.to_le_bytes();
    let version = epoch.shred_version.to_le_bytes();
    let mut notarization = [0_u8; 43];
    notarization[0] = 1;
    notarization[1..9].copy_from_slice(&slot);
    notarization[9..41].copy_from_slice(&certificate.block_id);
    notarization[41..].copy_from_slice(&version);
    let mut finalization = [0_u8; 11];
    finalization[0] = 2;
    finalization[1..9].copy_from_slice(&slot);
    finalization[9..].copy_from_slice(&version);
    let count = certificate.extra.len();
    if count > SOLANA_MAX_EXTRA_SIGNERS {
        return Err(SccpLcError::TooManyItems {
            kind: "extra signers",
            count,
            max: SOLANA_MAX_EXTRA_SIGNERS,
        }
        .into());
    }
    // The stakes come first: they are cheap to check.
    let votes: [Option<(&SolanaAggregateV1, &[u8], u8)>; 2] = match &certificate.votes {
        SolanaVotesV1::Fast(votes) => [Some((votes, &notarization, 80)), None],
        SolanaVotesV1::Slow(votes) => [
            Some((&votes.notarize, &notarization, 60)),
            Some((&votes.finalize, &finalization, 60)),
        ],
    };
    for (votes, _, required_percent) in votes.iter().flatten() {
        check_stake(epoch, votes, count, *required_percent)?;
    }
    let mut extra = backed(memory, memory.native().buffer::<[u8; 48]>(count))?;
    for signer in &certificate.extra {
        let key = possessed_key(signer, previous).ok_or(SolanaLcError::InvalidSigners)?;
        extra.push(key).ok_or(SolanaLcError::ResourceLimit)?;
    }
    for (votes, message, _) in votes.into_iter().flatten() {
        verify_votes(epoch, votes, &extra, message, memory)?;
    }
    Ok(())
}

fn signed(votes: &SolanaAggregateV1, at: usize) -> bool {
    votes.signers[at / 8] >> (at % 8) & 1 == 1
}

/// Check that validators with `required_percent` of the stake are among the signers of `votes`,
/// which may name `extra` more.
fn check_stake(
    epoch: &SolanaEpochV1,
    votes: &SolanaAggregateV1,
    extra: usize,
    required_percent: u8,
) -> Result<(), SolanaLcError> {
    let malformed = SolanaLcError::MalformedStoredSet {
        set_id: epoch.epoch,
    };
    let total = total_stake(&epoch.validators).ok_or(malformed)?;
    let members = members(&epoch.validators).ok_or(malformed)?;
    let count = members.len() + extra;
    if votes.signers.len() != count.div_ceil(8)
        || (count..8 * votes.signers.len()).any(|at| signed(votes, at))
    {
        return Err(SolanaLcError::InvalidSigners);
    }
    let stake: u128 = members
        .enumerate()
        .filter(|(at, _)| signed(votes, *at))
        .map(|(_, (_, weight))| u128::from(weight))
        .sum();
    if stake * 100 < u128::from(total) * u128::from(required_percent) {
        return Err(SolanaLcError::InsufficientStake { required_percent });
    }
    Ok(())
}

/// Check that the signers of `votes`, which [`check_stake`] accepted, signed `message`.
fn verify_votes(
    epoch: &SolanaEpochV1,
    votes: &SolanaAggregateV1,
    extra: &[[u8; 48]],
    message: &[u8],
    memory: &LcMemory<'_>,
) -> Result<(), SccpLcAttemptErrorV1> {
    let members = members(&epoch.validators).ok_or(SolanaLcError::InvalidSigners)?;
    let count = members.len() + extra.len();
    let mut keys = backed(memory, memory.native().buffer::<[u8; 48]>(count))?;
    let every = members.map(|(key, _)| key).chain(extra.iter().copied());
    for (_, key) in every.enumerate().filter(|(at, _)| signed(votes, *at)) {
        keys.push(key).ok_or(SolanaLcError::ResourceLimit)?;
    }
    let signature = <&[u8; 96]>::try_from(votes.signature.as_slice())
        .map_err(|_| SolanaLcError::InvalidAggregateSignature)?;
    verify_aggregate(&keys, message, signature)
        .map_err(|_| SolanaLcError::InvalidAggregateSignature.into())
}

/// Whether an extra signer proves that it holds its key.
#[must_use]
pub fn holds_key(signer: &SolanaExtraSignerV1) -> bool {
    possessed_key(signer, None).is_some()
}

/// The key of an extra signer, if the signer holds it. The keys of a stored set need no proof: the
/// vote program demanded one before an account could hold the key. That also covers a validator that
/// kept its key from the epoch before until Solana fixed this one, and whose proof lies in an old
/// transaction that nobody finds any more.
fn possessed_key(
    signer: &SolanaExtraSignerV1,
    previous: Option<&SolanaEpochV1>,
) -> Option<[u8; 48]> {
    let key = <[u8; 48]>::try_from(signer.key.as_slice()).ok()?;
    if is_known_before(signer) {
        let mut known = members(&previous?.validators)?;
        return known.any(|(known, _)| known == key).then_some(key);
    }
    let possession = <[u8; 96]>::try_from(signer.possession.as_slice()).ok()?;
    let mut message = [0_u8; 9 + 32 + 48];
    message[..9].copy_from_slice(b"ALPENGLOW");
    message[9..41].copy_from_slice(&signer.vote);
    message[41..].copy_from_slice(&key);
    bls_pop_verify_possession(&key, &message, &possession)
        .is_ok()
        .then_some(key)
}

// ---------------------------------------------------------------------------------------------
// Blocks
// ---------------------------------------------------------------------------------------------

/// A finalized block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Block {
    slot: u64,
    id: [u8; 32],
    parent_slot: u64,
    parent_id: [u8; 32],
    set_count: u32,
    shred_version: u16,
    time_ms: u64,
}

impl Block {
    const fn point(&self) -> SccpLcPointV1 {
        SccpLcPointV1 {
            source_height: self.slot,
            block_hash: self.id,
            source_time_ms: self.time_ms,
        }
    }

    /// Whether `shred` is a data shred of this block in FEC set `set`, whose root is `root`.
    fn holds(&self, shred: &DataShred<'_>, root: [u8; 32], path: &[u8]) -> bool {
        shred.slot == self.slot
            && shred.shred_version == self.shred_version
            && opens_set(&self.id, self.set_count, shred.set(), root, path)
    }

    fn shred<'a>(&self, shred: &'a SolanaShredV1) -> Result<DataShred<'a>, SolanaLcError> {
        DataShred::parse(&shred.signed)
            .and_then(|data| {
                let root = set_root(shred_leaf(&shred.signed), data.index, &shred.proof)?;
                self.holds(&data, root, &shred.path).then_some(data)
            })
            .ok_or(SolanaLcError::InvalidShred)
    }

    /// Open the first shred of the component that follows the one ended by `before`.
    fn component<'a>(
        &self,
        before: &SolanaShredV1,
        first: &'a SolanaShredV1,
    ) -> Result<DataShred<'a>, SolanaLcError> {
        let before = self.shred(before)?;
        let first = self.shred(first)?;
        (before.completes && before.index.checked_add(1) == Some(first.index))
            .then_some(first)
            .ok_or(SolanaLcError::InvalidShred)
    }
}

/// Follow the links from the certified block down to the proven one and read its clock. The
/// caller checks the certificate.
///
/// A leader that replaces the parent within the block must name another one than in the header.
/// What stands before the change is part of the block but validators did not execute it. It could
/// hold a false footer or witness, so such a block proves nothing.
fn open_block(
    profile: &SolanaChainProfileV1,
    now: u64,
    shred_version: u16,
    proof: &SolanaBlockProofV1,
) -> Result<Block, SccpLcError> {
    let count = proof.links.len();
    if count > SOLANA_MAX_PARENT_LINKS + 1 {
        return Err(SccpLcError::TooManyItems {
            kind: "parent links",
            count,
            max: SOLANA_MAX_PARENT_LINKS + 1,
        });
    }
    let mut next = (proof.certificate.slot, proof.certificate.block_id);
    let mut proven = None;
    for (index, link) in proof.links.iter().enumerate() {
        let (slot, id) = next;
        if link.parent_slot >= slot
            || !opens_parent(
                &id,
                link.parent_slot,
                &link.parent_id,
                link.set_count,
                &link.path,
            )
        {
            return Err(SolanaLcError::BrokenAncestry { index }.into());
        }
        next = (link.parent_slot, link.parent_id);
        proven = Some(Block {
            slot,
            id,
            parent_slot: link.parent_slot,
            parent_id: link.parent_id,
            set_count: link.set_count,
            shred_version,
            time_ms: 0,
        });
    }
    let mut block = proven.ok_or(SccpLcError::TooFewItems {
        kind: "parent links",
        count,
        min: 1,
    })?;
    let header = block.shred(&proof.header)?;
    if header.index != 0 || header_parent(header.data) != Some((block.parent_slot, block.parent_id))
    {
        return Err(SolanaLcError::InvalidMarker.into());
    }
    let footer = block.component(&proof.footer.before, &proof.footer.first)?;
    block.time_ms = footer_time(footer.data).ok_or(SolanaLcError::InvalidMarker)? / 1_000_000;
    if block.time_ms > profile.supported_until_ms {
        return Err(SolanaLcError::UnsupportedFork {
            time_ms: block.time_ms,
        }
        .into());
    }
    if block.time_ms > now.saturating_add(MAX_SOURCE_FUTURE_MS) {
        return Err(SccpLcError::SourceTimeInFuture {
            source_ms: block.time_ms,
            taira_now_ms: now,
        });
    }
    Ok(block)
}

/// Check that `block` spends the nonce of the event's witness account, and return the position
/// of the first shred of the entry batch that does.
fn open_witness(
    block: &Block,
    proof: &SolanaSourceProofV1,
    memory: &LcMemory<'_>,
) -> Result<u32, SccpLcAttemptErrorV1> {
    let before = block.shred(&proof.before)?;
    let start = before.index.saturating_add(1);
    if !before.completes || start % SHREDS_PER_SET != 0 {
        return Err(SolanaLcError::InvalidShred.into());
    }
    let batch = read_batch(block, start, &proof.batch, memory)?;
    let transaction = transaction_at(&batch, proof.entry, proof.transaction)
        .ok_or(SolanaLcError::InvalidTransaction)?;
    let event_id = keccak256(&[b"SCCP/SOLANA/EVENT/V1", &proof.bridge, &proof.event]);
    // The program creates its witness accounts with the first valid bump. An address with any
    // other bump is nobody's: no program creates it and no private key is known for it.
    let witness = program_address(
        &[b"witness", &event_id, &proof.authority],
        proof.bump,
        &proof.program,
    );
    if transaction.spent_nonce() != Some((&witness, nonce_of(&proof.nonce_preimage))) {
        return Err(SolanaLcError::WitnessMismatch.into());
    }
    Ok(start)
}

/// The data of a component from its first shred at `start`, as far as `sets` reach.
fn read_batch(
    block: &Block,
    start: u32,
    sets: &[SolanaFecSetV1],
    memory: &LcMemory<'_>,
) -> Result<Buffer<u8>, SccpLcAttemptErrorV1> {
    let size = sets.iter().map(|set| set.shreds.len()).sum();
    let mut batch = backed(memory, memory.native().buffer::<u8>(size))?;
    let mut index = start;
    let mut complete = false;
    for set in sets {
        let length = set.shreds.len() / SHREDS_PER_SET as usize;
        // Data after the end of the component belongs to another one.
        if complete || length == 0 || set.shreds.len() % SHREDS_PER_SET as usize != 0 {
            return Err(SolanaLcError::InvalidShred.into());
        }
        let mut leaves = [[0_u8; 32]; SHREDS_PER_SET as usize];
        let mut last = None;
        for (leaf, signed) in leaves.iter_mut().zip(set.shreds.chunks_exact(length)) {
            let shred = DataShred::parse(signed)
                .filter(|shred| {
                    shred.index == index
                        && shred.slot == block.slot
                        && shred.shred_version == block.shred_version
                })
                .ok_or(SolanaLcError::InvalidShred)?;
            *leaf = shred_leaf(signed);
            if !complete {
                batch
                    .extend_from_slice(shred.data)
                    .ok_or(SolanaLcError::ResourceLimit)?;
                complete = shred.completes;
            }
            index = index.checked_add(1).ok_or(SolanaLcError::InvalidShred)?;
            last = Some(shred);
        }
        let root = set_root_of(leaves, &set.coding);
        if !last
            .zip(root)
            .is_some_and(|(shred, root)| block.holds(&shred, root, &set.path))
        {
            return Err(SolanaLcError::InvalidShred.into());
        }
    }
    Ok(batch)
}

// ---------------------------------------------------------------------------------------------
// Events
// ---------------------------------------------------------------------------------------------

fn field<const N: usize>(body: &mut &[u8]) -> Option<[u8; N]> {
    let (value, rest) = body.split_first_chunk::<N>()?;
    *body = rest;
    Some(*value)
}

fn number(body: &mut &[u8]) -> Option<u64> {
    field(body).map(u64::from_be_bytes)
}

/// Read a bridge's event: its kind byte and body, with nothing after them.
fn read_event(
    route: SccpNetworkV1,
    emitter: SccpSourceEmitterV1,
    event: &[u8],
    locator: SccpSourceLocatorV1,
) -> Option<SccpNativeEventV1> {
    let (kind, mut body) = event.split_first()?;
    let body = &mut body;
    let event = match kind {
        1 => {
            let message_id = field(body)?;
            let bytes = core::mem::take(body);
            let payload = SccpTransferPayloadRefV1::decode(bytes).ok()?;
            if payload.source() != Some(route) || payload.sender.codec != CODEC_SOLANA_ACCOUNT32 {
                return None;
            }
            SccpNormalizedEventV1::TransferToTaira {
                emitter,
                message_id,
                sender: SccpSourceSenderV1::Solana(payload.sender.bytes.try_into().ok()?),
                nonce: payload.nonce,
                payload_hash: payload_hash(bytes),
                locator,
            }
        }
        2 | 3 => {
            let first_nonce = number(body)?;
            let count = number(body)?;
            let message_id_or_zero: [u8; 32] = field(body)?;
            let kind = if *kind == 2 {
                SccpVoidKindV1::Expired
            } else {
                SccpVoidKindV1::Frozen
            };
            let shape = match kind {
                SccpVoidKindV1::Expired => count == 1 && message_id_or_zero != [0; 32],
                SccpVoidKindV1::Frozen => {
                    (1..=MAX_VOID_FROZEN_RANGE_SOLANA).contains(&count)
                        && message_id_or_zero == [0; 32]
                }
            };
            shape.then_some(SccpNormalizedEventV1::Void {
                emitter,
                kind,
                first_nonce,
                count,
                message_id_or_zero,
                locator,
            })?
        }
        4 => {
            let checkpoint_height = number(body)?;
            let checkpoint_id = field(body)?;
            let generation = number(body)?;
            let committee_root = field(body)?;
            let start_height = number(body)?;
            (checkpoint_height.checked_add(1) == Some(start_height)).then_some(())?;
            SccpNormalizedEventV1::Rotation {
                emitter,
                generation,
                committee_root,
                start_height,
                checkpoint_id,
                until_ms: number(body)?,
                source_time_ms: number(body)?,
                locator,
            }
        }
        5 => SccpNormalizedEventV1::Finalized {
            emitter,
            message_id: field(body)?,
            nonce: number(body)?,
            amount: Some(u128::from(number(body)?)),
            locator,
        },
        _ => return None,
    };
    body.is_empty().then_some(event)
}

/// Check that `accounts` are the validator set of the program's event, and return its epoch.
fn read_set_event(event: &[u8], accounts: &[u8]) -> Result<u64, SolanaLcError> {
    let mut body = event
        .strip_prefix(&[6])
        .ok_or(SolanaLcError::MalformedEvent)?;
    let body = &mut body;
    let mut read = || {
        Some((
            number(body)?,
            u32::from_be_bytes(field(body)?),
            number(body)?,
            field::<32>(body)?,
            body.is_empty().then_some(())?,
        ))
    };
    let (epoch, count, total, expected, ()) = read().ok_or(SolanaLcError::MalformedEvent)?;
    let (records, rest) = accounts.as_chunks::<SOLANA_ACCOUNT_BYTES>();
    if !rest.is_empty()
        || !(1..=SOLANA_MAX_VALIDATORS).contains(&records.len())
        || u32::try_from(records.len()) != Ok(count)
    {
        return Err(SolanaLcError::InvalidSet);
    }
    let mut hash = keccak256(&[b"SCCP/SOLANA/SET/V1", &epoch.to_be_bytes()]);
    let mut sum = Some(0_u64);
    for record in records {
        hash = keccak256(&[&hash, record]);
        let stake = record.last_chunk().map(|stake| u64::from_be_bytes(*stake));
        sum = sum
            .zip(stake)
            .and_then(|(sum, stake)| sum.checked_add(stake));
    }
    if hash == expected && sum == Some(total) {
        Ok(epoch)
    } else {
        Err(SolanaLcError::InvalidSet)
    }
}

// ---------------------------------------------------------------------------------------------
// Verification
// ---------------------------------------------------------------------------------------------

struct Ctx<'a, V: SccpLcStateView + ?Sized> {
    profile: &'a SolanaChainProfileV1,
    view: &'a V,
    client: &'a SccpLightClientV1,
    now: u64,
    memory: &'a LcMemory<'a>,
}

impl<V: SccpLcStateView + ?Sized> Ctx<'_, V> {
    /// The fresh stored set of the epoch of `slot`.
    fn signing_set(&self, slot: u64) -> Result<LcSetOwner, SccpLcAttemptErrorV1> {
        let set_id = self
            .profile
            .epoch_of(slot)
            .ok_or(SolanaLcError::UnsupportedSlot { slot })?;
        let network = self.profile.network();
        let set = self
            .view
            .consensus_set(network, set_id)
            .ok_or(SccpLcError::UnknownSigningSet { set_id })?;
        let expiry = set
            .superseded_at_source_ms
            .unwrap_or(self.client.head.latest_finalized.source_time_ms);
        let ws_bound_ms = self.client.params.ws_bound_ms;
        if !is_set_fresh(Some(expiry), ws_bound_ms, self.now) {
            return Err(SccpLcError::StaleSigningSet {
                set_id,
                stale_from_ms: expiry.saturating_add(ws_bound_ms),
            }
            .into());
        }
        decode_set(network, &set, self.memory)
    }

    /// The stored set of the epoch before `epoch`. Its age does not matter: it only shows which
    /// keys the vote program accepted.
    fn set_before(&self, epoch: u64) -> Result<Option<LcSetOwner>, SccpLcAttemptErrorV1> {
        let network = self.profile.network();
        epoch
            .checked_sub(1)
            .and_then(|epoch| self.view.consensus_set(network, epoch))
            .map(|set| decode_set(network, &set, self.memory))
            .transpose()
    }

    /// Check a certificate under the stored set of its slot, and return that set.
    fn certified(
        &self,
        certificate: &SolanaCertificateV1,
    ) -> Result<LcSetOwner, SccpLcAttemptErrorV1> {
        let owner = self.signing_set(certificate.slot)?;
        let epoch = epoch_data(&owner)?;
        let previous = if certificate.extra.iter().any(is_known_before) {
            self.set_before(epoch.epoch)?
        } else {
            None
        };
        let previous = previous.as_ref().map(epoch_data).transpose()?;
        verify_certificate(epoch, previous, certificate, self.memory)?;
        Ok(owner)
    }

    fn block(
        &self,
        proof: &SolanaBlockProofV1,
    ) -> Result<(Block, LcSetOwner), SccpLcAttemptErrorV1> {
        let owner = self.certified(&proof.certificate)?;
        let version = epoch_data(&owner)?.shred_version;
        Ok((open_block(self.profile, self.now, version, proof)?, owner))
    }

    /// The new head point if `block` is newer than the head. Another block at its height, or
    /// clocks that contradict the heights, show a fork of the finalized chain.
    fn newer(&self, block: &Block) -> Result<Option<SccpLcPointV1>, SccpLcError> {
        let head = self.client.head.latest_finalized;
        let point = block.point();
        let consistent = match point.source_height.cmp(&head.source_height) {
            core::cmp::Ordering::Equal => point == head,
            core::cmp::Ordering::Greater => point.source_time_ms >= head.source_time_ms,
            core::cmp::Ordering::Less => point.source_time_ms <= head.source_time_ms,
        };
        if !consistent {
            return Err(SccpLcError::ConflictsWithStoredData(
                SccpLcConflictV1::Checkpoint {
                    source_height: point.source_height,
                },
            ));
        }
        Ok((point.source_height > head.source_height).then_some(point))
    }
}

/// Verify a Solana bootstrap: a set that finalized a recent block of its own epoch.
#[cfg(test)]
pub(super) fn verify_bootstrap(
    profile: &SolanaChainProfileV1,
    params: &SccpLightClientParamsV1,
    bootstrap: &SolanaLcBootstrapV1,
    taira_now_ms: u64,
) -> Result<SccpLcInitialStateV1, SccpLcError> {
    let mut delta = SccpLcDeltaV1::default();
    let head = verify_bootstrap_into(
        profile,
        params,
        bootstrap,
        taira_now_ms,
        &LcMemory::detached(),
        &mut delta,
    )
    .map_err(|error| detached_error(&error))?;
    Ok(SccpLcInitialStateV1 {
        light_client: SccpLightClientV1 {
            params: *params,
            head,
            frozen: None,
            state_hash: state_hash(params, &head, None),
        },
        purge: SccpLcPurgeV1::DiscardUnvetted,
        superseded_sets: delta.superseded_sets,
        sets: delta.new_sets,
        checkpoints: delta.checkpoints,
    })
}

/// Verify a bootstrap and write its set to the caller's output.
pub(super) fn verify_bootstrap_into<D: DeltaWriter>(
    profile: &SolanaChainProfileV1,
    params: &SccpLightClientParamsV1,
    bootstrap: &SolanaLcBootstrapV1,
    taira_now_ms: u64,
    memory: &LcMemory<'_>,
    output: &mut D,
) -> Result<SccpLcHeadV1, SccpLcAttemptErrorV1>
where
    D::Error: Into<SccpLcAttemptErrorV1>,
{
    let set = &bootstrap.set;
    let set_id = set.epoch;
    let slot = bootstrap.block.certificate.slot;
    if profile.epoch_of(slot) != Some(set_id)
        || set.set_program == [0; 32]
        || total_stake(&set.validators).is_none()
    {
        return Err(SolanaLcError::InvalidSet.into());
    }
    verify_certificate(set, None, &bootstrap.block.certificate, memory)?;
    let block = open_block(profile, taira_now_ms, set.shred_version, &bootstrap.block)?;
    if !is_set_fresh(Some(block.time_ms), params.ws_bound_ms, taira_now_ms) {
        return Err(SccpLcError::StaleSigningSet {
            set_id,
            stale_from_ms: block.time_ms.saturating_add(params.ws_bound_ms),
        }
        .into());
    }
    write_set(profile, set_ref(set), output)?;
    Ok(SccpLcHeadV1 {
        latest_set_id: set_id,
        latest_finalized: block.point(),
        last_progress_taira_ms: taira_now_ms,
    })
}

fn set_ref(set: &SolanaEpochV1) -> SolanaEpochRef<'_> {
    SolanaEpochRef {
        epoch: set.epoch,
        set_program: set.set_program,
        shred_version: set.shred_version,
        validators: &set.validators,
    }
}

fn write_set<D: DeltaWriter>(
    profile: &SolanaChainProfileV1,
    set: SolanaEpochRef<'_>,
    output: &mut D,
) -> Result<(), SccpLcAttemptErrorV1>
where
    D::Error: Into<SccpLcAttemptErrorV1>,
{
    let first_slot = profile
        .first_slot(set.epoch)
        .ok_or(SolanaLcError::InvalidSet)?;
    output
        .encode_set(set.epoch, first_slot, None, &SetFrameRef::solana(&set))
        .map_err(Into::into)
}

/// Verify a Solana advance and return what to write.
pub(super) fn apply_advance<V: SccpLcStateView + ?Sized>(
    profile: &SolanaChainProfileV1,
    view: &V,
    light_client: &SccpLightClientV1,
    advance: &SolanaLcAdvanceV1,
    taira_now_ms: u64,
) -> Result<SccpLcDeltaV1, SccpLcError> {
    let mut output = SccpLcDeltaV1::default();
    output.head = apply_advance_into(
        profile,
        view,
        light_client,
        advance,
        taira_now_ms,
        &LcMemory::detached(),
        &mut output,
    )
    .map_err(|error| detached_error(&error))?;
    Ok(output)
}

pub(super) fn apply_advance_into<V: SccpLcStateView + ?Sized, D: DeltaWriter>(
    profile: &SolanaChainProfileV1,
    view: &V,
    light_client: &SccpLightClientV1,
    advance: &SolanaLcAdvanceV1,
    taira_now_ms: u64,
    memory: &LcMemory<'_>,
    output: &mut D,
) -> Result<Option<SccpLcHeadV1>, SccpLcAttemptErrorV1>
where
    D::Error: Into<SccpLcAttemptErrorV1>,
{
    let ctx = Ctx {
        profile,
        view,
        client: light_client,
        now: taira_now_ms,
        memory,
    };
    let mut latest_set_id = light_client.head.latest_set_id;
    let block = match advance {
        SolanaLcAdvanceV1::Finalized(proof) => ctx.block(proof)?.0,
        SolanaLcAdvanceV1::Handover(handover) => {
            let (block, set) = hand_over(&ctx, handover, output)?;
            latest_set_id = latest_set_id.max(set);
            block
        }
    };
    let newer = ctx.newer(&block)?;
    let moved = newer.is_some() || latest_set_id != light_client.head.latest_set_id;
    Ok(moved.then_some(SccpLcHeadV1 {
        latest_set_id,
        latest_finalized: newer.unwrap_or(light_client.head.latest_finalized),
        last_progress_taira_ms: taira_now_ms,
    }))
}

/// Store the set of the next epoch, unless it is stored already. Returns the block of its event
/// and its epoch.
fn hand_over<V: SccpLcStateView + ?Sized, D: DeltaWriter>(
    ctx: &Ctx<'_, V>,
    handover: &SolanaSetHandoverV1,
    output: &mut D,
) -> Result<(Block, u64), SccpLcAttemptErrorV1>
where
    D::Error: Into<SccpLcAttemptErrorV1>,
{
    let proof = &handover.proof;
    let (block, owner) = ctx.block(&proof.block)?;
    let signing = epoch_data(&owner)?;
    if proof.program != signing.set_program || proof.bridge != [0; 32] {
        return Err(SolanaLcError::MalformedEvent.into());
    }
    let epoch = read_set_event(&proof.event, &handover.accounts)?;
    open_witness(&block, proof, ctx.memory)?;
    let validators = ranked(&handover.accounts, ctx.memory)?;
    if total_stake(&validators).is_none() {
        return Err(SolanaLcError::InvalidSet.into());
    }
    let set = SolanaEpochRef {
        epoch,
        set_program: signing.set_program,
        shred_version: signing.shred_version,
        validators: &validators,
    };
    if let Some(stored) = ctx.view.consensus_set(ctx.profile.network(), epoch) {
        let stored = decode_set(ctx.profile.network(), &stored, ctx.memory)?;
        if set_ref(epoch_data(&stored)?) != set {
            return Err(
                SccpLcError::ConflictsWithStoredData(SccpLcConflictV1::ConsensusSet {
                    set_id: epoch,
                })
                .into(),
            );
        }
        return Ok((block, epoch));
    }
    let newest = ctx.client.head.latest_set_id;
    if newest.checked_add(1) != Some(epoch) {
        return Err(SolanaLcError::NotNextSet { epoch }.into());
    }
    output
        .supersede(newest, block.time_ms)
        .map_err(Into::into)?;
    write_set(ctx.profile, set, output)?;
    Ok((block, epoch))
}

/// Verify a Solana inbound, finalized-mint, rotation or void proof.
pub(super) fn verify_proof<V: SccpLcStateView + ?Sized>(
    profile: &SolanaChainProfileV1,
    view: &V,
    light_client: &SccpLightClientV1,
    route: SccpNetworkV1,
    proof: &SolanaSourceProofV1,
    taira_now_ms: u64,
) -> Result<SccpVerifiedProofV1, SccpLcError> {
    let (event, _) = verify_proof_native(
        profile,
        view,
        light_client,
        route,
        proof,
        taira_now_ms,
        &LcMemory::detached(),
    )
    .map_err(|error| detached_error(&error))?;
    Ok(SccpVerifiedProofV1 {
        event: event.into_detached(),
        checkpoints: Vec::new(),
    })
}

pub(super) fn verify_proof_native<V: SccpLcStateView + ?Sized>(
    profile: &SolanaChainProfileV1,
    view: &V,
    light_client: &SccpLightClientV1,
    route: SccpNetworkV1,
    proof: &SolanaSourceProofV1,
    taira_now_ms: u64,
    memory: &LcMemory<'_>,
) -> Result<(SccpNativeEventV1, SccpLcPointV1), SccpLcAttemptErrorV1> {
    let ctx = Ctx {
        profile,
        view,
        client: light_client,
        now: taira_now_ms,
        memory,
    };
    let (block, _) = ctx.block(&proof.block)?;
    let index_in_block = open_witness(&block, proof, memory)?;
    let event = read_event(
        route,
        SccpSourceEmitterV1::Solana {
            program: proof.program,
            bridge: proof.bridge,
        },
        &proof.event,
        SccpSourceLocatorV1 {
            source_height: block.slot,
            block_hash: block.id,
            index_in_block,
        },
    )
    .ok_or(SolanaLcError::MalformedEvent)?;
    Ok((event, block.point()))
}

/// Verify two conflicting Solana records and return the freeze reason.
pub(super) fn verify_equivocation<V: SccpLcStateView + ?Sized>(
    profile: &SolanaChainProfileV1,
    view: &V,
    light_client: &SccpLightClientV1,
    first: (&SolanaLcEvidenceV1, &[u8]),
    second: (&SolanaLcEvidenceV1, &[u8]),
    taira_now_ms: u64,
) -> Result<SccpLcFreezeReasonV1, SccpLcError> {
    verify_equivocation_native(
        profile,
        view,
        light_client,
        first,
        second,
        taira_now_ms,
        &LcMemory::detached(),
    )
    .map_err(|error| detached_error(&error))
}

/// Verify original signed evidence without detaching its canonical source or native scratch.
pub(super) fn verify_equivocation_native<V: SccpLcStateView + ?Sized>(
    profile: &SolanaChainProfileV1,
    view: &V,
    light_client: &SccpLightClientV1,
    first: (&SolanaLcEvidenceV1, &[u8]),
    second: (&SolanaLcEvidenceV1, &[u8]),
    taira_now_ms: u64,
    memory: &LcMemory<'_>,
) -> Result<SccpLcFreezeReasonV1, SccpLcAttemptErrorV1> {
    let (a, b) = (&first.0.certificate, &second.0.certificate);
    if a.slot != b.slot || a.block_id == b.block_id {
        return Err(SccpLcError::EvidenceNotConflicting.into());
    }
    let ctx = Ctx {
        profile,
        view,
        client: light_client,
        now: taira_now_ms,
        memory,
    };
    ctx.certified(a)?;
    ctx.certified(b)?;
    let mut hashes = [keccak256(&[first.1]), keccak256(&[second.1])];
    hashes.sort_unstable();
    Ok(SccpLcFreezeReasonV1::Equivocation(
        SccpLcEquivocationFreezeV1 {
            evidence_hash: keccak256(&[
                b"SCCP/LC/EVIDENCE/V1",
                &[tag(profile.network())],
                &hashes[0],
                &hashes[1],
            ]),
        },
    ))
}

// ---------------------------------------------------------------------------------------------
// Freshness and work
// ---------------------------------------------------------------------------------------------

/// Taira time from which the newest set is stale: the head was the last sight of its signers.
pub(super) fn weak_subjectivity_deadline_ms(light_client: &SccpLightClientV1) -> u64 {
    light_client
        .head
        .latest_finalized
        .source_time_ms
        .saturating_add(light_client.params.ws_bound_ms)
}

/// Supersession of an aged light client's newest set, recorded when a fresh bootstrap
/// re-initializes it without a purge.
pub(super) fn aged_supersession<V: SccpLcStateView + ?Sized>(
    view: &V,
    light_client: &SccpLightClientV1,
) -> Option<SccpLcSupersessionV1> {
    let set_id = light_client.head.latest_set_id;
    view.consensus_set(light_client.params.network, set_id)
        .is_some_and(|set| set.is_current())
        .then_some(SccpLcSupersessionV1 {
            set_id,
            superseded_at_source_ms: light_client.head.latest_finalized.source_time_ms,
        })
}

/// Proofs of possession that take as long as an aggregate check of 128 signers.
const POSSESSIONS_PER_CHECK: usize = 8;

/// Aggregate checks of a certificate. The cost of one grows with its signers, so every started
/// 128 of them that a round can name count as another check. So does every started
/// [`POSSESSIONS_PER_CHECK`] proofs of possession, which take as long. A signer without a proof
/// costs the same, for the search in the set of the epoch before.
fn certificate_checks(certificate: &SolanaCertificateV1) -> u32 {
    let round = |votes: &SolanaAggregateV1| votes.signers.len().div_ceil(16).max(1);
    let rounds = match &certificate.votes {
        SolanaVotesV1::Fast(votes) => round(votes),
        SolanaVotesV1::Slow(votes) => round(&votes.notarize).saturating_add(round(&votes.finalize)),
    };
    let possessions = certificate.extra.len().div_ceil(POSSESSIONS_PER_CHECK);
    u32::try_from(rounds.saturating_add(possessions)).unwrap_or(u32::MAX)
}

fn block_work(proof: &SolanaBlockProofV1) -> SccpVerifierWorkV1 {
    SccpVerifierWorkV1 {
        native_headers: u32::try_from(proof.links.len()).unwrap_or(u32::MAX),
        native_header_bytes: byte_count([
            proof.footer.before.signed.len(),
            proof.footer.first.signed.len(),
            proof.header.signed.len(),
        ]),
        bls_vote_attestations: certificate_checks(&proof.certificate),
        ..SccpVerifierWorkV1::default()
    }
}

fn byte_count(lengths: impl IntoIterator<Item = usize>) -> u64 {
    lengths
        .into_iter()
        .map(|length| u64::try_from(length).unwrap_or(u64::MAX))
        .fold(0, u64::saturating_add)
}

/// Work of a bootstrap: its block.
pub(super) fn bootstrap_work(bootstrap: &SolanaLcBootstrapV1) -> SccpVerifierWorkV1 {
    block_work(&bootstrap.block)
}

/// Work of a proof: its block and the shreds of its entry batch.
pub(super) fn proof_work(proof: &SolanaSourceProofV1) -> SccpVerifierWorkV1 {
    let block = block_work(&proof.block);
    SccpVerifierWorkV1 {
        proofs: 1,
        native_header_bytes: block.native_header_bytes.saturating_add(byte_count(
            proof
                .batch
                .iter()
                .map(|set| set.shreds.len())
                .chain([proof.before.signed.len()]),
        )),
        ..block
    }
}

/// Work of an advance: its block, and for a handover the event proof and the set's hash.
pub(super) fn advance_work(advance: &SolanaLcAdvanceV1) -> SccpVerifierWorkV1 {
    match advance {
        SolanaLcAdvanceV1::Finalized(block) => block_work(block),
        SolanaLcAdvanceV1::Handover(handover) => SccpVerifierWorkV1 {
            // `proofs` counts the source events of routes.
            proofs: 0,
            ..proof_work(&handover.proof)
        },
    }
}

/// Work of one evidence record: its certificate.
pub(super) fn evidence_work(evidence: &SolanaLcEvidenceV1) -> SccpVerifierWorkV1 {
    SccpVerifierWorkV1 {
        bls_vote_attestations: certificate_checks(&evidence.certificate),
        ..SccpVerifierWorkV1::default()
    }
}

#[cfg(test)]
mod testnet_tests;
#[cfg(test)]
mod tests;
