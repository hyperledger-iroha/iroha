//! Transaction structures and related implementations.
pub use self::model::*;
#[cfg(any(test, feature = "identity-probe"))]
pub mod identity_probe;
mod ivm_proved_intent;
mod ordered_intent;
/// Exact original-pool allocation custody for closed native pin/outbox transaction graphs.
pub mod pin_allocation;
mod wire_v1;
mod wire_v1_api;
use super::{
    error,
    executable::{Executable, ExecutableBatchItem, IvmBytecode},
};
use crate::{
    NetworkId,
    account::{
        AccountClass, AccountController, AccountId, AuthorityWitness, AuthorityWitnessPolicyRef,
        AuthorityWitnessRef, CommitmentMember, MultisigPolicy, SignerKeyError, WitnessKeyError,
    },
    asset::AssetDefinitionId,
    block::consensus::NexusFeeReceipt,
    events::data::prelude::AssetBatchTransferOutcome,
    governance::anonymous_ballot::CanonicalAnonymousBallotEnvelopeV1,
    isi::{
        CustomInstruction, ExecuteTrigger, InstructionBox,
        privacy::{SubmitPrivacyIronwoodProofV1, SubmitPrivacyProofV1},
    },
    nexus::FeeSponsorProgramId,
    privacy::{
        PrivacyStatementDigestV1, PrivacyStatementV1, PrivacyTransactionIntentDigestV1,
        PrivacyVegaDeviceAuthenticationDigestV1,
    },
    trigger::DataTriggerSequence,
};
#[cfg(feature = "fault_injection")]
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
use derive_more::{Deref, Display, From, TryInto};
use iroha_crypto::{Algorithm, Hash, HashOf, PublicKey, Signature, SignatureOf};
use iroha_data_model_derive::model;
use iroha_model_base::metadata::Metadata;
use iroha_model_base::name::Name;
use iroha_primitives::numeric::Quantity;
use iroha_primitives::{const_vec::ConstVec, json::Json, time::TimeSource};
use iroha_schema::IntoSchema;
pub use ivm_proved_intent::{
    IVM_PROVED_TRANSACTION_INTENT_DIGEST_DOMAIN_V1, IvmProvedTransactionIntentDigestV1,
    IvmProvedTransactionIntentErrorV1,
};
use norito::{
    codec::{Decode, Encode},
    core::DecodeFromSlice,
};
pub use ordered_intent::ORDERED_INTENT_DIGEST_DOMAIN_V1;
use std::{
    cell::LazyCell,
    convert::TryFrom,
    iter::IntoIterator,
    num::{NonZeroU32, NonZeroU64},
    str::FromStr,
    string::String,
    sync::LazyLock,
    time::Duration,
    vec::Vec,
};
use thiserror::Error;
pub use wire_v1::{
    SIGNED_TRANSACTION_FRAME_OVERHEAD_BYTES_V1, SIGNED_TRANSACTION_FRAME_PADDING_BYTES_V1,
    SIGNED_TRANSACTION_WIRE_PREFIX_BYTES_V1, WireV1Plan,
};
/// Default signature-bound lifetime assigned by [`TransactionBuilder`].
///
/// Networks govern the admission ceiling through
/// [`crate::parameter::TransactionParameters::max_time_to_live_ms`]. This
/// default matches the default client transaction lifetime.
pub const DEFAULT_TRANSACTION_TIME_TO_LIVE: Duration = Duration::from_secs(100);
fn verify_typed_signature_for_signer<T>(
    signature: &SignatureOf<T>,
    signer: &PublicKey,
    payload_hash: &HashOf<T>,
) -> Result<(), iroha_crypto::Error> {
    // The shared admission relation borrows the existing signature. Parsing into an
    // owned Signature here would reserve and copy bytes only to discard them before
    // verification, turning a local decoder refusal into a bad-signature verdict.
    iroha_crypto::verify_signature_for_admission(signature, signer, payload_hash.as_ref())
}
#[model]
mod model {
    use super::*;
    use crate::account::AccountId;
    use iroha_primitives::const_vec::ConstVec;
    /// Fee system whose charge is bounded by a signed transaction limit.
    #[derive(norito::NoritoSchema)]
    #[norito_schema(name = "iroha_data_model::transaction::signed::model::FeeChargeKind")]
    #[derive(
        Debug,
        Clone,
        Copy,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Decode,
        Encode,
        IntoSchema,
        crate :: DeriveJsonSerialize,
        crate :: DeriveJsonDeserialize,
    )]
    #[norito(
        tag = "kind",
        content = "value",
        rename_all = "snake_case",
        deny_unknown_fields
    )]
    pub enum FeeChargeKind {
        /// Nexus admission and execution fee.
        Nexus,
        /// Pipeline gas charged for contract or IVM execution.
        PipelineGas,
    }
    /// Signature-bound upper bound for one fee component and asset.
    #[derive(norito::NoritoSchema)]
    #[norito_schema(name = "iroha_data_model::transaction::signed::model::FeeChargeLimit")]
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Decode,
        Encode,
        IntoSchema,
        crate :: DeriveJsonSerialize,
        crate :: DeriveJsonDeserialize,
    )]
    #[norito(deny_unknown_fields)]
    pub struct FeeChargeLimit {
        /// Fee component constrained by this limit.
        pub kind: FeeChargeKind,
        /// Exact canonical asset definition in which the component may be charged.
        pub asset_definition_id: AssetDefinitionId,
        /// Maximum amount the signer authorizes for this component.
        pub max_amount: Quantity,
    }
    /// Signature-bound limits for authority-paid fees.
    #[derive(norito::NoritoSchema)]
    #[norito_schema(name = "iroha_data_model::transaction::signed::model::AuthorityFeePayment")]
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Decode,
        Encode,
        IntoSchema,
        crate :: DeriveJsonSerialize,
        crate :: DeriveJsonDeserialize,
    )]
    #[norito(deny_unknown_fields)]
    pub struct AuthorityFeePayment {
        /// Canonically ordered per-component charge limits.
        pub charge_limits: Vec<FeeChargeLimit>,
        /// Maximum executable gas; required for contract and IVM transactions.
        #[norito(required)]
        pub gas_limit: Option<NonZeroU64>,
    }
    /// Signature-bound limits and exact revision for sponsor-program fees.
    #[derive(norito::NoritoSchema)]
    #[norito_schema(name = "iroha_data_model::transaction::signed::model::SponsorFeePayment")]
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Decode,
        Encode,
        IntoSchema,
        crate :: DeriveJsonSerialize,
        crate :: DeriveJsonDeserialize,
    )]
    #[norito(deny_unknown_fields)]
    pub struct SponsorFeePayment {
        /// Exact sponsor program selected before signing.
        pub program_id: FeeSponsorProgramId,
        /// Exact immutable program revision accepted by the signer.
        pub program_revision: u64,
        /// Canonically ordered per-component charge limits.
        pub charge_limits: Vec<FeeChargeLimit>,
        /// Maximum executable gas; required for contract and IVM transactions.
        #[norito(required)]
        pub gas_limit: Option<NonZeroU64>,
    }
    /// Required signature-bound choice of fee funding source and limits.
    #[derive(norito::NoritoSchema)]
    #[norito_schema(name = "iroha_data_model::transaction::signed::model::FeePaymentIntent")]
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Decode,
        Encode,
        IntoSchema,
        crate :: DeriveJsonSerialize,
        crate :: DeriveJsonDeserialize,
    )]
    #[norito(
        tag = "payer",
        content = "value",
        rename_all = "snake_case",
        deny_unknown_fields
    )]
    pub enum FeePaymentIntent {
        /// Charge the transaction authority directly.
        Authority(AuthorityFeePayment),
        /// Charge one exact revision of an on-chain sponsor program.
        Sponsor(SponsorFeePayment),
    }
    /// Closed security domain signed into every transaction payload.
    ///
    /// Ordinary transactions bind the exact genesis-header-derived network
    /// identity. The marker variant exists solely because a genesis block
    /// cannot contain its own header hash without a self-reference.
    #[derive(
        Debug,
        Clone,
        Copy,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Decode,
        Encode,
        IntoSchema,
        crate :: DeriveJsonSerialize,
        crate :: DeriveJsonDeserialize,
    )]
    #[norito(
        tag = "kind",
        content = "value",
        rename_all = "snake_case",
        deny_unknown_fields
    )]
    #[derive(norito::NoritoSchema)]
    #[norito_schema(name = "iroha_data_model::transaction::signed::model::TransactionDomain")]
    pub enum TransactionDomain {
        /// Exact deployment identity for every non-genesis transaction.
        Network(NetworkId),
        /// Genesis-only marker used to avoid a genesis-hash self-reference.
        Genesis,
    }
    /// Canonical unsigned transaction draft used by quote, signing, and verification APIs.
    #[derive(norito::NoritoSchema)]
    #[norito_schema(name = "iroha_data_model::transaction::signed::model::TransactionPayload")]
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Encode,
        IntoSchema,
        crate :: DeriveJsonSerialize,
        crate :: DeriveJsonDeserialize,
    )]
    #[norito(deny_unknown_fields)]
    pub struct TransactionPayload {
        /// Exact signed security domain for replay protection.
        pub domain: TransactionDomain,
        /// Account ID of transaction creator. Signing rejects a key mismatch;
        /// it never rewrites this signature-bound field.
        pub authority: AccountId,
        /// Creation timestamp (unix time in milliseconds).
        pub creation_time_ms: u64,
        /// ISI or IVM smart contract bytecode.
        pub instructions: Executable,
        /// Required signature-bound lifetime. `None` exists only so malformed
        /// wire input can be decoded and rejected deterministically.
        pub time_to_live_ms: Option<NonZeroU64>,
        /// Random value to make different hashes for transactions which occur repeatedly and simultaneously.
        pub nonce: Option<NonZeroU32>,
        /// Explicit fee payer, assets, limits, and executable gas bound.
        pub fee_payment: FeePaymentIntent,
        /// Store for additional information.
        pub metadata: Metadata,
        /// Ordered intent descriptor and signed inline attachment occurrences.
        ///
        /// The transaction signature covers every occurrence byte. Relays
        /// cannot add, remove, reorder or replace an action or an occurrence
        /// without invalidating every authorization signature and changing
        /// the transaction identifier. A proof binds the normalized ordered
        /// intent, which excludes generated proof bytes, lengths and hashes.
        #[norito(required)]
        pub attachments: Option<crate::transaction::signed_attachments::SignedAttachmentsV1>,
    }
    /// Signature of a transaction, encoded in its declared tuple-field frame.
    #[derive(norito::NoritoSchema)]
    #[norito_schema(name = "iroha_data_model::transaction::signed::model::TransactionSignature")]
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Decode,
        Encode,
        IntoSchema,
        crate :: DeriveJsonSerialize,
        crate :: DeriveJsonDeserialize,
    )]
    #[norito(decode_from_slice)]
    pub struct TransactionSignature(pub SignatureOf<TransactionPayload>);
    /// A single signature produced by a multisig member
    /// (`specs/account_id_commitment.md` section 5.4).
    ///
    /// The member is named by its index in the canonical member list of the
    /// transaction's witness policy, which carries its key; the entry does not
    /// repeat the key.
    #[derive(norito::NoritoSchema)]
    #[norito_schema(name = "iroha_data_model::transaction::signed::model::MultisigSignature")]
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Decode,
        Encode,
        IntoSchema,
        crate :: DeriveJsonSerialize,
        crate :: DeriveJsonDeserialize,
    )]
    #[norito(deny_unknown_fields)]
    pub struct MultisigSignature {
        /// Index of the signing member in the witness policy's canonical
        /// member list.
        pub member: u16,
        /// Signature over the transaction payload produced by `member`.
        pub signature: SignatureOf<TransactionPayload>,
    }
    impl MultisigSignature {
        /// Construct a new multisig signature entry for the member at index
        /// `member` of the witness policy.
        pub fn new(member: u16, signature: SignatureOf<TransactionPayload>) -> Self {
            Self { member, signature }
        }
    }
    /// Collection of multisig signatures attached to a transaction.
    #[derive(norito::NoritoSchema)]
    #[norito_schema(name = "iroha_data_model::transaction::signed::model::MultisigSignatures")]
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Decode,
        Encode,
        IntoSchema,
        crate :: DeriveJsonSerialize,
        crate :: DeriveJsonDeserialize,
    )]
    #[norito(deny_unknown_fields)]
    pub struct MultisigSignatures {
        /// Signature entries provided by multisig members.
        pub signatures: Vec<MultisigSignature>,
    }
    impl MultisigSignatures {
        /// Construct a bundle in canonical member order.
        pub fn new(mut signatures: Vec<MultisigSignature>) -> Self {
            signatures.sort_by_key(|entry| entry.member);
            Self { signatures }
        }
        /// Validate the unique canonical member ordering required on the wire.
        ///
        /// # Errors
        ///
        /// Returns an error when a member occurs more than once or entries are
        /// not strictly ordered by member index.
        pub fn validate_canonical(&self) -> Result<(), TransactionSignatureError> {
            if self
                .signatures
                .windows(2)
                .any(|pair| pair[0].member >= pair[1].member)
            {
                return Err(TransactionSignatureError::NonCanonicalMultisigSignatures);
            }
            Ok(())
        }
    }
    /// Payload signed when committing to a sealed transaction.
    #[derive(norito::NoritoSchema)]
    #[norito_schema(
        name = "iroha_data_model::transaction::signed::model::SealedTransactionCommitmentPayload"
    )]
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Decode,
        Encode,
        IntoSchema,
        crate :: DeriveJsonSerialize,
        crate :: DeriveJsonDeserialize,
    )]
    pub struct SealedTransactionCommitmentPayload {
        /// Exact deployment identity of the blockchain.
        pub network_id: NetworkId,
        /// Account authorized to later reveal the transaction.
        pub authority: AccountId,
        /// Commitment to the canonical signed transaction bytes and salt.
        pub commitment: Hash,
        /// First block height where the reveal may execute.
        pub reveal_after_height: u64,
        /// Last block height where the reveal may execute.
        pub reveal_deadline_height: u64,
        /// Optional nonce to let an authority submit multiple indistinguishable commitments.
        pub nonce: Option<NonZeroU64>,
    }
    /// Signed sealed-transaction commitment.
    #[derive(norito::NoritoSchema)]
    #[norito_schema(
        name = "iroha_data_model::transaction::signed::model::SignedSealedTransactionCommitment"
    )]
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Decode,
        Encode,
        IntoSchema,
        crate :: DeriveJsonSerialize,
        crate :: DeriveJsonDeserialize,
    )]
    pub struct SignedSealedTransactionCommitment {
        /// Signature over [`Self::payload`].
        pub(super) signature: SignatureOf<SealedTransactionCommitmentPayload>,
        /// Commitment payload.
        pub(super) payload: SealedTransactionCommitmentPayload,
        /// The authority's key as a single-key witness
        /// (`specs/account_id_commitment.md` section 5.6).
        ///
        /// Outside the signed payload, inside the entrypoint hash and the wire.
        pub(super) authority_key: AuthorityWitness,
    }
    /// Reveal data for a previously committed sealed transaction.
    #[derive(norito::NoritoSchema)]
    #[norito_schema(name = "iroha_data_model::transaction::signed::model::SealedTransactionReveal")]
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Decode,
        Encode,
        IntoSchema,
        crate :: DeriveJsonSerialize,
        crate :: DeriveJsonDeserialize,
    )]
    pub struct SealedTransactionReveal {
        /// Commitment hash being opened.
        pub commitment: Hash,
        /// Canonical signed transaction hidden by the commitment.
        pub signed_transaction: SignedTransaction,
        /// Salt used when computing the commitment.
        pub salt: [u8; 32],
    }
    /// Transaction containing a signed intent and its authorization proof.
    ///
    /// `Iroha` and its clients use [`Self`] to send transactions over the network. After a
    /// transaction is signed and before it can be processed any further, the transaction must be
    /// accepted by an `Iroha` peer. The peer verifies the signature and checks the limits.
    #[derive(
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Display,
        Decode,
        Encode,
        IntoSchema,
        crate :: DeriveJsonSerialize,
        crate :: DeriveJsonDeserialize,
    )]
    #[norito(deny_unknown_fields)]
    #[display("{}", self.hash())]
    #[derive(norito::NoritoSchema)]
    #[norito_schema(name = "iroha_data_model::transaction::signed::model::SignedTransaction")]
    pub struct SignedTransaction {
        /// Signature of [`Self::payload`].
        pub(super) signature: TransactionSignature,
        /// Payload of the transaction.
        pub(super) payload: TransactionPayload,
        /// Optional bundle of multisig signatures when the authority uses a multisig controller.
        pub(super) multisig_signatures: Option<MultisigSignatures>,
        /// The authority's controller as algorithm-tagged key bytes
        /// (`specs/account_id_commitment.md` section 5.2).
        ///
        /// Outside the signed payload and the transaction identifier, inside
        /// the envelope hash and the wire.
        pub(super) authority_witness: AuthorityWitness,
        /// Memoized canonical identity of [`Self::payload`]; never encoded or compared.
        #[norito(skip)]
        #[codec(skip)]
        pub(super) entrypoint_hash: EntrypointHashMemo,
    }
    /// Structure that represents the initial state of a transaction before the transaction receives any signatures.
    #[derive(Debug, Clone)]
    #[must_use]
    pub struct TransactionBuilder {
        /// [`Transaction`] payload.
        pub(super) payload: TransactionPayload,
        /// Optional multisig signature bundle to include upon signing.
        ///
        /// Its entries name members by their index in the canonical member
        /// list of the authority's policy, which the signed transaction
        /// carries as its witness (section 5.4).
        pub(super) multisig_signatures: Option<MultisigSignatures>,
        /// Whether this builder came from the explicit genesis-only constructor.
        pub(super) construction: TransactionConstruction,
    }
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum TransactionConstruction {
        Ordinary,
        Genesis,
    }
    impl TransactionBuilder {
        /// Validate the builder's construction-domain invariant before signing or export.
        pub(super) fn validate_payload_state(
            &self,
        ) -> Result<(), super::TransactionSignatureError> {
            super::TransactionBuilder::validate_payload(&self.payload, self.construction)
        }
    }
    /// Canonical network input initiating execution.
    ///
    /// Signed inputs may invoke data triggers. An anonymous ballot is signerless
    /// and its execution cannot invoke triggers or carry signed-transaction fees.
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Display,
        Decode,
        Encode,
        From,
        TryInto,
        IntoSchema,
        norito::NoritoSchema,
    )]
    #[norito_schema(name = "iroha_data_model::transaction::signed::model::TransactionEntrypoint")]
    pub enum TransactionEntrypoint {
        /// User request that initiates a transaction.
        #[codec(index = 0)]
        External(SignedTransaction),
        /// Commitment to a sealed transaction, executed after reveal.
        #[codec(index = 1)]
        SealedCommitment(SignedSealedTransactionCommitment),
        /// Reveal of a previously committed sealed transaction.
        #[codec(index = 2)]
        SealedReveal(SealedTransactionReveal),
        /// Exact canonical anonymous-ballot envelope, with no account authority.
        ///
        /// The carrier checks encoding, not proof validity, chain context or
        /// admission. Those checks belong to the ballot execution path. Tag 3
        /// is retired and must never decode as a network entrypoint.
        #[codec(index = 4)]
        AnonymousBallot(CanonicalAnonymousBallotEnvelopeV1),
    }
    /// The outcome of processing a transaction:
    /// either a sequence of data triggers, or a rejection reason.
    #[derive(norito::NoritoSchema)]
    #[norito_schema(name = "iroha_data_model::transaction::signed::model::TransactionResult")]
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Decode, Encode, IntoSchema)]
    pub struct TransactionResult(
        pub TransactionResultInner,
        /// Durable per-leg receipts emitted by an independently settled native transfer batch.
        pub Vec<AssetBatchTransferOutcome>,
        /// Exact actual Nexus charge; explicitly absent when no charge committed.
        /// The binary tuple frame and manual JSON key are mandatory, including `None`.
        pub Option<NexusFeeReceipt>,
        /// Actual native contract emissions in execution order, required even when empty.
        pub crate::smart_contract::event::ContractEmissionsV1,
    );
    /// The outcome of processing a transaction:
    /// either a sequence of data triggers, or a rejection reason.
    pub type TransactionResultInner =
        Result<DataTriggerSequence, error::TransactionRejectionReason>;
    /// Single execution step in a transaction, comprising ordered instructions.
    #[derive(norito::NoritoSchema)]
    #[norito_schema(name = "iroha_data_model::transaction::signed::model::ExecutionStep")]
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Display,
        Decode,
        Encode,
        From,
        Deref,
        IntoSchema,
    )]
    #[display("ExecutionStep")]
    pub struct ExecutionStep(pub ConstVec<InstructionBox>);
}
// Keep explicit slice decoders for hot ingress paths.
fn read_aos_field<'a>(
    bytes: &'a [u8],
    offset: &mut usize,
    flags: u8,
) -> Result<&'a [u8], norito::core::Error> {
    let remaining = bytes
        .get(*offset..)
        .ok_or(norito::core::Error::LengthMismatch)?;
    let (field_len, hdr) = norito::core::read_len_from_slice_with_flags(remaining, flags)?;
    let field_start = (*offset)
        .checked_add(hdr)
        .ok_or(norito::core::Error::LengthMismatch)?;
    let field_end = field_start
        .checked_add(field_len)
        .ok_or(norito::core::Error::LengthMismatch)?;
    let field = bytes
        .get(field_start..field_end)
        .ok_or(norito::core::Error::LengthMismatch)?;
    *offset = field_end;
    Ok(field)
}
fn decode_slice_field<T>(field: &[u8], flags: u8) -> Result<T, norito::core::Error>
where
    T: for<'de> norito::core::NoritoDeserialize<'de> + for<'de> norito::core::DecodeFromSlice<'de>,
{
    let _guard = norito::core::DecodeFlagsGuard::enter(flags);
    let (value, used) = norito::core::decode_field_canonical_from_slice::<T>(field)?;
    if used != field.len() {
        return Err(norito::core::Error::LengthMismatch);
    }
    Ok(value)
}
fn decode_canonical_field<T>(field: &[u8], flags: u8) -> Result<T, norito::core::Error>
where
    T: for<'de> norito::core::NoritoDeserialize<'de> + norito::core::NoritoSerialize,
{
    let _guard = norito::core::DecodeFlagsGuard::enter(flags);
    let (value, used) = norito::core::decode_field_canonical::<T>(field)?;
    if used != field.len() {
        return Err(norito::core::Error::LengthMismatch);
    }
    Ok(value)
}
/// Decode one complete field with its type's payload decoder under the active layout.
fn decode_codec_field<T>(field: &[u8]) -> Result<T, norito::core::Error>
where
    T: for<'de> norito::core::DeserializePayload<'de> + norito::core::SerializePayload,
{
    let (value, used) = norito::core::decode_field_canonical::<T>(field)?;
    if used != field.len() {
        return Err(norito::core::Error::LengthMismatch);
    }
    Ok(value)
}
// The payload has one decoder. Archive-based decoding delegates to the slice
// decoder below, so the binding of the attachment descriptor to the rest of the
// payload is checked whichever way a transaction is decoded.
impl<'de> norito::DeserializePayload<'de> for model::TransactionPayload {
    fn deserialize(archived: &'de norito::core::Archived<Self>) -> Self {
        Self::try_deserialize(archived)
            .expect("TransactionPayload deserialization requires a canonical valid archive")
    }
    fn try_deserialize(
        archived: &'de norito::core::Archived<Self>,
    ) -> Result<Self, norito::core::Error> {
        let bytes = norito::core::payload_slice(archived)?;
        let (value, used) = <Self as norito::core::DecodeFromSlice>::decode_from_slice(bytes)?;
        if used != bytes.len() {
            return Err(norito::core::Error::LengthMismatch);
        }
        Ok(value)
    }
}
impl<'a> norito::core::DecodeFromSlice<'a> for model::TransactionPayload {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), norito::core::Error> {
        let flags = norito::core::effective_decode_flags()
            .unwrap_or_else(norito::core::default_encode_flags);
        let mut offset = 0usize;
        let domain = decode_canonical_field::<TransactionDomain>(
            read_aos_field(bytes, &mut offset, flags)?,
            flags,
        )?;
        let authority =
            decode_slice_field::<AccountId>(read_aos_field(bytes, &mut offset, flags)?, flags)?;
        let creation_time_ms =
            decode_slice_field::<u64>(read_aos_field(bytes, &mut offset, flags)?, flags)?;
        let instructions =
            decode_slice_field::<Executable>(read_aos_field(bytes, &mut offset, flags)?, flags)?;
        let time_to_live_ms = decode_slice_field::<Option<NonZeroU64>>(
            read_aos_field(bytes, &mut offset, flags)?,
            flags,
        )?;
        let nonce = decode_slice_field::<Option<NonZeroU32>>(
            read_aos_field(bytes, &mut offset, flags)?,
            flags,
        )?;
        let fee_payment = decode_canonical_field::<FeePaymentIntent>(
            read_aos_field(bytes, &mut offset, flags)?,
            flags,
        )?;
        let metadata =
            decode_canonical_field::<Metadata>(read_aos_field(bytes, &mut offset, flags)?, flags)?;
        let attachments = decode_slice_field::<
            Option<crate::transaction::signed_attachments::SignedAttachmentsV1>,
        >(read_aos_field(bytes, &mut offset, flags)?, flags)?;
        if offset != bytes.len() {
            return Err(norito::core::Error::LengthMismatch);
        }
        norito::core::note_payload_access(bytes, offset);
        let payload = Self {
            domain,
            authority,
            creation_time_ms,
            instructions,
            time_to_live_ms,
            nonce,
            fee_payment,
            metadata,
            attachments,
        };
        // The attachment decoder has checked everything that is independent of
        // the rest of the payload. The descriptor is bound to this payload here,
        // so a stale, foreign or mis-targeted declaration never decodes.
        payload.validate_signed_attachments_v1().map_err(
            crate::transaction::signed_attachments::SignedAttachmentErrorV1::into_norito_error,
        )?;
        Ok((payload, offset))
    }
}
impl<'a> norito::core::DecodeFromSlice<'a> for model::SignedTransaction {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), norito::core::Error> {
        let flags = norito::core::effective_decode_flags()
            .unwrap_or_else(norito::core::default_encode_flags);
        let mut offset = 0usize;
        let signature =
            decode_codec_field::<TransactionSignature>(read_aos_field(bytes, &mut offset, flags)?)?;
        let payload = decode_slice_field::<TransactionPayload>(
            read_aos_field(bytes, &mut offset, flags)?,
            flags,
        )?;
        let multisig_signatures = decode_slice_field::<Option<MultisigSignatures>>(
            read_aos_field(bytes, &mut offset, flags)?,
            flags,
        )?;
        // The witness decoder checks the framing and the `Algorithm` wire tag
        // and validates no key (section 5.2); admission checks its structure.
        let authority_witness = decode_slice_field::<AuthorityWitness>(
            read_aos_field(bytes, &mut offset, flags)?,
            flags,
        )?;
        if offset != bytes.len() {
            return Err(norito::core::Error::LengthMismatch);
        }
        norito::core::note_payload_access(bytes, offset);
        Ok((
            Self {
                signature,
                payload,
                multisig_signatures,
                authority_witness,
                entrypoint_hash: EntrypointHashMemo::default(),
            },
            offset,
        ))
    }
}
impl<'a> norito::core::DecodeFromSlice<'a> for model::TransactionEntrypoint {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), norito::core::Error> {
        // The derived payload decoder under the active layout.
        norito::core::decode_field_canonical::<Self>(bytes)
    }
}
impl<'a> norito::core::DecodeFromSlice<'a> for model::ExecutionStep {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), norito::core::Error> {
        let flags = norito::core::effective_decode_flags()
            .unwrap_or_else(norito::core::default_encode_flags);
        let (field_len, field_hdr) = norito::core::read_len_from_slice_with_flags(bytes, flags)?;
        let field_start = field_hdr;
        let field_end = field_start
            .checked_add(field_len)
            .ok_or(norito::core::Error::LengthMismatch)?;
        if field_end != bytes.len() {
            return Err(norito::core::Error::LengthMismatch);
        }
        let field = bytes
            .get(field_start..field_end)
            .ok_or(norito::core::Error::LengthMismatch)?;
        let (instructions, used) =
            <ConstVec<InstructionBox> as norito::core::DecodeFromSlice>::decode_from_slice(field)?;
        if used != field.len() {
            return Err(norito::core::Error::LengthMismatch);
        }
        norito::core::note_payload_access(bytes, field_end);
        Ok((Self(instructions), field_end))
    }
}
/// Error returned when verifying a transaction signature.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TransactionSignatureError {
    /// Multisig authorities are not supported for transaction signing yet.
    #[error("{MULTISIG_SIGNING_UNSUPPORTED_REASON}")]
    UnsupportedMultisigAuthority,
    /// Signature algorithm is not allowed by configuration.
    #[error("signature algorithm {0} is not permitted by configuration")]
    AlgorithmNotPermitted(Algorithm),
    /// The supplied private key does not control the exact payload authority.
    #[error("transaction authority does not match the supplied signing key")]
    AuthorityKeyMismatch,
    /// The authority is a protocol account, which never signs
    /// (`specs/account_id_commitment.md` section 5.3, step W1).
    #[error("transaction authority is a protocol account, which never signs")]
    ProtocolAuthority,
    /// The witness is of another class than the authority, or does not bind it
    /// (section 5.3, steps W2 and W4).
    #[error("transaction authority witness does not match the authority")]
    AuthorityWitnessMismatch,
    /// The witness breaks its structure rules, or a key the transaction uses
    /// does not decode canonically (section 5.3, steps W3 and A).
    ///
    /// The text is a diagnostic, as [`Self::CryptoError`]'s is: no stored or
    /// hashed output carries it, and admission maps the variant to one fixed
    /// rejection code.
    #[error("malformed transaction authority witness: {0}")]
    MalformedAuthorityWitness(String),
    /// The supplied multisig policy does not control the payload authority:
    /// `AccountId::new_multisig(policy)` is not the authority (section 5.2).
    #[error("transaction authority is not controlled by the supplied multisig policy")]
    AuthorityPolicyMismatch,
    /// The canonical algorithm is known but the requested local operation is absent.
    #[error("{0}")]
    UnsupportedImplementation(iroha_crypto::UnsupportedImplementation),
    /// Signature verification failed for the provided payload and signatory.
    #[error("{0}")]
    CryptoError(String),
    /// The message a signature is over could not be encoded, so no signature
    /// was verified. A local [`EncodeRefusal`] says nothing about the
    /// transaction and the caller defers; [`EncodeRefusal::NoCanonicalEncoding`]
    /// is a completed refusal.
    #[error("the signed message could not be encoded: {0}")]
    MessageUnencoded(EncodeRefusal),
    /// The transaction does not contain any signatures.
    #[error("transaction carries no signatures")]
    NoSignatures,
    /// Multisig signature bundle is missing.
    #[error("missing multisig signatures for multisig authority")]
    MissingMultisigSignatures,
    /// A single-controller transaction carried an unrelated multisig proof.
    #[error("single-controller transaction must not carry multisig signatures")]
    UnexpectedMultisigSignatures,
    /// A multisig signature names no member of the witness policy, or a
    /// signing key is not a member of the policy.
    #[error("multisig signature from unknown member")]
    UnknownMultisigSigner,
    /// Multisig signatures are duplicated or not ordered by member, or the
    /// primary signature is not the first entry's.
    #[error("multisig signatures are not in canonical distinct signer order")]
    NonCanonicalMultisigSignatures,
    /// The signature-bound fee payment intent is malformed or ambiguous.
    #[error("invalid fee payment intent: {0}")]
    InvalidFeePaymentIntent(String),
    /// A signable transaction payload omitted its signature-bound lifetime.
    #[error("transaction time_to_live_ms is required")]
    MissingTimeToLive,
    /// An ordinary transaction draft used the genesis-only security domain.
    #[error("genesis transaction domain is restricted to explicit genesis construction")]
    GenesisDomainNotAllowed,
    /// A genesis-only builder carried an ordinary network security domain.
    #[error("explicit genesis construction requires the genesis transaction domain")]
    GenesisDomainRequired,
    /// Collected multisig signatures do not satisfy the policy threshold.
    #[error("insufficient multisig weight: collected {collected}, required {required}")]
    InsufficientMultisigWeight {
        #[doc = "Total weight contributed by provided signatures."]
        collected: u32,
        #[doc = "Threshold required by the multisig policy."]
        required: u16,
    },
}
impl From<iroha_crypto::Error> for TransactionSignatureError {
    fn from(error: iroha_crypto::Error) -> Self {
        match error {
            iroha_crypto::Error::UnsupportedImplementation(original) => {
                Self::UnsupportedImplementation(original)
            }
            completed => Self::CryptoError(completed.to_string()),
        }
    }
}
/// Why a value a verifier needs could not be encoded: a signed message or the
/// input of a sealed commitment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum EncodeRefusal {
    /// A local allocation failed. The caller defers
    /// (`ExecutionDeferral::AllocationUnavailable`).
    #[error("a local allocation failed")]
    Allocation,
    /// The bounded encode-work scope the caller installed on this thread ran
    /// out. The caller defers (`ExecutionDeferral::ActiveMemoryCapacity`).
    #[error("the encode-work allowance ran out")]
    EncodeWork,
    /// The value has no canonical encoding, which every node finds: a
    /// completed refusal.
    #[error("the value has no canonical encoding")]
    NoCanonicalEncoding,
}
impl EncodeRefusal {
    /// Classify an encoder's error while the caller's encode-work scope is
    /// still live, in the order Core's step L uses: an allocation failure, a
    /// source with no canonical encoding (also under a scope, where an audited
    /// source refuses with `NonCanonicalEncoding`), any other error under a
    /// scope as exhausted work, and otherwise no canonical encoding.
    #[must_use]
    pub fn classify(error: &norito::Error) -> Self {
        match error {
            norito::Error::AllocationFailed { .. } => Self::Allocation,
            norito::Error::NonCanonicalEncoding => Self::NoCanonicalEncoding,
            _ if norito::core::encode_work_accounting_active() => Self::EncodeWork,
            _ => Self::NoCanonicalEncoding,
        }
    }
    /// Whether the refusal is this node's and not the value's: the caller
    /// defers instead of refusing.
    #[must_use]
    pub const fn is_local(self) -> bool {
        !matches!(self, Self::NoCanonicalEncoding)
    }
}
/// The typed hash a signature over `value` is checked against, without a panic
/// when the caller's encode-work scope refuses the encoding.
fn signed_message_hash<T: norito::codec::Encode>(
    value: &T,
) -> Result<HashOf<T>, TransactionSignatureError> {
    HashOf::try_new(value).map_err(|error| {
        TransactionSignatureError::MessageUnencoded(EncodeRefusal::classify(&error))
    })
}
static EXPIRES_AT_HEIGHT_NAME: LazyLock<Name> = LazyLock::new(|| {
    Name::from_str("expires_at_height").expect("expires_at_height is a valid metadata key")
});
/// Stable reason string for rejecting multisig controllers in tx signing paths.
pub const MULTISIG_SIGNING_UNSUPPORTED_REASON: &str =
    "multisig authority requires bundled signatures for verification";
/// Domain separation tag for sealed transaction commitment hashing.
pub const SEALED_TRANSACTION_COMMITMENT_DOMAIN: &[u8] = b"iroha.sealed_tx.v1";
/// Structural error in a signature-bound fee payment intent.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum FeePaymentIntentError {
    /// Sponsor revisions start at one; zero cannot identify an active revision.
    #[error("sponsor program revision must be non-zero")]
    ZeroProgramRevision,
    /// Charge limits must be ordered by fee component.
    #[error("charge limits are not in canonical fee-component order")]
    NonCanonicalChargeLimitOrder,
    /// A fee component may select exactly one asset and maximum amount.
    #[error("duplicate charge limit for component {0:?}")]
    DuplicateChargeKind(FeeChargeKind),
    /// A signed maximum must authorize a positive amount.
    #[error("charge limit for component {kind:?} and asset {asset_definition_id} is zero")]
    ZeroChargeLimit {
        /// Component carrying the zero limit.
        kind: FeeChargeKind,
        /// Asset selected by the invalid limit.
        asset_definition_id: AssetDefinitionId,
    },
    /// Retired metadata keys must never coexist with the typed fee surface.
    #[error("legacy transaction metadata key `{0}` is not supported")]
    LegacyMetadataKey(String),
}
impl FeeChargeLimit {
    /// Construct a signature-bound limit for one exact fee component and asset.
    #[must_use]
    pub const fn new(
        kind: FeeChargeKind,
        asset_definition_id: AssetDefinitionId,
        max_amount: Quantity,
    ) -> Self {
        Self {
            kind,
            asset_definition_id,
            max_amount,
        }
    }
    /// Return the fee component constrained by this limit.
    #[must_use]
    pub const fn kind(&self) -> FeeChargeKind {
        self.kind
    }
    /// Return the exact asset definition selected for this component.
    #[must_use]
    pub const fn asset_definition_id(&self) -> &AssetDefinitionId {
        &self.asset_definition_id
    }
    /// Return the maximum amount authorized for this component.
    #[must_use]
    pub const fn max_amount(&self) -> &Quantity {
        &self.max_amount
    }
}
impl FeePaymentIntent {
    /// Construct an authority-paid intent.
    #[must_use]
    pub const fn authority(
        charge_limits: Vec<FeeChargeLimit>,
        gas_limit: Option<NonZeroU64>,
    ) -> Self {
        Self::Authority(AuthorityFeePayment {
            charge_limits,
            gas_limit,
        })
    }
    /// Construct an exact sponsor-program intent.
    #[must_use]
    pub const fn sponsor(
        program_id: FeeSponsorProgramId,
        program_revision: u64,
        charge_limits: Vec<FeeChargeLimit>,
        gas_limit: Option<NonZeroU64>,
    ) -> Self {
        Self::Sponsor(SponsorFeePayment {
            program_id,
            program_revision,
            charge_limits,
            gas_limit,
        })
    }
    /// Return the canonical per-component charge limits.
    #[must_use]
    pub fn charge_limits(&self) -> &[FeeChargeLimit] {
        match self {
            Self::Authority(payment) => &payment.charge_limits,
            Self::Sponsor(payment) => &payment.charge_limits,
        }
    }
    /// Return the signed executable gas limit, when applicable.
    #[must_use]
    pub const fn gas_limit(&self) -> Option<NonZeroU64> {
        match self {
            Self::Authority(payment) => payment.gas_limit,
            Self::Sponsor(payment) => payment.gas_limit,
        }
    }
    /// Return the exact sponsor program and revision, if sponsorship was selected.
    #[must_use]
    pub const fn sponsor_program(&self) -> Option<(&FeeSponsorProgramId, u64)> {
        match self {
            Self::Authority(_) => None,
            Self::Sponsor(payment) => Some((&payment.program_id, payment.program_revision)),
        }
    }
    /// Return whether two intents select the same payer and executable gas bound.
    ///
    /// Quote-to-sign clients use this before replacing the draft's charge
    /// maxima, preventing a quote from substituting an authority/program,
    /// immutable program revision, or gas authorization.
    #[must_use]
    pub fn has_same_payer_and_gas_bound(&self, other: &Self) -> bool {
        let same_payer = match (self.sponsor_program(), other.sponsor_program()) {
            (None, None) => true,
            (Some(left), Some(right)) => left == right,
            _ => false,
        };
        same_payer && self.gas_limit() == other.gas_limit()
    }
    /// Validate canonical ordering, uniqueness, revision, and positive maxima.
    ///
    /// Empty limits are structurally valid because fee-free networks have no
    /// applicable components. Admission rejects missing limits whenever a fee
    /// component is enabled by the authoritative schedule.
    ///
    /// # Errors
    ///
    /// Returns an error for a zero sponsor revision, a zero charge maximum,
    /// or charge limits that are duplicated or not in canonical order.
    pub fn validate(&self) -> Result<(), FeePaymentIntentError> {
        if matches!(
            self,
            Self::Sponsor(SponsorFeePayment {
                program_revision: 0,
                ..
            })
        ) {
            return Err(FeePaymentIntentError::ZeroProgramRevision);
        }
        let mut previous = None;
        for limit in self.charge_limits() {
            if limit.max_amount.is_zero() {
                return Err(FeePaymentIntentError::ZeroChargeLimit {
                    kind: limit.kind,
                    asset_definition_id: limit.asset_definition_id.clone(),
                });
            }
            if let Some(previous) = previous {
                if limit.kind == previous {
                    return Err(FeePaymentIntentError::DuplicateChargeKind(limit.kind));
                }
                if limit.kind < previous {
                    return Err(FeePaymentIntentError::NonCanonicalChargeLimitOrder);
                }
            }
            previous = Some(limit.kind);
        }
        Ok(())
    }
    fn validate_metadata(metadata: &Metadata) -> Result<(), FeePaymentIntentError> {
        for key in ["fee_sponsor", "gas_limit", "gas_asset_id"] {
            if metadata.get(key).is_some() {
                return Err(FeePaymentIntentError::LegacyMetadataKey(key.to_owned()));
            }
        }
        Ok(())
    }
}
static TX_SEQUENCE_NAME: LazyLock<Name> =
    LazyLock::new(|| Name::from_str("tx_sequence").expect("tx_sequence is a valid metadata key"));
/// Domain separator for the canonical first-release privacy transaction intent.
pub const PRIVACY_TRANSACTION_INTENT_DIGEST_DOMAIN_V1: &[u8] =
    b"iroha.privacy.transaction-intent-digest.v1";
/// Dynamic executable path excluded from the V1 privacy intent projection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrivacyTransactionIntentUnsupportedPathV1 {
    /// A deployed contract call can enqueue instructions not present in the signed payload.
    ContractCall,
    /// Raw IVM bytecode can enqueue instructions not present in the signed payload.
    Ivm,
    /// A proved IVM overlay is not a direct signed native-instruction list.
    IvmProved,
    /// A custom instruction is interpreted by an executor rather than this closed projection.
    CustomInstruction,
    /// A by-call trigger can execute instructions outside the signed payload.
    ExecuteTrigger,
}
/// Failure to derive or validate a canonical V1 privacy transaction intent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum PrivacyTransactionIntentErrorV1 {
    /// The payload has no direct typed privacy proof submission.
    #[error("privacy transaction intent requires exactly one direct typed privacy submission")]
    MissingSubmission,
    /// X.509 execution uses the proof-free request and original signed action attachment.
    #[error(
        "X509 execution requires SubmitPrivacyZkX509CertificateV1 with a signed proof attachment"
    )]
    X509RequiresSignedAttachment,
    /// More than one direct typed privacy proof submission is present.
    #[error("privacy transaction intent contains {count} direct privacy submissions")]
    MultipleSubmissions {
        /// Observed direct submission count.
        count: u64,
    },
    /// The payload uses a dynamic path excluded from the V1 projection.
    #[error("privacy transaction intent contains an unsupported dynamic path")]
    UnsupportedPath {
        /// Exact excluded path.
        path: PrivacyTransactionIntentUnsupportedPathV1,
    },
    /// Canonical encoding of the normalized unsigned payload failed.
    #[error("canonical privacy transaction-intent payload encoding failed")]
    PayloadEncodingFailure,
    /// Canonical encoding of the complete statement failed.
    #[error("canonical privacy statement encoding failed during transaction-intent validation")]
    StatementEncodingFailure,
    /// A platform payload length cannot be represented by the fixed u64 frame.
    #[error("privacy transaction-intent payload length overflow")]
    PayloadLengthOverflow,
    /// The statement targets a different network, or the payload is genesis-only.
    #[error("privacy statement network does not match the transaction network domain")]
    NetworkDomainMismatch,
    /// The stored intent digest is zero.
    #[error("privacy statement transaction-intent digest must not be zero")]
    ZeroIntentDigest,
    /// The stored intent digest is stale or belongs to a different payload.
    #[error("privacy statement transaction-intent digest differs from the canonical payload")]
    IntentDigestMismatch {
        /// Digest recomputed from the canonical normalized payload.
        expected: PrivacyTransactionIntentDigestV1,
        /// Digest carried by the signed statement.
        actual: PrivacyTransactionIntentDigestV1,
    },
    /// The stored statement digest is zero.
    #[error("privacy envelope statement digest must not be zero")]
    ZeroStatementDigest,
    /// The stored statement digest does not commit to the final statement.
    #[error("privacy envelope statement digest differs from the canonical statement")]
    StatementDigestMismatch {
        /// Digest recomputed from the final statement.
        expected: PrivacyStatementDigestV1,
        /// Digest carried by the signed envelope.
        actual: PrivacyStatementDigestV1,
    },
}
/// One original, independently framed signed privacy operation.
///
/// The reference preserves the exact instruction grammar for hashing and intent projection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrivacySubmissionRefV1<'a> {
    /// Original frozen Exact12 operation.
    Exact12(&'a SubmitPrivacyProofV1),
    /// Additive governed Ironwood operation.
    Ironwood(&'a SubmitPrivacyIronwoodProofV1),
}
impl<'a> PrivacySubmissionRefV1<'a> {
    /// Resolve only explicit direct typed operations; no payload reinterpretation occurs.
    #[must_use]
    pub fn from_instruction(instruction: &'a InstructionBox) -> Option<Self> {
        if let Some(value) = instruction.as_any().downcast_ref::<SubmitPrivacyProofV1>() {
            return Some(Self::Exact12(value));
        }
        instruction
            .as_any()
            .downcast_ref::<SubmitPrivacyIronwoodProofV1>()
            .map(Self::Ironwood)
    }
    /// Borrow the original public statement context.
    #[must_use]
    pub fn context(self) -> &'a crate::privacy::PrivacyStatementContextV1 {
        match self {
            Self::Exact12(value) => value.envelope.statement.context(),
            Self::Ironwood(value) => &value.envelope.statement.context,
        }
    }
    /// Copy the digest carried in the original signed frame.
    #[must_use]
    pub fn statement_digest(self) -> PrivacyStatementDigestV1 {
        match self {
            Self::Exact12(value) => value.envelope.statement_digest,
            Self::Ironwood(value) => value.envelope.statement_digest,
        }
    }
    /// Recompute the digest from its original statement grammar.
    /// # Errors
    /// Canonical encoding fails.
    pub fn recompute_statement_digest(self) -> Result<PrivacyStatementDigestV1, norito::Error> {
        match self {
            Self::Exact12(value) => value.envelope.statement.digest(),
            Self::Ironwood(value) => value.envelope.statement.digest(),
        }
    }
    /// Encode the original signed instruction, including its distinct frame identity.
    /// # Errors
    /// Canonical encoding fails.
    pub fn canonical_bytes(self) -> Result<Vec<u8>, norito::Error> {
        match self {
            Self::Exact12(value) => norito::encode_canonical(value),
            Self::Ironwood(value) => norito::encode_canonical(value),
        }
    }
    /// Produce the internal execution representation after retaining original byte custody.
    #[must_use]
    pub fn runtime_envelope(self) -> crate::privacy::PrivacyRuntimeProofEnvelopeV1 {
        match self {
            Self::Exact12(value) => value.envelope.clone().into(),
            Self::Ironwood(value) => value.envelope.clone().into(),
        }
    }
}
#[derive(Default)]
struct PrivacyTransactionIntentScan<'a> {
    first_submission: Option<PrivacySubmissionRefV1<'a>>,
    direct_submission_count: u64,
    unsupported_path: Option<PrivacyTransactionIntentUnsupportedPathV1>,
    privacy_in_unsupported_path: bool,
}
impl<'a> PrivacyTransactionIntentScan<'a> {
    fn inspect_direct_instruction(&mut self, instruction: &'a InstructionBox) {
        if let Some(submission) = PrivacySubmissionRefV1::from_instruction(instruction) {
            self.direct_submission_count = self.direct_submission_count.saturating_add(1);
            self.first_submission.get_or_insert(submission);
            return;
        }
        if instruction
            .as_any()
            .downcast_ref::<CustomInstruction>()
            .is_some()
        {
            self.unsupported_path
                .get_or_insert(PrivacyTransactionIntentUnsupportedPathV1::CustomInstruction);
        } else if instruction
            .as_any()
            .downcast_ref::<ExecuteTrigger>()
            .is_some()
        {
            self.unsupported_path
                .get_or_insert(PrivacyTransactionIntentUnsupportedPathV1::ExecuteTrigger);
        }
    }
    fn inspect_proved_overlay_instruction(&mut self, instruction: &InstructionBox) {
        if PrivacySubmissionRefV1::from_instruction(instruction).is_some() {
            self.privacy_in_unsupported_path = true;
        }
    }
}
fn scan_privacy_transaction_intent_v1(executable: &Executable) -> PrivacyTransactionIntentScan<'_> {
    let mut scan = PrivacyTransactionIntentScan::default();
    match executable {
        Executable::Instructions(instructions) => {
            for instruction in instructions {
                scan.inspect_direct_instruction(instruction);
            }
        }
        Executable::Batch(items) => {
            for item in items {
                match item {
                    ExecutableBatchItem::Instruction(instruction) => {
                        scan.inspect_direct_instruction(instruction);
                    }
                    // The call itself remains in the signed intent. Runtime admission binds
                    // privacy authority only to the original direct native occurrence; a
                    // contract-emitted copy cannot consume that authority.
                    ExecutableBatchItem::ContractCall(_) => {}
                }
            }
        }
        Executable::ContractCall(_) => {
            scan.unsupported_path
                .replace(PrivacyTransactionIntentUnsupportedPathV1::ContractCall);
        }
        Executable::Ivm(_) => {
            scan.unsupported_path
                .replace(PrivacyTransactionIntentUnsupportedPathV1::Ivm);
        }
        Executable::IvmProved(proved) => {
            scan.unsupported_path
                .replace(PrivacyTransactionIntentUnsupportedPathV1::IvmProved);
            for instruction in &proved.overlay {
                scan.inspect_proved_overlay_instruction(instruction);
            }
        }
    }
    scan
}
fn validate_exact_direct_privacy_submission_v1<'a>(
    scan: &PrivacyTransactionIntentScan<'a>,
) -> Result<PrivacySubmissionRefV1<'a>, PrivacyTransactionIntentErrorV1> {
    if scan.direct_submission_count == 0 {
        if let Some(path) = scan.unsupported_path {
            return Err(PrivacyTransactionIntentErrorV1::UnsupportedPath { path });
        }
        return Err(PrivacyTransactionIntentErrorV1::MissingSubmission);
    }
    if scan.direct_submission_count != 1 {
        return Err(PrivacyTransactionIntentErrorV1::MultipleSubmissions {
            count: scan.direct_submission_count,
        });
    }
    if let Some(path) = scan.unsupported_path {
        return Err(PrivacyTransactionIntentErrorV1::UnsupportedPath { path });
    }
    let submission = scan
        .first_submission
        .expect("a non-zero direct submission count stores its first submission");
    if let PrivacySubmissionRefV1::Exact12(submission) = submission
        && (submission.envelope.protocol_id
            == crate::privacy::PrivacyProtocolIdV1::IrohaZkX509StarkP256V1
            || submission.envelope.proof.protocol_id()
                == crate::privacy::PrivacyProtocolIdV1::IrohaZkX509StarkP256V1
            || matches!(
                &submission.envelope.statement,
                PrivacyStatementV1::IrohaZkX509StarkP256V1(_)
            ))
    {
        return Err(PrivacyTransactionIntentErrorV1::X509RequiresSignedAttachment);
    }
    Ok(submission)
}
impl SubmitPrivacyProofV1 {
    /// Canonical normalized instruction bytes used only inside an ordered-intent preimage.
    ///
    /// The projection clears generated proof/digest fields and is not an admissible instruction.
    /// It grants no construction, proof-verification, or governed-artifact authority.
    ///
    /// # Errors
    /// Returns an error when canonical Norito encoding fails.
    pub fn ordered_intent_projection_bytes_v1(&self) -> Result<Vec<u8>, norito::Error> {
        norito::encode_canonical(&normalized_privacy_submission_for_intent_v1(self))
    }
}

fn normalize_privacy_submission_for_intent_v1(
    submission: PrivacySubmissionRefV1<'_>,
) -> InstructionBox {
    match submission {
        PrivacySubmissionRefV1::Exact12(value) => {
            normalized_privacy_submission_for_intent_v1(value).into()
        }
        PrivacySubmissionRefV1::Ironwood(value) => {
            normalized_ironwood_submission_for_intent_v1(value).into()
        }
    }
}
fn normalized_ironwood_submission_for_intent_v1(
    value: &SubmitPrivacyIronwoodProofV1,
) -> SubmitPrivacyIronwoodProofV1 {
    let mut normalized = value.clone();
    normalized.envelope.proof.bytes.clear();
    normalized
        .envelope
        .statement
        .context
        .transaction_intent_digest = PrivacyTransactionIntentDigestV1::new([0; 32]);
    normalized.envelope.statement_digest = PrivacyStatementDigestV1::new([0; 32]);
    normalized
}
impl SubmitPrivacyIronwoodProofV1 {
    /// Exact Ironwood instruction grammar with generated proof and digest fields cleared.
    /// # Errors
    /// Canonical encoding fails.
    pub fn ordered_intent_projection_bytes_v1(&self) -> Result<Vec<u8>, norito::Error> {
        norito::encode_canonical(&normalized_ironwood_submission_for_intent_v1(self))
    }
}

fn normalized_privacy_submission_for_intent_v1(
    submission: &SubmitPrivacyProofV1,
) -> SubmitPrivacyProofV1 {
    let mut normalized = submission.clone();
    normalized.envelope.proof.bytes_mut().bytes.clear();
    normalized
        .envelope
        .statement
        .context_mut()
        .transaction_intent_digest = PrivacyTransactionIntentDigestV1::new([0; 32]);
    if let PrivacyStatementV1::ZkAcePqAuthorizationV1(statement) =
        &mut normalized.envelope.statement
    {
        statement.replay_nullifier = crate::privacy::PrivacyZkAceReplayNullifierV1::default();
    }
    if let PrivacyStatementV1::VegaExistingCredentialZkV1(statement) =
        &mut normalized.envelope.statement
    {
        statement.device_authentication_digest =
            PrivacyVegaDeviceAuthenticationDigestV1::new([0; 32]);
    }
    if let PrivacyStatementV1::IrohaIvmPrivateNoteStarkV1(statement) =
        &mut normalized.envelope.statement
    {
        statement.action_digest = crate::privacy::PrivacyActionDigestV1::new([0; 32]);
    }
    normalized.envelope.statement_digest = PrivacyStatementDigestV1::new([0; 32]);
    normalized
}
fn normalize_privacy_executable_for_intent_v1(
    executable: &Executable,
) -> Result<Executable, PrivacyTransactionIntentErrorV1> {
    let scan = scan_privacy_transaction_intent_v1(executable);
    let _target = validate_exact_direct_privacy_submission_v1(&scan)?;
    match executable {
        Executable::Instructions(instructions) => {
            let normalized = instructions
                .iter()
                .map(|instruction| {
                    PrivacySubmissionRefV1::from_instruction(instruction).map_or_else(
                        || instruction.clone(),
                        normalize_privacy_submission_for_intent_v1,
                    )
                })
                .collect::<Vec<_>>();
            Ok(Executable::Instructions(normalized.into()))
        }
        Executable::Batch(items) => {
            let normalized = items
                .iter()
                .map(|item| match item {
                    ExecutableBatchItem::Instruction(instruction) => {
                        ExecutableBatchItem::Instruction(
                            PrivacySubmissionRefV1::from_instruction(instruction).map_or_else(
                                || instruction.clone(),
                                normalize_privacy_submission_for_intent_v1,
                            ),
                        )
                    }
                    ExecutableBatchItem::ContractCall(call) => {
                        ExecutableBatchItem::ContractCall(call.clone())
                    }
                })
                .collect::<Vec<_>>();
            Ok(Executable::Batch(normalized.into()))
        }
        Executable::ContractCall(_) | Executable::Ivm(_) | Executable::IvmProved(_) => {
            unreachable!("exact direct privacy submission validation excludes opaque executables")
        }
    }
}
#[cfg(feature = "fault_injection")]
static FAULT_INJECTION_METADATA_NAME: LazyLock<Name> = LazyLock::new(|| {
    Name::from_str("fault_injection_overlay")
        .expect("fault_injection_overlay is a valid metadata key")
});
impl TransactionPayload {
    /// Validate the complete signature-bound fee intent.
    ///
    /// This combines the typed fee-intent invariants with rejection of retired
    /// metadata keys so every admission path can apply one canonical check.
    ///
    /// # Errors
    ///
    /// Returns an error when the typed intent is non-canonical or legacy fee metadata is present.
    pub fn validate_fee_payment_intent(&self) -> Result<(), FeePaymentIntentError> {
        self.fee_payment
            .validate()
            .and_then(|()| FeePaymentIntent::validate_metadata(&self.metadata))
    }
    /// Return the exact signature-bound fee payment intent.
    #[must_use]
    pub const fn fee_payment_intent(&self) -> &FeePaymentIntent {
        &self.fee_payment
    }
    /// Return the canonical privacy transaction-intent projection bytes.
    ///
    /// This is the exact unsigned-payload preimage consumed by
    /// [`Self::privacy_transaction_intent_digest_v1`]. Exposing the projection
    /// removes independent SDK approximations: callers can decode and
    /// byte-identically reproduce the Rust-owned normalization before signing.
    ///
    /// # Errors
    ///
    /// Returns a closed error for zero or multiple submissions, dynamic/opaque
    /// execution paths, or canonical encoding failure.
    pub fn privacy_transaction_intent_projection_bytes_v1(
        &self,
    ) -> Result<Vec<u8>, PrivacyTransactionIntentErrorV1> {
        let mut normalized = self.clone();
        normalized.instructions =
            normalize_privacy_executable_for_intent_v1(&normalized.instructions)?;
        norito::encode_canonical(&normalized)
            .map_err(|_| PrivacyTransactionIntentErrorV1::PayloadEncodingFailure)
    }
    /// Derive the canonical privacy transaction-intent digest from this unsigned payload.
    ///
    /// V1 accepts exactly one direct typed [`SubmitPrivacyProofV1`] in either
    /// [`Executable::Instructions`] or the native-instruction members of
    /// [`Executable::Batch`], including batches with contract calls. Calls and their
    /// order remain signed; runtime execution must bind privacy authority to the
    /// original direct native occurrence, never a contract-emitted instruction.
    /// The canonical projection clones the complete unsigned payload and changes
    /// exactly three universally derived values:
    ///
    /// - the typed proof byte vector becomes empty;
    /// - `statement.context.transaction_intent_digest` becomes 32 zero bytes;
    /// - `envelope.statement_digest` becomes 32 zero bytes.
    ///
    /// For ZK-ACE, the replay nullifier also becomes 48 zero bytes because it is derived from the
    /// resulting intent-bound authorization projection. For Vega, the device-authentication digest
    /// also becomes 32 zero bytes because `H_dev` binds the resulting transaction-intent digest.
    /// For the native IVM private-note protocol, the self-authenticating action digest likewise
    /// becomes 32 zero bytes because its canonical preimage includes the resulting
    /// transaction-intent digest.
    ///
    /// Zeroing these derived fields removes their otherwise unavoidable
    /// self-reference. Every independent payload field, statement field,
    /// instruction tag, and instruction ordinal remains in the Norito preimage.
    ///
    /// # Errors
    ///
    /// Returns a closed error for zero or multiple submissions, dynamic/opaque
    /// execution paths, or canonical encoding failure.
    pub fn privacy_transaction_intent_digest_v1(
        &self,
    ) -> Result<PrivacyTransactionIntentDigestV1, PrivacyTransactionIntentErrorV1> {
        let encoded = self.privacy_transaction_intent_projection_bytes_v1()?;
        let encoded_len = u64::try_from(encoded.len())
            .map_err(|_| PrivacyTransactionIntentErrorV1::PayloadLengthOverflow)?;
        let mut hasher = blake3::Hasher::new();
        hasher.update(PRIVACY_TRANSACTION_INTENT_DIGEST_DOMAIN_V1);
        hasher.update(&encoded_len.to_le_bytes());
        hasher.update(&encoded);
        Ok(PrivacyTransactionIntentDigestV1::new(
            *hasher.finalize().as_bytes(),
        ))
    }
    /// Validate the final stored intent and statement digests.
    ///
    /// This is the admission-side companion to [`Self::privacy_transaction_intent_digest_v1`]. It
    /// recomputes both derived values from the exact signed payload and rejects zero, stale, or
    /// foreign values before any executor effect.
    ///
    /// # Errors
    ///
    /// Returns a canonical projection error, network-domain mismatch, or an exact
    /// derived-field mismatch.
    pub fn validate_privacy_transaction_intent_binding_v1(
        &self,
    ) -> Result<PrivacyTransactionIntentDigestV1, PrivacyTransactionIntentErrorV1> {
        let scan = scan_privacy_transaction_intent_v1(&self.instructions);
        let submission = validate_exact_direct_privacy_submission_v1(&scan)?;
        if self.domain != TransactionDomain::Network(submission.context().network_id) {
            return Err(PrivacyTransactionIntentErrorV1::NetworkDomainMismatch);
        }
        let expected_intent = self.privacy_transaction_intent_digest_v1()?;
        let actual_intent = submission.context().transaction_intent_digest;
        if actual_intent.is_zero() {
            return Err(PrivacyTransactionIntentErrorV1::ZeroIntentDigest);
        }
        if actual_intent != expected_intent {
            return Err(PrivacyTransactionIntentErrorV1::IntentDigestMismatch {
                expected: expected_intent,
                actual: actual_intent,
            });
        }
        let expected_statement = submission
            .recompute_statement_digest()
            .map_err(|_| PrivacyTransactionIntentErrorV1::StatementEncodingFailure)?;
        let actual_statement = submission.statement_digest();
        if actual_statement.is_zero() {
            return Err(PrivacyTransactionIntentErrorV1::ZeroStatementDigest);
        }
        if actual_statement != expected_statement {
            return Err(PrivacyTransactionIntentErrorV1::StatementDigestMismatch {
                expected: expected_statement,
                actual: actual_statement,
            });
        }
        Ok(expected_intent)
    }
    /// Validate and borrow an optional direct privacy submission for runtime admission.
    ///
    /// Ordinary non-privacy transactions return `Ok(None)`. A typed submission hidden in a proved
    /// overlay fails closed. When one direct submission exists, every V1 projection and
    /// derived-field rule is enforced.
    ///
    /// # Errors
    ///
    /// Returns a closed projection or binding error for any privacy-bearing
    /// payload that is not exactly one auditable direct submission.
    pub fn privacy_transaction_intent_binding_if_present_v1(
        &self,
    ) -> Result<
        Option<(PrivacyTransactionIntentDigestV1, PrivacySubmissionRefV1<'_>)>,
        PrivacyTransactionIntentErrorV1,
    > {
        let scan = scan_privacy_transaction_intent_v1(&self.instructions);
        if scan.direct_submission_count == 0 {
            if scan.privacy_in_unsupported_path {
                return Err(PrivacyTransactionIntentErrorV1::UnsupportedPath {
                    path: scan
                        .unsupported_path
                        .expect("privacy observed in an unsupported path records that path"),
                });
            }
            return Ok(None);
        }
        let submission = validate_exact_direct_privacy_submission_v1(&scan)?;
        let digest = self.validate_privacy_transaction_intent_binding_v1()?;
        Ok(Some((digest, submission)))
    }
    /// Return transaction instructions.
    #[inline]
    pub fn instructions(&self) -> &Executable {
        &self.instructions
    }
    /// Return transaction authority.
    #[inline]
    pub fn authority(&self) -> &AccountId {
        &self.authority
    }
    /// Return the required signature-bound transaction lifetime.
    ///
    /// `None` identifies malformed decoded input; safe builders always assign
    /// a non-zero value and transaction admission rejects `None`.
    #[inline]
    pub fn time_to_live(&self) -> Option<Duration> {
        self.time_to_live_ms
            .map(|ttl| Duration::from_millis(ttl.into()))
    }
    /// Return the exact signed transaction security domain.
    #[inline]
    pub const fn domain(&self) -> &TransactionDomain {
        &self.domain
    }
    /// Return the exact network identity for an ordinary transaction.
    ///
    /// Genesis payloads return `None` because their explicit marker avoids a
    /// self-reference to the genesis header hash.
    #[inline]
    pub const fn network_id(&self) -> Option<&NetworkId> {
        match &self.domain {
            TransactionDomain::Network(network_id) => Some(network_id),
            TransactionDomain::Genesis => None,
        }
    }
}
/// Memoized canonical identity of one signed payload.
///
/// The identity is a pure function of the payload, so a transaction computes
/// it at most once however many pipeline stages ask for it. The memo carries no
/// information of its own: it is excluded from the codec, JSON and schema, it
/// compares equal to every other memo, a clone keeps the computed value (the
/// payload is cloned too), and every method that replaces payload content
/// resets it. Code in this module that writes `payload` fields directly must
/// reset it as well (tests go through `payload_mut`).
#[derive(Default)]
struct EntrypointHashMemo(std::sync::OnceLock<HashOf<TransactionEntrypoint>>);
impl EntrypointHashMemo {
    fn get_or_try_compute(
        &self,
        compute: impl FnOnce() -> Result<HashOf<TransactionEntrypoint>, norito::Error>,
    ) -> Result<HashOf<TransactionEntrypoint>, norito::Error> {
        if let Some(hash) = self.0.get() {
            return Ok(*hash);
        }
        let hash = compute()?;
        Ok(*self.0.get_or_init(|| hash))
    }
}
/// The canonical intent hash of one transaction's payload, computed without initializing
/// that transaction's identity memo (see [`SignedTransaction::prepare_entrypoint_identity`]).
///
/// It borrows the exact transaction it was computed from, so that payload cannot change while
/// it exists, and it can initialize only that transaction's memo. A caller that must leave a
/// cold memo cold across an intermediate refusal computes the identity early and installs it
/// only where its original computation would have initialized the memo.
#[derive(Debug, Clone, Copy)]
#[must_use]
pub struct PreparedEntrypointIdentity<'tx> {
    transaction: &'tx SignedTransaction,
    hash: HashOf<TransactionEntrypoint>,
}
impl PreparedEntrypointIdentity<'_> {
    /// The canonical intent hash, equal to [`SignedTransaction::hash_as_entrypoint`].
    #[must_use]
    pub fn hash(&self) -> HashOf<TransactionEntrypoint> {
        self.hash
    }
    /// Whether this identity was computed from exactly `transaction` (the same object).
    #[must_use]
    pub fn is_of(&self, transaction: &SignedTransaction) -> bool {
        core::ptr::eq(self.transaction, transaction)
    }
    /// Initialize the identity memo of the transaction this identity was computed from.
    /// An initialized memo keeps its value, which is necessarily equal.
    pub fn install(self) {
        let _ = self.transaction.entrypoint_hash.0.set(self.hash);
    }
}
/// Fixed V1 canonical identities of one signed transaction, derived from a single bare
/// serialization of its payload by [`SignedTransaction::canonical_identities`].
#[derive(Debug, Clone, Copy)]
#[must_use]
pub struct SignedTransactionIdentities<'tx> {
    /// Equal to `HashOf::new(transaction.payload())`, the signing message.
    pub payload_hash: HashOf<TransactionPayload>,
    /// Equal to `HashOf::new(transaction)`, the digest of the complete signed envelope.
    pub envelope_hash: HashOf<SignedTransaction>,
    /// Length of the complete signed envelope's bare fixed V1 encoding.
    pub envelope_len: usize,
    /// The intent identity, bound to the transaction and not yet installed in its memo.
    pub entrypoint: PreparedEntrypointIdentity<'tx>,
}
impl Clone for EntrypointHashMemo {
    fn clone(&self) -> Self {
        let memo = Self::default();
        if let Some(hash) = self.0.get() {
            let _ = memo.0.set(*hash);
        }
        memo
    }
}
impl PartialEq for EntrypointHashMemo {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
impl Eq for EntrypointHashMemo {}
impl PartialOrd for EntrypointHashMemo {
    fn partial_cmp(&self, other: &Self) -> Option<core::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for EntrypointHashMemo {
    fn cmp(&self, _: &Self) -> core::cmp::Ordering {
        core::cmp::Ordering::Equal
    }
}
#[allow(
    clippy::missing_fields_in_debug,
    reason = "the identity memo is a cache of `payload`, not data; output matches the former derive"
)]
impl core::fmt::Debug for SignedTransaction {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SignedTransaction")
            .field("signature", &self.signature)
            .field("payload", &self.payload)
            .field("multisig_signatures", &self.multisig_signatures)
            .field("authority_witness", &self.authority_witness)
            .finish()
    }
}
impl SignedTransaction {
    /// Derive the privacy intent from the canonical signed payload.
    ///
    /// Authorization signatures are excluded from the intent preimage, while
    /// execution-affecting proof attachments are included.
    ///
    /// # Errors
    ///
    /// Returns [`PrivacyTransactionIntentErrorV1`] if instruction inspection
    /// or canonical intent encoding fails.
    pub fn privacy_transaction_intent_digest_v1(
        &self,
    ) -> Result<PrivacyTransactionIntentDigestV1, PrivacyTransactionIntentErrorV1> {
        self.payload.privacy_transaction_intent_digest_v1()
    }
    /// Validate and borrow the optional direct privacy submission in this signed transaction.
    ///
    /// # Errors
    ///
    /// Returns [`PrivacyTransactionIntentErrorV1`] if the transaction contains an invalid
    /// privacy-instruction combination or its canonical intent cannot be derived.
    pub fn privacy_transaction_intent_binding_if_present_v1(
        &self,
    ) -> Result<
        Option<(PrivacyTransactionIntentDigestV1, PrivacySubmissionRefV1<'_>)>,
        PrivacyTransactionIntentErrorV1,
    > {
        self.payload
            .privacy_transaction_intent_binding_if_present_v1()
    }
    /// Transaction payload. Used for tests
    pub fn payload(&self) -> &TransactionPayload {
        &self.payload
    }
    /// Return transaction instructions
    #[inline]
    pub fn instructions(&self) -> &Executable {
        self.payload.instructions()
    }
    /// Return transaction authority
    #[inline]
    pub fn authority(&self) -> &AccountId {
        self.payload.authority()
    }
    /// Return transaction metadata.
    #[inline]
    pub fn metadata(&self) -> &Metadata {
        &self.payload.metadata
    }
    /// Return the exact signature-bound fee payment intent.
    #[inline]
    pub fn fee_payment_intent(&self) -> &FeePaymentIntent {
        &self.payload.fee_payment
    }
    /// Multisig signature bundle attached to this transaction, if any.
    #[inline]
    pub fn multisig_signatures(&self) -> Option<&MultisigSignatures> {
        self.multisig_signatures.as_ref()
    }
    /// The authority's witness once steps W1 to W4 of
    /// `specs/account_id_commitment.md` section 5.3 pass: the authority is
    /// of a signing class, the witness is of that class, the multisig bundle
    /// is present exactly for a multisig authority, the witness is well formed
    /// and it binds [`Self::authority`]. No key is decoded.
    ///
    /// This is the only accessor that yields the witness's keys, algorithms
    /// and policy members, so every reader of a key gets the authority's own.
    /// Step A reads the keys the transaction uses from
    /// [`BoundAuthorityWitness::authorizing_keys`].
    ///
    /// # Errors
    ///
    /// The [`TransactionSignatureError`] of the first of those steps that
    /// fails: [`TransactionSignatureError::ProtocolAuthority`] (W1),
    /// [`TransactionSignatureError::AuthorityWitnessMismatch`] (W2 and W4),
    /// [`TransactionSignatureError::UnexpectedMultisigSignatures`] or
    /// [`TransactionSignatureError::MissingMultisigSignatures`] (W2b), and
    /// [`TransactionSignatureError::MalformedAuthorityWitness`] (W3).
    pub fn bound_authority_witness(
        &self,
    ) -> Result<BoundAuthorityWitness<'_>, TransactionSignatureError> {
        let witness = self.authority_witness.view();
        let class = self.payload.authority.class();
        if class == AccountClass::Protocol {
            return Err(TransactionSignatureError::ProtocolAuthority);
        }
        if witness.class() != class {
            return Err(TransactionSignatureError::AuthorityWitnessMismatch);
        }
        match (class, self.multisig_signatures.is_some()) {
            (AccountClass::SingleKey, true) => {
                return Err(TransactionSignatureError::UnexpectedMultisigSignatures);
            }
            (AccountClass::Multisig, false) => {
                return Err(TransactionSignatureError::MissingMultisigSignatures);
            }
            _ => {}
        }
        witness.check_structure().map_err(|error| {
            TransactionSignatureError::MalformedAuthorityWitness(error.to_string())
        })?;
        if !witness.binds(&self.payload.authority) {
            return Err(TransactionSignatureError::AuthorityWitnessMismatch);
        }
        Ok(BoundAuthorityWitness {
            witness,
            bundle: self.multisig_signatures.as_ref(),
            primary: &self.signature.0,
        })
    }
    /// The authority's witness as the transaction carries it, before any
    /// check (section 5.2): for encoding, size accounting and diagnostics
    /// only. It yields no key; read keys through
    /// [`Self::bound_authority_witness`].
    #[must_use]
    pub fn carried_authority_witness(&self) -> CarriedAuthorityWitness<'_> {
        CarriedAuthorityWitness(&self.authority_witness)
    }
    /// Creation timestamp as [`core::time::Duration`]
    #[inline]
    pub fn creation_time(&self) -> Duration {
        Duration::from_millis(self.payload.creation_time_ms)
    }
    /// Replace the transaction authority without re-signing the payload.
    ///
    /// Useful for tests that need to simulate malformed or unsupported
    /// authorities without going through the builder. The carried witness is
    /// kept, so [`Self::bound_authority_witness`] and
    /// [`Self::verify_signature`] refuse a different authority at the witness
    /// steps (section 5.3, W2 or W4), before any signature.
    #[inline]
    #[must_use]
    pub fn with_authority(mut self, authority: AccountId) -> Self {
        self.payload.authority = authority;
        self.entrypoint_hash = EntrypointHashMemo::default();
        self
    }
    /// Mutable payload for tests that tamper with a signed transaction.
    ///
    /// Direct field writes would leave the memoized identity stale; this resets it.
    #[cfg(test)]
    fn payload_mut(&mut self) -> &mut TransactionPayload {
        self.entrypoint_hash = EntrypointHashMemo::default();
        &mut self.payload
    }
    /// Return the required signature-bound transaction lifetime.
    ///
    /// `None` identifies malformed decoded input.
    #[inline]
    pub fn time_to_live(&self) -> Option<Duration> {
        self.payload.time_to_live()
    }
    /// Transaction nonce
    #[inline]
    pub fn nonce(&self) -> Option<NonZeroU32> {
        self.payload.nonce
    }
    /// Exact signed transaction security domain.
    #[inline]
    pub const fn domain(&self) -> &TransactionDomain {
        self.payload.domain()
    }
    /// Exact network identity for an ordinary transaction.
    #[inline]
    pub const fn network_id(&self) -> Option<&NetworkId> {
        self.payload.network_id()
    }
    /// Return the transaction signature
    #[inline]
    pub fn signature(&self) -> &TransactionSignature {
        &self.signature
    }
    /// Attach a multisig signature bundle, replacing any existing entry.
    #[inline]
    pub fn set_multisig_signatures(&mut self, signatures: MultisigSignatures) {
        self.multisig_signatures = Some(signatures);
    }
    /// Replace the transaction signature.
    #[cfg(feature = "transparent_api")]
    #[inline]
    pub fn set_signature(&mut self, signature: TransactionSignature) {
        self.signature = signature;
    }
    /// Number of signatures bundled with this transaction.
    ///
    /// Current transactions carry exactly one signature for single-key authorities. Multisig
    /// authorities count the raw signature entries in the multisig bundle (including duplicates) so
    /// admission can enforce bundle size limits.
    #[inline]
    pub fn signature_count(&self) -> usize {
        match self.payload.authority.class() {
            AccountClass::SingleKey | AccountClass::Protocol => 1,
            AccountClass::Multisig => self
                .multisig_signatures
                .as_ref()
                .map_or(0, |bundle| bundle.signatures.len()),
        }
    }
    /// Ordered intent descriptor and attachment occurrences of the signed payload.
    #[inline]
    pub fn attachments(
        &self,
    ) -> Option<&crate::transaction::signed_attachments::SignedAttachmentsV1> {
        self.payload.attachments.as_ref()
    }
    /// Height-based TTL advertised via transaction metadata.
    ///
    /// Returns `Ok(None)` when the metadata key is absent.
    ///
    /// # Errors
    ///
    /// Returns an error if the stored metadata value cannot be decoded as `u64`.
    pub fn expires_at_height(&self) -> Result<Option<u64>, norito::Error> {
        self.metadata()
            .get(&*EXPIRES_AT_HEIGHT_NAME)
            .map(Json::try_into_any_norito::<u64>)
            .transpose()
    }
    /// Per-authority transaction sequence advertised via metadata.
    ///
    /// Returns `Ok(None)` when the metadata key is absent.
    ///
    /// # Errors
    ///
    /// Returns an error if the stored metadata value cannot be decoded as `u64`.
    pub fn tx_sequence(&self) -> Result<Option<u64>, norito::Error> {
        self.metadata()
            .get(&*TX_SEQUENCE_NAME)
            .map(Json::try_into_any_norito::<u64>)
            .transpose()
    }
    /// Canonical identifier for this external transaction.
    ///
    /// The identifier commits to the exact signed intent and excludes the
    /// authorization proof. Adding or replacing a signature therefore cannot
    /// create a second identity for the same authorized action.
    #[inline]
    pub fn hash(&self) -> HashOf<Self> {
        #[cfg(any(test, feature = "identity-probe"))]
        identity_probe::note_call(self);
        let entry_hash = self.expect_entrypoint_hash();
        HashOf::from_untyped_unchecked(Hash::from(entry_hash))
    }
    /// Hash for this external transaction as `TransactionEntrypoint`.
    ///
    /// This matches the canonical transaction hash returned by [`Self::hash`].
    #[inline]
    pub fn hash_as_entrypoint(&self) -> HashOf<TransactionEntrypoint> {
        #[cfg(any(test, feature = "identity-probe"))]
        identity_probe::note_call(self);
        self.expect_entrypoint_hash()
    }
    #[inline]
    fn expect_entrypoint_hash(&self) -> HashOf<TransactionEntrypoint> {
        self.memoized_entrypoint_hash()
            .expect("external transaction hash encoding should not fail")
    }
    /// Hash the original external intent without erasing a serializer or allocation refusal.
    ///
    /// Uses the same borrowed payload projection and fixed V1 hash domain as [`Self::hash`].
    ///
    /// # Errors
    /// Returns the original codec failure without producing a partial transaction identity.
    pub fn try_hash_as_entrypoint(&self) -> Result<HashOf<TransactionEntrypoint>, norito::Error> {
        #[cfg(any(test, feature = "identity-probe"))]
        identity_probe::note_call(self);
        self.memoized_entrypoint_hash()
    }
    #[inline]
    fn memoized_entrypoint_hash(&self) -> Result<HashOf<TransactionEntrypoint>, norito::Error> {
        self.entrypoint_hash
            .get_or_try_compute(|| self.compute_entrypoint_hash())
    }
    /// Compute the canonical intent hash without initializing this transaction's memo.
    ///
    /// An initialized memo is read without serialization, exactly as by
    /// [`Self::try_hash_as_entrypoint`]. Otherwise the same borrowed payload projection and
    /// fixed V1 hash domain are serialized under the caller's active work accounting, and
    /// the memo stays uninitialized until [`PreparedEntrypointIdentity::install`].
    ///
    /// # Errors
    /// Returns the original codec failure without producing a partial transaction identity.
    pub fn prepare_entrypoint_identity(
        &self,
    ) -> Result<PreparedEntrypointIdentity<'_>, norito::Error> {
        #[cfg(any(test, feature = "identity-probe"))]
        identity_probe::note_call(self);
        let hash = match self.entrypoint_hash.0.get() {
            Some(hash) => *hash,
            None => self.compute_entrypoint_hash()?,
        };
        Ok(PreparedEntrypointIdentity {
            transaction: self,
            hash,
        })
    }
    fn compute_entrypoint_hash(&self) -> Result<HashOf<TransactionEntrypoint>, norito::Error> {
        #[cfg(any(test, feature = "identity-probe"))]
        identity_probe::note_computation(self);
        let entry_hash = HashOf::try_new(&ExternalEntrypointRef(self.payload()))?;
        Ok(HashOf::from_untyped_unchecked(Hash::from(entry_hash)))
    }
    /// The length of the transaction's canonical frame
    /// ([`norito::encode_canonical`]: header, alignment padding and the bare
    /// fixed V1 envelope), which step L of `specs/account_id_commitment.md`
    /// section 5.3 measures.
    ///
    /// One counting serialization pass under the caller's active Norito
    /// encode-work accounting: no frame, identity frame or key is
    /// materialised and nothing is hashed, so it can run before L and A.
    ///
    /// # Errors
    ///
    /// The codec's refusal, for example an exhausted encode-work budget. That
    /// is a local refusal of the measurement, not a limit violation.
    pub fn canonical_frame_len(&self) -> Result<usize, norito::Error> {
        norito::canonical_frame_len(self)
    }
    /// Derive the payload hash, the envelope digest and length, and the intent identity from
    /// one bare fixed V1 serialization of the payload.
    ///
    /// Each value equals its independent derivation. A derived struct encodes every field, in
    /// order, as the field's length prefix followed by that field's own bare encoding, and the
    /// external entrypoint projection is enum tag 0 followed by the length-prefixed payload.
    /// The signature, payload, bundle and witness are therefore encoded once each, and the
    /// envelope and intent bytes are written by the same codec from those pre-encoded fields
    /// under the same fixed flags. An initialized intent memo is read; otherwise the memo stays
    /// uninitialized until [`PreparedEntrypointIdentity::install`].
    ///
    /// The codec work differs from the independent serializations, so a caller with active
    /// Norito work accounting must use those instead.
    ///
    /// # Errors
    /// Returns the original codec failure without producing a partial identity.
    pub fn canonical_identities(&self) -> Result<SignedTransactionIdentities<'_>, norito::Error> {
        #[cfg(any(test, feature = "identity-probe"))]
        {
            identity_probe::note_call(self);
            identity_probe::note_computation(self);
        }
        let mut payload = Vec::new();
        norito::codec::encode_adaptive_into(&self.payload, &mut payload)?;
        let mut signature = Vec::new();
        norito::codec::encode_adaptive_into(&self.signature, &mut signature)?;
        let mut bundle = Vec::new();
        norito::codec::encode_adaptive_into(&self.multisig_signatures, &mut bundle)?;
        let mut witness = Vec::new();
        norito::codec::encode_adaptive_into(&self.authority_witness, &mut witness)?;
        let mut envelope = Vec::with_capacity(
            payload
                .len()
                .saturating_add(signature.len())
                .saturating_add(bundle.len())
                .saturating_add(witness.len())
                .saturating_add(64),
        );
        norito::codec::encode_adaptive_into(
            &EncodedSignedEnvelope {
                signature: &signature,
                payload: &payload,
                bundle: &bundle,
                witness: &witness,
            },
            &mut envelope,
        )?;
        let entrypoint = match self.entrypoint_hash.0.get() {
            Some(hash) => *hash,
            None => {
                let mut intent = Vec::with_capacity(payload.len().saturating_add(16));
                norito::codec::encode_adaptive_into(
                    &EncodedExternalEntrypoint(&payload),
                    &mut intent,
                )?;
                HashOf::from_untyped_unchecked(Hash::new(&intent))
            }
        };
        Ok(SignedTransactionIdentities {
            payload_hash: HashOf::from_untyped_unchecked(Hash::new(&payload)),
            envelope_hash: HashOf::from_untyped_unchecked(Hash::new(&envelope)),
            envelope_len: envelope.len(),
            entrypoint: PreparedEntrypointIdentity {
                transaction: self,
                hash: entrypoint,
            },
        })
    }
    /// Injects a set of fictitious instructions into the transaction payload for testing.
    ///
    /// Only available when the `fault_injection` feature is enabled.
    #[cfg(feature = "fault_injection")]
    pub fn inject_instructions(
        &mut self,
        extra_instructions: impl IntoIterator<Item = impl Into<InstructionBox>>,
    ) {
        let additions: Vec<InstructionBox> =
            extra_instructions.into_iter().map(Into::into).collect();
        if additions.is_empty() {
            return;
        }
        match &mut self.payload.instructions {
            Executable::Instructions(instructions) => {
                let mut modified = instructions.clone().into_vec();
                modified.extend(additions);
                *instructions = modified.into();
            }
            Executable::Batch(items) => {
                let mut modified = items.clone().into_vec();
                modified.extend(
                    additions
                        .into_iter()
                        .map(crate::transaction::ExecutableBatchItem::Instruction),
                );
                *items = modified.into();
            }
            Executable::ContractCall(_) | Executable::Ivm(_) | Executable::IvmProved(_) => {
                Self::apply_fault_injection_overlay(&mut self.payload.metadata, additions);
            }
        }
        self.entrypoint_hash = EntrypointHashMemo::default();
    }
    #[cfg(feature = "fault_injection")]
    pub(crate) fn fault_injection_overlay(metadata: &Metadata) -> Option<Vec<String>> {
        metadata
            .get(&*FAULT_INJECTION_METADATA_NAME)
            .cloned()
            .and_then(|value| value.try_into_any_norito::<Vec<String>>().ok())
    }
    #[cfg(feature = "fault_injection")]
    pub(crate) fn apply_fault_injection_overlay(
        metadata: &mut Metadata,
        additions: Vec<InstructionBox>,
    ) {
        let mut combined = Self::fault_injection_overlay(metadata).unwrap_or_default();
        combined.extend(additions.into_iter().map(|instruction| {
            let bytes = norito::encode_canonical(&instruction)
                .expect("fault injection overlay instruction canonical encode");
            BASE64_STANDARD.encode(bytes)
        }));
        metadata.insert(FAULT_INJECTION_METADATA_NAME.clone(), Json::new(combined));
    }
    /// Verify the transaction's authorization: the data model's part of the
    /// admission order of `specs/account_id_commitment.md` section 5.3.
    ///
    /// After the fee payment intent, as before, the steps run in the order of
    /// the section: the authority class (W1), the witness variant (W2), the
    /// bundle presence (W2b), the witness structure (W3), the binding (W4),
    /// for multisig the bundle checks of section 5.4, the decoding of the keys
    /// the transaction uses (A), then the signatures (S). Step L's count is
    /// [`Self::signature_count`], and step A's algorithm admission belongs to
    /// the committed crypto policy, which the caller checks.
    ///
    /// # Errors
    ///
    /// The [`TransactionSignatureError`] of the first step that fails.
    #[inline]
    pub fn verify_signature(&self) -> Result<(), TransactionSignatureError> {
        self.payload
            .validate_fee_payment_intent()
            .map_err(|err| TransactionSignatureError::InvalidFeePaymentIntent(err.to_string()))?;
        let bound = self.bound_authority_witness()?;
        match bound.authorizing_keys()? {
            AuthorizingKeys::Single { .. } => {
                let TransactionSignature(signature) = &self.signature;
                let signatory = bound
                    .view()
                    .single_public_key()
                    .map_err(witness_key_error_to_signature_error)?;
                let message = signed_message_hash(&self.payload)?;
                verify_typed_signature_for_signer(signature, &signatory, &message)
                    .map_err(TransactionSignatureError::from)
            }
            AuthorizingKeys::Multisig { policy, members } => {
                self.verify_multisig_signatures(policy, &members)
            }
        }
    }
}
impl SealedTransactionCommitmentPayload {
    /// Construct a sealed transaction commitment payload.
    #[must_use]
    pub fn new(
        network_id: NetworkId,
        authority: AccountId,
        commitment: Hash,
        reveal_after_height: u64,
        reveal_deadline_height: u64,
        nonce: Option<NonZeroU64>,
    ) -> Self {
        Self {
            network_id,
            authority,
            commitment,
            reveal_after_height,
            reveal_deadline_height,
            nonce,
        }
    }
}
impl SignedSealedTransactionCommitment {
    /// Try to sign a sealed transaction commitment payload, attaching the
    /// signing key's public key as the authority's witness
    /// (`specs/account_id_commitment.md` section 5.6).
    ///
    /// The witness must bind `payload.authority` before anything is signed. No
    /// single key binds a multisig or protocol authority, so those are refused
    /// the same way.
    ///
    /// # Errors
    ///
    /// [`TransactionSignatureError::AuthorityWitnessMismatch`] when the
    /// signing key does not bind the authority, and the signature backend's
    /// error when it cannot derive the public key or sign the payload.
    pub fn try_sign(
        payload: SealedTransactionCommitmentPayload,
        private_key: &iroha_crypto::PrivateKey,
    ) -> Result<Self, TransactionSignatureError> {
        let public_key = PublicKey::from_private_key(private_key)?;
        let authority_key = single_key_witness(&public_key)
            .map_err(|_| TransactionSignatureError::AuthorityWitnessMismatch)?;
        payload
            .authority
            .bind_signer_witness(authority_key.view())
            .map_err(|_| TransactionSignatureError::AuthorityWitnessMismatch)?;
        Ok(Self {
            signature: SignatureOf::try_new(private_key, &payload)?,
            payload,
            authority_key,
        })
    }
    /// Assemble a commitment from its three fields without any check, as a
    /// decoder does (`specs/account_id_commitment.md` section 6.2, carried
    /// fields): for a commitment signed elsewhere, and for tests of the
    /// verifiers that receive one. Nothing is bound or verified here;
    /// [`Self::authority_key`] binds the carried key and
    /// [`Self::verify_signature`] verifies the commitment.
    #[must_use]
    pub fn new(
        signature: SignatureOf<SealedTransactionCommitmentPayload>,
        payload: SealedTransactionCommitmentPayload,
        authority_key: AuthorityWitness,
    ) -> Self {
        Self {
            signature,
            payload,
            authority_key,
        }
    }
    /// Sign a sealed transaction commitment payload.
    ///
    /// # Panics
    ///
    /// Where [`Self::try_sign`] returns an error, including a signing key that
    /// does not bind the authority.
    #[must_use]
    pub fn sign(
        payload: SealedTransactionCommitmentPayload,
        private_key: &iroha_crypto::PrivateKey,
    ) -> Self {
        Self::try_sign(payload, private_key)
            .expect("signing should succeed for a valid key pair and sealed commitment payload")
    }
    /// Commitment payload.
    #[inline]
    #[must_use]
    pub fn payload(&self) -> &SealedTransactionCommitmentPayload {
        &self.payload
    }
    /// Account authorized to reveal the transaction.
    #[inline]
    #[must_use]
    pub fn authority(&self) -> &AccountId {
        &self.payload.authority
    }
    /// The carried `authority_key` once the class, variant, structure and
    /// binding checks of `specs/account_id_commitment.md` section 5.6 pass
    /// ([`AccountId::bind_signer_witness`]). Always
    /// [`AuthorityWitnessRef::Single`]; no key is decoded.
    ///
    /// [`Self::verify_signature`] maps the error before anything else: a
    /// protocol class to `ProtocolAuthority`, a multisig class to
    /// `UnsupportedMultisigAuthority`, a multisig witness or a mismatch to
    /// `AuthorityWitnessMismatch` and [`SignerKeyError::MalformedKey`] to
    /// `MalformedAuthorityWitness`. Admission then admits the algorithm; the
    /// key is decoded with [`AuthorityWitnessRef::single_public_key`]
    /// (`UnsupportedImplementation` or `MalformedAuthorityWitness`) and the
    /// signature verified under it.
    ///
    /// TODO(account-id cutover): until the flip the binding compares the
    /// bytes with the key the authority embeds; from it, their commitment with
    /// the ID bytes.
    ///
    /// # Errors
    ///
    /// [`SignerKeyError::NotSingleKey`] for a multisig or protocol authority,
    /// [`SignerKeyError::KeyMismatch`] for a multisig witness, and
    /// [`SignerKeyError::MalformedKey`] or [`SignerKeyError::KeyMismatch`] for
    /// bytes that are not the authority's key.
    pub fn authority_key(&self) -> Result<AuthorityWitnessRef<'_>, SignerKeyError> {
        self.payload
            .authority
            .bind_signer_witness(self.authority_key.view())
    }
    /// The carried `authority_key` as the commitment carries it, before any
    /// check: for encoding, size accounting and diagnostics only. It yields
    /// no key or algorithm; those come from [`Self::authority_key`], after
    /// the binding.
    #[must_use]
    pub fn carried_authority_key(&self) -> CarriedAuthorityWitness<'_> {
        CarriedAuthorityWitness::new(&self.authority_key)
    }
    /// Commitment hash.
    #[inline]
    #[must_use]
    pub fn commitment(&self) -> &Hash {
        &self.payload.commitment
    }
    /// Signature over the commitment payload.
    #[inline]
    #[must_use]
    pub fn signature(&self) -> &SignatureOf<SealedTransactionCommitmentPayload> {
        &self.signature
    }
    /// Verify the commitment in the order of
    /// `specs/account_id_commitment.md` section 5.6: the authority class, the
    /// witness variant, its structure and its binding
    /// ([`Self::authority_key`]), then the key decoding and the signature.
    /// Algorithm admission belongs to the committed crypto policy, which the
    /// caller checks.
    ///
    /// # Errors
    ///
    /// [`TransactionSignatureError::ProtocolAuthority`],
    /// [`TransactionSignatureError::UnsupportedMultisigAuthority`],
    /// [`TransactionSignatureError::AuthorityWitnessMismatch`] or
    /// [`TransactionSignatureError::MalformedAuthorityWitness`] for the
    /// witness; [`TransactionSignatureError::UnsupportedImplementation`] or
    /// [`TransactionSignatureError::MalformedAuthorityWitness`] when the key
    /// does not decode; [`TransactionSignatureError::MessageUnencoded`] when
    /// the payload cannot be encoded; the signature's error otherwise.
    #[inline]
    pub fn verify_signature(&self) -> Result<(), TransactionSignatureError> {
        let signatory = self
            .authority_key()
            .map_err(sealed_authority_key_error)?
            .single_public_key()
            .map_err(witness_key_error_to_signature_error)?;
        let message = signed_message_hash(&self.payload)?;
        verify_typed_signature_for_signer(&self.signature, &signatory, &message)
            .map_err(TransactionSignatureError::from)
    }
}
/// Section 5.6's refusal of a sealed commitment's `authority_key`, before any
/// key is decoded.
fn sealed_authority_key_error(error: SignerKeyError) -> TransactionSignatureError {
    match error {
        SignerKeyError::NotSingleKey(AccountClass::Protocol) => {
            TransactionSignatureError::ProtocolAuthority
        }
        SignerKeyError::NotSingleKey(_) => TransactionSignatureError::UnsupportedMultisigAuthority,
        SignerKeyError::KeyMismatch => TransactionSignatureError::AuthorityWitnessMismatch,
        malformed @ SignerKeyError::MalformedKey => {
            TransactionSignatureError::MalformedAuthorityWitness(malformed.to_string())
        }
    }
}
impl core::fmt::Display for SignedSealedTransactionCommitment {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.commitment().fmt(f)
    }
}
impl SealedTransactionReveal {
    /// Construct a sealed transaction reveal.
    #[must_use]
    pub fn new(commitment: Hash, signed_transaction: SignedTransaction, salt: [u8; 32]) -> Self {
        Self {
            commitment,
            signed_transaction,
            salt,
        }
    }
    /// Revealed signed transaction.
    #[inline]
    #[must_use]
    pub fn signed_transaction(&self) -> &SignedTransaction {
        &self.signed_transaction
    }
    /// Recompute the expected commitment using the stored commitment deadline.
    #[must_use]
    pub fn expected_commitment_with_deadline(&self, reveal_deadline_height: u64) -> Hash {
        let network_id = self
            .signed_transaction
            .network_id()
            .expect("sealed transactions cannot use the genesis-only transaction domain");
        compute_sealed_transaction_commitment(
            network_id,
            &self.signed_transaction,
            self.salt,
            reveal_deadline_height,
        )
    }
}
impl core::fmt::Display for SealedTransactionReveal {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.commitment.fmt(f)
    }
}
/// Compute the canonical sealed transaction commitment.
///
/// The input is domain-separated and includes the exact network id, the hash of canonical Norito
/// signed-transaction bytes, the salt, and the reveal deadline height.
///
/// This is the signer's form. A verifier, which may run inside a bounded
/// encode-work scope, uses [`try_compute_sealed_transaction_commitment`].
///
/// # Panics
///
/// Where [`try_compute_sealed_transaction_commitment`] returns an error.
#[must_use]
pub fn compute_sealed_transaction_commitment(
    network_id: &NetworkId,
    signed_transaction: &SignedTransaction,
    salt: [u8; 32],
    reveal_deadline_height: u64,
) -> Hash {
    try_compute_sealed_transaction_commitment(
        network_id,
        signed_transaction,
        salt,
        reveal_deadline_height,
    )
    .expect("a signer's sealed commitment inputs canonically encode")
}
/// [`compute_sealed_transaction_commitment`] without a panic when an input
/// cannot be encoded.
///
/// # Errors
///
/// The [`EncodeRefusal`] of the first input that does not encode, classified
/// while the caller's encode-work scope is live.
pub fn try_compute_sealed_transaction_commitment(
    network_id: &NetworkId,
    signed_transaction: &SignedTransaction,
    salt: [u8; 32],
    reveal_deadline_height: u64,
) -> Result<Hash, EncodeRefusal> {
    let refused = |error: norito::Error| EncodeRefusal::classify(&error);
    let tx_bytes = norito::encode_canonical(signed_transaction).map_err(refused)?;
    let tx_hash = Hash::new(tx_bytes);
    let network_bytes = norito::encode_canonical(network_id).map_err(refused)?;
    let mut bytes = Vec::with_capacity(
        SEALED_TRANSACTION_COMMITMENT_DOMAIN.len()
            + network_bytes.len()
            + Hash::LENGTH
            + salt.len()
            + core::mem::size_of::<u64>(),
    );
    bytes.extend_from_slice(SEALED_TRANSACTION_COMMITMENT_DOMAIN);
    bytes.extend_from_slice(&network_bytes);
    bytes.extend_from_slice(tx_hash.as_ref());
    bytes.extend_from_slice(&salt);
    bytes.extend_from_slice(&reveal_deadline_height.to_le_bytes());
    Ok(Hash::new(bytes))
}
impl SignedTransaction {
    /// Steps A and S for a multisig authority: `members` are the bound
    /// `policy`'s members that the bundle's entries reference, in bundle
    /// order, after the bundle checks of section 5.4
    /// ([`BoundAuthorityWitness::authorizing_keys`]).
    fn verify_multisig_signatures(
        &self,
        policy: AuthorityWitnessPolicyRef<'_>,
        members: &[CommitmentMember<'_>],
    ) -> Result<(), TransactionSignatureError> {
        let Some(bundle) = self.multisig_signatures.as_ref() else {
            return Err(TransactionSignatureError::MissingMultisigSignatures);
        };
        // Step A: only the members the bundle references are decoded, all of
        // them before any signature is verified.
        let signers = members
            .iter()
            .map(|member| {
                member
                    .public_key()
                    .map(|key| (key, member.weight))
                    .map_err(witness_key_error_to_signature_error)
            })
            .collect::<Result<Vec<_>, _>>()?;
        // Signers share a preimage, encoded once and only when a member needs
        // verification.
        let mut entries = bundle.signatures.iter().zip(&signers).peekable();
        let mut collected: u32 = 0;
        if entries.peek().is_some() {
            let payload_hash = signed_message_hash(&self.payload)?;
            for (entry, (signer, weight)) in entries {
                verify_typed_signature_for_signer(&entry.signature, signer, &payload_hash)
                    .map_err(TransactionSignatureError::from)?;
                collected = collected.saturating_add(u32::from(*weight));
            }
        }
        if collected < u32::from(policy.threshold()) {
            return Err(TransactionSignatureError::InsufficientMultisigWeight {
                collected,
                required: policy.threshold(),
            });
        }
        Ok(())
    }
}
/// Step A's refusal of a witness key (section 5.3).
///
/// [`WitnessKeyError::NotSingleKey`] cannot follow step W2 and is reported as
/// the witness mismatch it would be.
fn witness_key_error_to_signature_error(error: WitnessKeyError) -> TransactionSignatureError {
    match error {
        WitnessKeyError::NotSingleKey => TransactionSignatureError::AuthorityWitnessMismatch,
        WitnessKeyError::UnsupportedImplementation(original) => {
            TransactionSignatureError::UnsupportedImplementation(original)
        }
        malformed @ WitnessKeyError::MalformedKey { .. } => {
            TransactionSignatureError::MalformedAuthorityWitness(malformed.to_string())
        }
    }
}
/// A transaction's authority witness after steps W1 to W4 of
/// `specs/account_id_commitment.md` section 5.3, as
/// [`SignedTransaction::bound_authority_witness`] returns it: its keys are the
/// authority's own.
#[derive(Clone, Copy, Debug)]
pub struct BoundAuthorityWitness<'a> {
    witness: AuthorityWitnessRef<'a>,
    bundle: Option<&'a MultisigSignatures>,
    primary: &'a SignatureOf<TransactionPayload>,
}
/// The keys a transaction uses, which step A of section 5.3 admits and
/// decodes, borrowed: the single key, or the members the multisig bundle
/// references, read from the bound policy through the bundle's member
/// indices.
///
/// Nothing is allocated and no key is decoded or cloned, so step A checks
/// every algorithm here before anything is allocated for the referenced
/// members ("Preparation follows L and A"). The owned form is
/// [`Self::to_authorizing_keys`].
#[derive(Clone, Copy, Debug)]
pub enum ReferencedKeys<'a> {
    /// The authority's single key.
    Single {
        /// Signing algorithm of the key.
        algorithm: Algorithm,
        /// Key payload without its algorithm tag.
        key: &'a [u8],
    },
    /// The members of a multisig authority that the bundle references.
    Multisig(ReferencedMembers<'a>),
}
/// The members of a bound multisig policy that the bundle's entries
/// reference, after the bundle checks of section 5.4: every entry's member
/// index is inside the policy. Borrowed from the transaction.
#[derive(Clone, Copy, Debug)]
pub struct ReferencedMembers<'a> {
    policy: AuthorityWitnessPolicyRef<'a>,
    entries: &'a [MultisigSignature],
}
impl<'a> ReferencedMembers<'a> {
    /// The bound policy.
    #[must_use]
    pub const fn policy(&self) -> AuthorityWitnessPolicyRef<'a> {
        self.policy
    }
    /// The number of referenced members: the bundle's length, at least one.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.entries.len()
    }
    /// Whether no member is referenced; never true after the bundle checks.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    /// The member each bundle entry names, in bundle order, each with its
    /// algorithm, key bytes and weight as the policy encodes them. Nothing is
    /// allocated and no key is decoded.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = CommitmentMember<'a>> + use<'a> {
        let policy = self.policy;
        self.entries.iter().map(move |entry| {
            policy
                .member(usize::from(entry.member))
                .expect("referenced_keys checked every member index against the policy")
        })
    }
}
impl<'a> ReferencedKeys<'a> {
    /// The owned form: for a multisig authority it allocates the list of
    /// referenced members. Step A takes it only after its algorithm check.
    #[must_use]
    pub fn to_authorizing_keys(&self) -> AuthorizingKeys<'a> {
        match *self {
            Self::Single { algorithm, key } => AuthorizingKeys::Single { algorithm, key },
            Self::Multisig(members) => AuthorizingKeys::Multisig {
                policy: members.policy(),
                members: members.iter().collect(),
            },
        }
    }
}
/// The keys a transaction uses, which step A of section 5.3 admits and
/// decodes: the single key, or the members the multisig bundle references.
/// No key is decoded here. The borrowed form, which allocates nothing, is
/// [`ReferencedKeys`].
#[derive(Clone, Debug)]
pub enum AuthorizingKeys<'a> {
    /// The authority's single key.
    Single {
        /// Signing algorithm of the key.
        algorithm: Algorithm,
        /// Key payload without its algorithm tag.
        key: &'a [u8],
    },
    /// The members of a multisig authority that the bundle references.
    Multisig {
        /// The bound policy.
        policy: AuthorityWitnessPolicyRef<'a>,
        /// The member each bundle entry names, in bundle order.
        members: Vec<CommitmentMember<'a>>,
    },
}
impl<'a> BoundAuthorityWitness<'a> {
    /// The bound witness, from which its keys and policy members are read.
    #[must_use]
    pub const fn view(&self) -> AuthorityWitnessRef<'a> {
        self.witness
    }
    /// The keys the transaction uses (section 5.3, step A), borrowed: the
    /// single key, or, after the bundle checks of section 5.4, the member each
    /// bundle entry names, in bundle order.
    ///
    /// Nothing is allocated and no key is decoded, so step A checks each
    /// algorithm first; the owned form ([`ReferencedKeys::to_authorizing_keys`],
    /// or [`Self::authorizing_keys`]) and the decoded keys come after it. A
    /// single key returns at once.
    ///
    /// # Errors
    ///
    /// For a multisig authority, in this order:
    /// [`TransactionSignatureError::NoSignatures`] for an empty bundle,
    /// [`TransactionSignatureError::NonCanonicalMultisigSignatures`] when the
    /// members are not strictly increasing or the primary signature is not
    /// the first entry's, and [`TransactionSignatureError::UnknownMultisigSigner`]
    /// for a member index outside the policy.
    pub fn referenced_keys(&self) -> Result<ReferencedKeys<'a>, TransactionSignatureError> {
        let policy = match self.witness {
            AuthorityWitnessRef::Single { algorithm, key } => {
                return Ok(ReferencedKeys::Single { algorithm, key });
            }
            AuthorityWitnessRef::Multisig(policy) => policy,
        };
        // Step W2b gave a multisig authority its bundle.
        let Some(bundle) = self.bundle else {
            return Err(TransactionSignatureError::MissingMultisigSignatures);
        };
        if bundle.signatures.is_empty() {
            return Err(TransactionSignatureError::NoSignatures);
        }
        bundle.validate_canonical()?;
        if &bundle.signatures[0].signature != self.primary {
            return Err(TransactionSignatureError::NonCanonicalMultisigSignatures);
        }
        let member_count = policy.member_count();
        if bundle
            .signatures
            .iter()
            .any(|entry| usize::from(entry.member) >= member_count)
        {
            return Err(TransactionSignatureError::UnknownMultisigSigner);
        }
        Ok(ReferencedKeys::Multisig(ReferencedMembers {
            policy,
            entries: &bundle.signatures,
        }))
    }
    /// The keys the transaction uses, owned: [`Self::referenced_keys`], then
    /// for a multisig authority the list of referenced members is allocated.
    /// No key is decoded. Step A checks the algorithms on
    /// [`Self::referenced_keys`] before it takes this form.
    ///
    /// # Errors
    ///
    /// Those of [`Self::referenced_keys`], in its order.
    pub fn authorizing_keys(&self) -> Result<AuthorizingKeys<'a>, TransactionSignatureError> {
        self.referenced_keys()
            .map(|keys| keys.to_authorizing_keys())
    }
}
/// An authority witness as a transaction, signed query or sealed commitment
/// carries it, before any check (`specs/account_id_commitment.md` sections
/// 5.2, 5.5 and 5.6), as [`SignedTransaction::carried_authority_witness`],
/// [`crate::query::SignedQuery::carried_authority_key`] and
/// [`SignedSealedTransactionCommitment::carried_authority_key`] return it.
///
/// For encoding, size accounting and diagnostics only: it yields no key,
/// algorithm or member. Those are read from
/// [`SignedTransaction::bound_authority_witness`], after steps W1 to W4, and
/// from the `authority_key()` accessors of queries and sealed commitments,
/// after the binding.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct CarriedAuthorityWitness<'a>(&'a AuthorityWitness);
impl<'a> CarriedAuthorityWitness<'a> {
    /// Wrap a carried witness; only the data model's carriers build one.
    pub(crate) const fn new(witness: &'a AuthorityWitness) -> Self {
        Self(witness)
    }
}
impl CarriedAuthorityWitness<'_> {
    /// The bare Norito encoding of the witness value
    /// (`norito::codec::encode_adaptive`), without a header or the envelope's
    /// length prefix for the field. Its length is the witness term of the fee
    /// basis (section 5.8).
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        norito::codec::encode_adaptive(self.0)
    }
    /// The length of [`Self::encode`], the witness term of the fee basis
    /// (section 5.8), by one counting pass: nothing is built or hashed. It
    /// runs under the caller's Norito encode-work accounting.
    ///
    /// # Errors
    ///
    /// The serialization error, including a refusal by an exhausted
    /// encode-work budget: a local refusal, never a property of the witness.
    pub fn encoded_len(&self) -> Result<usize, norito::Error> {
        let _canonical_flags =
            norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
        norito::core::encoded_payload_len(self.0)
    }
}
impl core::fmt::Debug for CarriedAuthorityWitness<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("CarriedAuthorityWitness")
            .field(self.0)
            .finish()
    }
}
impl iroha_version::Version for SignedTransaction {
    fn version(&self) -> u8 {
        1
    }
    fn supported_versions() -> core::ops::Range<u8> {
        1..2
    }
}
impl SignedTransaction {
    /// Encode the complete canonical fixed-V1 transaction wire.
    ///
    /// These are the exact bytes emitted by [`iroha_version::codec::EncodeVersioned`], including
    /// the primary signature and every multisignature authorization proof. They are therefore
    /// suitable for exact replay and commitment checks where the payload-only transaction hash is
    /// insufficient.
    ///
    /// # Errors
    ///
    /// Returns an error if the transaction cannot be serialized with the canonical V1 Norito
    /// layout.
    pub fn encode_wire_v1(&self) -> Result<Vec<u8>, norito::core::Error> {
        self.wire_plan_v1()?.into_vec()
    }
}
impl iroha_version::codec::EncodeVersioned for SignedTransaction {
    fn encode_versioned(&self) -> Vec<u8> {
        self.encode_wire_v1()
            .expect("versioned transaction encoding should not fail")
    }
}
impl iroha_version::codec::DecodeVersioned for SignedTransaction {
    fn decode_all_versioned(input: &[u8]) -> iroha_version::error::Result<Self> {
        let transaction: Self = iroha_version::codec::decode_exact_versioned(input)?;
        // Observe the actual checked writer while its original enclosing allowance
        // is live; returned numeric fields cannot recover this provenance later.
        norito::core::classify_decode_attempt(|| transaction.wire_plan_v1()?.verify(input))
            .map_err(iroha_version::error::Error::from)?;
        Ok(transaction)
    }
}
impl iroha_version::Version for TransactionEntrypoint {
    fn version(&self) -> u8 {
        1
    }
    fn supported_versions() -> core::ops::Range<u8> {
        1..2
    }
}
impl TransactionEntrypoint {
    /// Encode the complete canonical fixed-V1 transaction-entrypoint wire.
    ///
    /// These are the exact bytes emitted by [`iroha_version::codec::EncodeVersioned`]. In
    /// particular, an external entrypoint retains its complete [`SignedTransaction`], including
    /// every authorization proof, so callers can compare an observed committed entrypoint with the
    /// exact transaction they submitted. An anonymous entrypoint likewise retains
    /// the exact canonical envelope bytes, without adding an account authority.
    ///
    /// # Errors
    ///
    /// Returns an error if the entrypoint cannot be serialized with the canonical V1 Norito layout.
    pub fn encode_wire_v1(&self) -> Result<Vec<u8>, norito::core::Error> {
        self.wire_plan_v1()?.into_vec()
    }
}
impl iroha_version::codec::EncodeVersioned for TransactionEntrypoint {
    fn encode_versioned(&self) -> Vec<u8> {
        self.encode_wire_v1()
            .expect("versioned transaction entrypoint encoding should not fail")
    }
}
impl iroha_version::codec::DecodeVersioned for TransactionEntrypoint {
    fn decode_all_versioned(input: &[u8]) -> iroha_version::error::Result<Self> {
        let entrypoint: Self = iroha_version::codec::decode_exact_versioned(input)?;
        // Observe the actual checked writer while its original enclosing allowance
        // is live; returned numeric fields cannot recover this provenance later.
        norito::core::classify_decode_attempt(|| entrypoint.wire_plan_v1()?.verify(input))
            .map_err(iroha_version::error::Error::from)?;
        Ok(entrypoint)
    }
}
#[cfg(feature = "transparent_api")]
impl From<SignedTransaction> for (AccountId, Executable) {
    fn from(source: SignedTransaction) -> Self {
        (source.payload.authority, source.payload.instructions)
    }
}
impl TransactionSignature {
    /// Signature itself
    pub fn payload(&self) -> &Signature {
        &self.0
    }
}
impl MultisigSignatures {
    /// Produce a multisig signature bundle by signing the given payload with
    /// each private key, naming each signer by its index in `policy`'s
    /// canonical member list (section 5.4).
    ///
    /// # Errors
    ///
    /// Returns [`TransactionSignatureError::NoSignatures`] if no signers are
    /// provided, and [`TransactionSignatureError::UnknownMultisigSigner`] when
    /// a signer's key is not a member of `policy`.
    #[allow(single_use_lifetimes)]
    pub fn from_signers<'a>(
        payload: &TransactionPayload,
        policy: &MultisigPolicy,
        signers: impl IntoIterator<Item = &'a iroha_crypto::PrivateKey>,
    ) -> Result<Self, TransactionSignatureError> {
        let payload_hash = LazyCell::new(|| HashOf::new(payload));
        let signatures: Vec<MultisigSignature> = signers
            .into_iter()
            .map(|private_key| {
                let signer = PublicKey::from(private_key.clone());
                let member = policy
                    .member_index(&signer)
                    .and_then(|index| u16::try_from(index).ok())
                    .ok_or(TransactionSignatureError::UnknownMultisigSigner)?;
                let signature = SignatureOf::try_from_hash(private_key, *payload_hash)
                    .map_err(TransactionSignatureError::from)?;
                Ok(MultisigSignature::new(member, signature))
            })
            .collect::<Result<_, TransactionSignatureError>>()?;
        if signatures.is_empty() {
            return Err(TransactionSignatureError::NoSignatures);
        }
        Ok(Self::new(signatures))
    }
}
/// Bytes the Nexus per-byte fee bills for `transaction`
/// (`specs/account_id_commitment.md` section 5.8).
///
/// This is the one owner of the fee basis of a signed transaction. Core's fee
/// admission, the generic carrier's fee bound, settlement, the execution fee
/// meter and the Nexus fee receipt check all bill this number, and a quote of
/// the transaction's unsigned draft bills [`fee_metered_draft_bytes`] of the
/// same payload, which is equal. The primary signature and the multisig bundle
/// are not billed.
///
/// # Errors
///
/// The serialization error when the payload cannot be measured.
pub fn fee_metered_bytes(transaction: &SignedTransaction) -> Result<usize, norito::core::Error> {
    fee_metered_draft_bytes(transaction.payload())
}

/// Bytes the Nexus per-byte fee bills for the transaction an unsigned draft
/// `payload` becomes once it is signed (`specs/account_id_commitment.md`
/// section 5.8): today the canonical frame length of the payload, so a quote
/// of the draft and every billing site of the signed transaction
/// ([`fee_metered_bytes`]) bill the same bytes.
///
/// TODO(account-id cutover): at the flip the basis adds the witness term, the
/// length of the witness's bare Norito encoding
/// ([`CarriedAuthorityWitness::encoded_len`]). This function then takes the
/// witness the signer will attach, with no default, and
/// [`fee_metered_bytes`] passes the transaction's carried witness, so the
/// term is added here once. Before the flip `payload.authority` embeds the
/// controller, and billing the carried witness as well would bill the key
/// twice.
///
/// # Errors
///
/// The serialization error when the payload cannot be measured.
pub fn fee_metered_draft_bytes(payload: &TransactionPayload) -> Result<usize, norito::core::Error> {
    norito::canonical_frame_len(payload)
}

impl norito::json::FastJsonWrite for TransactionEntrypoint {
    fn write_json(&self, out: &mut String) {
        out.push('{');
        match self {
            TransactionEntrypoint::External(tx) => {
                norito::json::write_json_string("External", out);
                out.push(':');
                norito::json::JsonSerialize::json_serialize(tx, out);
            }
            TransactionEntrypoint::SealedCommitment(commitment) => {
                norito::json::write_json_string("SealedCommitment", out);
                out.push(':');
                norito::json::JsonSerialize::json_serialize(commitment, out);
            }
            TransactionEntrypoint::SealedReveal(reveal) => {
                norito::json::write_json_string("SealedReveal", out);
                out.push(':');
                norito::json::JsonSerialize::json_serialize(reveal, out);
            }
            TransactionEntrypoint::AnonymousBallot(envelope) => {
                norito::json::write_json_string("AnonymousBallot", out);
                out.push(':');
                norito::json::JsonSerialize::json_serialize(envelope, out);
            }
        }
        out.push('}');
    }
    fn write_json_to(
        &self,
        out: &mut dyn norito::json::JsonWriteSink,
    ) -> Result<(), norito::json::BoundedJsonError> {
        out.begin_container()?;
        let result = (|| -> Result<(), norito::json::BoundedJsonError> {
            out.push('{')?;
            match self {
                TransactionEntrypoint::External(tx) => {
                    out.push_str("\"External\":")?;
                    norito::json::JsonSerialize::json_serialize_to(tx, out)?;
                }
                TransactionEntrypoint::SealedCommitment(commitment) => {
                    out.push_str("\"SealedCommitment\":")?;
                    norito::json::JsonSerialize::json_serialize_to(commitment, out)?;
                }
                TransactionEntrypoint::SealedReveal(reveal) => {
                    out.push_str("\"SealedReveal\":")?;
                    norito::json::JsonSerialize::json_serialize_to(reveal, out)?;
                }
                TransactionEntrypoint::AnonymousBallot(envelope) => {
                    out.push_str("\"AnonymousBallot\":")?;
                    norito::json::JsonSerialize::json_serialize_to(envelope, out)?;
                }
            }
            out.push('}')?;
            Ok(())
        })();
        out.end_container();
        result?;
        Ok(())
    }
}

impl norito::json::JsonDeserialize for TransactionEntrypoint {
    fn json_deserialize(
        parser: &mut norito::json::Parser<'_>,
    ) -> Result<Self, norito::json::Error> {
        parser.skip_ws();
        parser.consume_char(b'{')?;
        let key = parser.parse_key()?;
        let value = match key.as_str() {
            "External" => {
                let tx = SignedTransaction::json_deserialize(parser)?;
                TransactionEntrypoint::External(tx)
            }
            "SealedCommitment" => {
                let commitment = SignedSealedTransactionCommitment::json_deserialize(parser)?;
                TransactionEntrypoint::SealedCommitment(commitment)
            }
            "SealedReveal" => {
                let reveal = SealedTransactionReveal::json_deserialize(parser)?;
                TransactionEntrypoint::SealedReveal(reveal)
            }
            "AnonymousBallot" => {
                let envelope = CanonicalAnonymousBallotEnvelopeV1::json_deserialize(parser)?;
                TransactionEntrypoint::AnonymousBallot(envelope)
            }
            other => {
                return Err(norito::json::Error::UnknownField {
                    field: other.to_owned(),
                });
            }
        };
        parser.skip_ws();
        parser.consume_char(b'}')?;
        Ok(value)
    }
}

impl norito::json::JsonSerialize for TransactionResult {
    fn json_serialize(&self, out: &mut String) {
        out.push('{');
        match &self.0 {
            Ok(sequence) => {
                norito::json::write_json_string("Ok", out);
                out.push(':');
                norito::json::JsonSerialize::json_serialize(sequence, out);
            }
            Err(reason) => {
                norito::json::write_json_string("Err", out);
                out.push(':');
                norito::json::JsonSerialize::json_serialize(reason, out);
            }
        }
        out.push(',');
        norito::json::write_json_string("batch_transfer_outcomes", out);
        out.push(':');
        norito::json::JsonSerialize::json_serialize(&self.1, out);
        out.push(',');
        norito::json::write_json_string("nexus_fee_receipt", out);
        out.push(':');
        norito::json::JsonSerialize::json_serialize(&self.2, out);
        out.push_str(",\"contract_events\":");
        norito::json::JsonSerialize::json_serialize(&self.3, out);
        out.push('}');
    }
    fn json_serialize_to(
        &self,
        out: &mut dyn norito::json::JsonWriteSink,
    ) -> Result<(), norito::json::BoundedJsonError> {
        out.begin_container()?;
        let result = (|| -> Result<(), norito::json::BoundedJsonError> {
            out.push('{')?;
            match &self.0 {
                Ok(sequence) => {
                    out.push_str("\"Ok\":")?;
                    norito::json::JsonSerialize::json_serialize_to(sequence, out)?;
                }
                Err(reason) => {
                    out.push_str("\"Err\":")?;
                    norito::json::JsonSerialize::json_serialize_to(reason, out)?;
                }
            }
            out.push_str(",\"batch_transfer_outcomes\":")?;
            norito::json::JsonSerialize::json_serialize_to(&self.1, out)?;
            out.push_str(",\"nexus_fee_receipt\":")?;
            norito::json::JsonSerialize::json_serialize_to(&self.2, out)?;
            out.push_str(",\"contract_events\":")?;
            norito::json::JsonSerialize::json_serialize_to(&self.3, out)?;
            out.push('}')?;
            Ok(())
        })();
        out.end_container();
        result?;
        Ok(())
    }
}

impl norito::json::JsonDeserialize for TransactionResult {
    fn json_deserialize(
        parser: &mut norito::json::Parser<'_>,
    ) -> Result<Self, norito::json::Error> {
        parser.skip_ws();
        parser.consume_char(b'{')?;
        let mut inner = None;
        let mut batch_transfer_outcomes = None;
        let mut nexus_fee_receipt = None;
        let mut contract_events = None;
        loop {
            parser.skip_ws();
            if parser.try_consume_char(b'}')? {
                break;
            }
            let key = parser.parse_key()?;
            match key.as_str() {
                "Ok" => {
                    if inner.is_some() {
                        return Err(norito::json::Error::duplicate_field("Ok"));
                    }
                    inner = Some(TransactionResultInner::Ok(
                        DataTriggerSequence::json_deserialize(parser)?,
                    ));
                }
                "Err" => {
                    if inner.is_some() {
                        return Err(norito::json::Error::duplicate_field("Err"));
                    }
                    inner = Some(TransactionResultInner::Err(
                        error::TransactionRejectionReason::json_deserialize(parser)?,
                    ));
                }
                "batch_transfer_outcomes" => {
                    if batch_transfer_outcomes.is_some() {
                        return Err(norito::json::Error::duplicate_field(
                            "batch_transfer_outcomes",
                        ));
                    }
                    batch_transfer_outcomes =
                        Some(Vec::<AssetBatchTransferOutcome>::json_deserialize(parser)?);
                }
                "contract_events" => {
                    if contract_events.is_some() {
                        return Err(norito::json::Error::duplicate_field("contract_events"));
                    }
                    contract_events = Some(
                        crate::smart_contract::event::ContractEmissionsV1::json_deserialize(
                            parser,
                        )?,
                    );
                }
                "nexus_fee_receipt" => {
                    if nexus_fee_receipt.is_some() {
                        return Err(norito::json::Error::duplicate_field("nexus_fee_receipt"));
                    }
                    nexus_fee_receipt = Some(Option::<NexusFeeReceipt>::json_deserialize(parser)?);
                }
                other => return Err(norito::json::Error::unknown_field(other.to_owned())),
            }
            parser.skip_ws();
            if parser.try_consume_char(b',')? {
                continue;
            }
            parser.consume_char(b'}')?;
            break;
        }
        Ok(TransactionResult(
            inner.ok_or_else(|| norito::json::Error::missing_field("Ok or Err"))?,
            batch_transfer_outcomes.unwrap_or_default(),
            nexus_fee_receipt
                .ok_or_else(|| norito::json::Error::missing_field("nexus_fee_receipt"))?,
            contract_events.ok_or_else(|| norito::json::Error::missing_field("contract_events"))?,
        ))
    }
}

impl norito::json::FastJsonWrite for ExecutionStep {
    fn write_json(&self, out: &mut String) {
        norito::json::JsonSerialize::json_serialize(&self.0, out);
    }
    fn write_json_to(
        &self,
        out: &mut dyn norito::json::JsonWriteSink,
    ) -> Result<(), norito::json::BoundedJsonError> {
        norito::json::JsonSerialize::json_serialize_to(&self.0, out)
    }
}

impl norito::json::JsonDeserialize for ExecutionStep {
    fn json_deserialize(
        parser: &mut norito::json::Parser<'_>,
    ) -> Result<Self, norito::json::Error> {
        ConstVec::<InstructionBox>::json_deserialize(parser).map(ExecutionStep)
    }
}
struct ExternalEntrypointRef<'a>(&'a TransactionPayload);

impl norito::core::SerializePayload for ExternalEntrypointRef<'_> {
    fn serialize(&self, writer: &mut norito::core::Encoder<'_>) -> Result<(), norito::core::Error> {
        norito::core::write_enum_tag(writer, 0)?;
        norito::core::write_len_prefixed(writer, self.0)?;
        Ok(())
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        self.0.encoded_len_hint().map(|len| {
            norito::core::enum_tag_len(0)
                .saturating_add(8)
                .saturating_add(len)
        })
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        let len = self.0.encoded_len_exact()?;
        Some(
            norito::core::enum_tag_len(0)
                .saturating_add(norito::core::len_prefix_len(len))
                .saturating_add(len),
        )
    }
}
/// One field's bare fixed V1 encoding, written verbatim.
struct EncodedField<'a>(&'a [u8]);

impl norito::core::SerializePayload for EncodedField<'_> {
    fn serialize(&self, writer: &mut norito::core::Encoder<'_>) -> Result<(), norito::core::Error> {
        writer.write_all(self.0)?;
        Ok(())
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        Some(self.0.len())
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        Some(self.0.len())
    }
}

/// The derived layout of [`SignedTransaction`] over its pre-encoded fields.
struct EncodedSignedEnvelope<'a> {
    signature: &'a [u8],
    payload: &'a [u8],
    bundle: &'a [u8],
    witness: &'a [u8],
}

impl norito::core::SerializePayload for EncodedSignedEnvelope<'_> {
    fn serialize(&self, writer: &mut norito::core::Encoder<'_>) -> Result<(), norito::core::Error> {
        norito::core::write_len_prefixed(writer, &EncodedField(self.signature))?;
        norito::core::write_len_prefixed(writer, &EncodedField(self.payload))?;
        norito::core::write_len_prefixed(writer, &EncodedField(self.bundle))?;
        norito::core::write_len_prefixed(writer, &EncodedField(self.witness))?;
        Ok(())
    }
}

/// [`ExternalEntrypointRef`] over a pre-encoded payload.
struct EncodedExternalEntrypoint<'a>(&'a [u8]);

impl norito::core::SerializePayload for EncodedExternalEntrypoint<'_> {
    fn serialize(&self, writer: &mut norito::core::Encoder<'_>) -> Result<(), norito::core::Error> {
        norito::core::write_enum_tag(writer, 0)?;
        norito::core::write_len_prefixed(writer, &EncodedField(self.0))?;
        Ok(())
    }
}

impl TransactionBuilder {
    fn new_with_time(
        domain: TransactionDomain,
        authority: AccountId,
        creation_time_ms: u64,
        fee_payment: FeePaymentIntent,
    ) -> Self {
        let construction = match domain {
            TransactionDomain::Network(_) => TransactionConstruction::Ordinary,
            TransactionDomain::Genesis => TransactionConstruction::Genesis,
        };
        Self {
            payload: TransactionPayload {
                domain,
                authority,
                creation_time_ms,
                nonce: None,
                time_to_live_ms: Some(
                    NonZeroU64::new(
                        u64::try_from(DEFAULT_TRANSACTION_TIME_TO_LIVE.as_millis())
                            .expect("default transaction TTL fits in u64 milliseconds"),
                    )
                    .expect("default transaction TTL is non-zero"),
                ),
                instructions: Vec::<InstructionBox>::new().into(),
                fee_payment,
                metadata: Metadata::default(),
                attachments: None,
            },
            multisig_signatures: None,
            construction,
        }
    }
    /// Construct [`Self`], using the time from [`TimeSource`]
    // we don't want to expose this to non-tests
    #[inline]
    pub fn new_with_time_source(
        network_id: NetworkId,
        authority: AccountId,
        time_source: &TimeSource,
        fee_payment: FeePaymentIntent,
    ) -> Self {
        let creation_time_ms = time_source
            .get_unix_time()
            .as_millis()
            .try_into()
            .expect("INTERNAL BUG: Unix timestamp exceedes u64::MAX");
        Self::new_with_time(
            TransactionDomain::Network(network_id),
            authority,
            creation_time_ms,
            fee_payment,
        )
    }
    /// Construct [`Self`] with the exact signature-bound fee payment intent.
    #[inline]
    pub fn new(network_id: NetworkId, authority: AccountId, fee_payment: FeePaymentIntent) -> Self {
        Self::new_with_time_source(
            network_id,
            authority,
            &TimeSource::new_system(),
            fee_payment,
        )
    }
    /// Construct a transaction carrying the explicit genesis-only domain.
    ///
    /// Runtime admission rejects this domain. Genesis construction and
    /// validation are the only callers that may use it.
    #[inline]
    pub fn new_genesis(authority: AccountId, fee_payment: FeePaymentIntent) -> Self {
        Self::new_genesis_with_time_source(authority, &TimeSource::new_system(), fee_payment)
    }
    /// Construct a genesis-domain transaction using an explicit time source.
    #[inline]
    pub fn new_genesis_with_time_source(
        authority: AccountId,
        time_source: &TimeSource,
        fee_payment: FeePaymentIntent,
    ) -> Self {
        let creation_time_ms = time_source
            .get_unix_time()
            .as_millis()
            .try_into()
            .expect("INTERNAL BUG: Unix timestamp exceedes u64::MAX");
        Self::new_with_time(
            TransactionDomain::Genesis,
            authority,
            creation_time_ms,
            fee_payment,
        )
    }
}
include!("signed/builder_construction.rs");
impl TransactionBuilder {
    /// Borrow the exact unsigned payload currently held by this builder.
    #[must_use]
    pub const fn payload(&self) -> &TransactionPayload {
        &self.payload
    }
    /// Set instructions for this transaction
    pub fn with_instructions<I>(mut self, instructions: impl IntoIterator<Item = I>) -> Self
    where
        I: Into<InstructionBox>,
    {
        self.payload.instructions = instructions
            .into_iter()
            .map(Into::into)
            .collect::<Vec<InstructionBox>>()
            .into();
        self.rebind_attachments();
        self
    }
    /// Add IVM bytecode to this transaction
    pub fn with_bytecode(mut self, bytecode: IvmBytecode) -> Self {
        self.payload.instructions = bytecode.into();
        self.rebind_attachments();
        self
    }
    /// Set executable for this transaction
    pub fn with_executable(mut self, executable: Executable) -> Self {
        self.payload.instructions = executable;
        self.rebind_attachments();
        self
    }
    /// Set an ordered, atomic mix of instructions and deployed-contract calls.
    ///
    /// An empty iterator can be represented for decoding symmetry but is
    /// rejected by transaction admission.
    pub fn with_executable_batch<I>(mut self, items: impl IntoIterator<Item = I>) -> Self
    where
        I: Into<crate::transaction::ExecutableBatchItem>,
    {
        self.payload.instructions = Executable::Batch(
            items
                .into_iter()
                .map(Into::into)
                .collect::<Vec<crate::transaction::ExecutableBatchItem>>()
                .into(),
        );
        self.rebind_attachments();
        self
    }
    /// Adds metadata to this transaction
    pub fn with_metadata(mut self, metadata: Metadata) -> Self {
        self.payload.metadata = metadata;
        self.rebind_attachments();
        self
    }
    /// Set the required signature-bound fee payer and charge limits.
    pub fn with_fee_payment_intent(mut self, intent: FeePaymentIntent) -> Self {
        self.payload.fee_payment = intent;
        self.rebind_attachments();
        self
    }
    /// Attach multisig signatures for a multisig authority.
    pub fn with_multisig_signatures(mut self, signatures: MultisigSignatures) -> Self {
        self.multisig_signatures = Some(signatures);
        self
    }
    /// Set nonce for this transaction
    pub fn set_nonce(&mut self, nonce: NonZeroU32) -> &mut Self {
        self.payload.nonce = Some(nonce);
        self.rebind_attachments();
        self
    }
    /// Set time-to-live for this transaction
    ///
    /// A zero duration leaves the builder with an invalid missing lifetime; fallible
    /// payload/signing workflows then return [`TransactionSignatureError::MissingTimeToLive`].
    pub fn set_ttl(&mut self, time_to_live: Duration) -> &mut Self {
        let ttl: u64 = time_to_live
            .as_millis()
            .try_into()
            .expect("INTERNAL BUG: Unix timestamp exceedes u64::MAX");
        self.payload.time_to_live_ms = NonZeroU64::new(ttl);
        self.rebind_attachments();
        self
    }
    /// Set creation time of transaction
    pub fn set_creation_time(&mut self, value: Duration) -> &mut Self {
        self.payload.creation_time_ms = u64::try_from(value.as_millis())
            .expect("INTERNAL BUG: Unix timestamp exceedes u64::MAX");
        self.rebind_attachments();
        self
    }
    /// Encode the transaction payload to canonical Norito bytes.
    ///
    /// This is the byte sequence external signers should receive before
    /// applying Iroha's typed transaction prehash.
    #[must_use]
    pub fn encode_payload(&self) -> Vec<u8> {
        norito::codec::encode_adaptive(&self.payload)
    }
    /// Return the canonical prehash signed by transaction signatures.
    #[must_use]
    pub fn payload_hash(&self) -> Hash {
        Hash::from(HashOf::new(&self.payload))
    }
    /// Return the canonical prehash signed by transaction signatures as raw bytes.
    #[must_use]
    pub fn payload_hash_bytes(&self) -> [u8; Hash::LENGTH] {
        *HashOf::new(&self.payload).as_ref()
    }
    /// Canonical external transaction identifier for this exact unsigned intent.
    ///
    /// This matches [`SignedTransaction::hash_as_entrypoint`] after signing.
    /// Authorization proofs are excluded from transaction identity, so callers
    /// can reconcile a prepared input before receiving a signature. This is
    /// distinct from [`Self::payload_hash`], the prehash signed by the authority.
    #[must_use]
    pub fn hash_as_entrypoint(&self) -> HashOf<TransactionEntrypoint> {
        let entry_hash = HashOf::new(&ExternalEntrypointRef(&self.payload));
        HashOf::from_untyped_unchecked(Hash::from(entry_hash))
    }
    /// Build a signed transaction from a signature produced by an external signer.
    ///
    /// The signature is not trusted blindly by this constructor. Callers that
    /// receive signatures over the wire should verify the returned transaction
    /// with [`SignedTransaction::verify_signature`] before submitting it.
    ///
    /// The transaction carries the authority's witness (section 5.2), read
    /// from the controller its `AccountId` embeds.
    ///
    /// TODO(account-id cutover): an ID no longer yields its controller, so
    /// this is deleted at the flip, after a series commit has moved every
    /// caller to [`Self::try_build_with_signature`] (section 4).
    ///
    /// # Panics
    ///
    /// Only for an authority whose key was wiped by
    /// `AccountId::zeroize_for_confidential_discard`, which no builder holds.
    #[must_use]
    pub fn build_with_signature(self, signature: Signature) -> SignedTransaction {
        let witness = AuthorityWitness::try_from_controller(self.payload.authority.controller())
            .expect("a transaction authority's keys expose their algorithm and payload");
        self.build_with_witness(signature, witness)
    }
    /// The signed transaction of `signature` carrying `witness`, unchecked.
    fn build_with_witness(
        self,
        signature: Signature,
        witness: AuthorityWitness,
    ) -> SignedTransaction {
        SignedTransaction {
            signature: TransactionSignature(SignatureOf::from_signature(signature)),
            payload: self.payload,
            multisig_signatures: self.multisig_signatures,
            authority_witness: witness,
            entrypoint_hash: EntrypointHashMemo::default(),
        }
    }
    /// Try to sign transaction with provided key pair.
    ///
    /// # Errors
    ///
    /// Returns an error when the supplied key does not control the exact
    /// signature-bound authority or the signature backend cannot sign.
    pub fn try_sign(
        self,
        private_key: &iroha_crypto::PrivateKey,
    ) -> Result<SignedTransaction, TransactionSignatureError> {
        self.sign_single(private_key, |payload| {
            SignatureOf::try_new(private_key, payload)
        })
    }
    /// Try to sign the transaction's payload as encoded in an explicit Norito layout.
    ///
    /// The signature covers the payload's typed hash in `layout`
    /// ([`iroha_crypto::HashOf::try_new_with_layout`]), so it verifies only against that
    /// encoding. [`norito::core::WireLayout::Compact`] signs exactly what [`Self::try_sign`]
    /// signs.
    ///
    /// TODO(dense-activation): nodes verify dense signatures only once a governed selection
    /// activates the dense layout for transactions (`specs/live_runtime_upgrades.md`).
    ///
    /// # Errors
    ///
    /// As [`Self::try_sign`].
    pub fn try_sign_with_layout(
        self,
        private_key: &iroha_crypto::PrivateKey,
        layout: norito::core::WireLayout,
    ) -> Result<SignedTransaction, TransactionSignatureError> {
        self.sign_single(private_key, |payload| {
            SignatureOf::try_new_with_layout(private_key, payload, layout)
        })
    }
    fn sign_single(
        self,
        private_key: &iroha_crypto::PrivateKey,
        sign: impl FnOnce(
            &TransactionPayload,
        ) -> Result<SignatureOf<TransactionPayload>, iroha_crypto::Error>,
    ) -> Result<SignedTransaction, TransactionSignatureError> {
        use iroha_crypto::PublicKey;
        self.validate_payload_state()?;
        let payload = self.payload;
        let derived = PublicKey::from(private_key.clone());
        match payload.authority.bind_signer_key(&derived) {
            Ok(_) => {}
            Err(SignerKeyError::NotSingleKey(_)) => {
                return Err(TransactionSignatureError::UnsupportedMultisigAuthority);
            }
            Err(SignerKeyError::KeyMismatch | SignerKeyError::MalformedKey) => {
                return Err(TransactionSignatureError::AuthorityKeyMismatch);
            }
        }
        let authority_witness = single_key_witness(&derived)?;
        let signature =
            TransactionSignature(sign(&payload).map_err(TransactionSignatureError::from)?);
        Ok(SignedTransaction {
            signature,
            payload,
            multisig_signatures: self.multisig_signatures,
            authority_witness,
            entrypoint_hash: EntrypointHashMemo::default(),
        })
    }
    /// Sign transaction with provided key pair.
    #[must_use]
    pub fn sign(self, private_key: &iroha_crypto::PrivateKey) -> SignedTransaction {
        self.try_sign(private_key)
            .expect("signing should succeed for a valid private key and transaction payload")
    }
    /// Try to sign a transaction whose authority uses a multisig controller,
    /// with the policy its `AccountId` embeds.
    ///
    /// Signs as [`Self::try_sign_multisig_with_policy`] with that policy, so
    /// it names each signer by its member index and attaches the policy as
    /// the witness. It therefore refuses at construction what admission
    /// refused before the transaction carried a witness
    /// (`specs/account_id_commitment.md` section 4): a single-key authority,
    /// and a signer that is not a member of the policy.
    ///
    /// TODO(account-id cutover): an ID no longer yields its policy, so this is
    /// deleted at the flip, after a series commit has moved every caller to
    /// [`Self::try_sign_multisig_with_policy`] (section 4).
    ///
    /// # Errors
    ///
    /// The payload-state errors first, as before; then
    /// [`TransactionSignatureError::AuthorityPolicyMismatch`] for a single-key
    /// authority, which no policy controls;
    /// [`TransactionSignatureError::UnknownMultisigSigner`] for a signer that
    /// is not a member; otherwise as [`Self::try_sign_multisig_with_policy`].
    #[allow(single_use_lifetimes)]
    pub fn try_sign_multisig<'a>(
        self,
        signers: impl IntoIterator<Item = &'a iroha_crypto::PrivateKey>,
    ) -> Result<SignedTransaction, TransactionSignatureError> {
        self.validate_payload_state()?;
        let Some(policy) = self.payload.authority.multisig_policy().cloned() else {
            return Err(TransactionSignatureError::AuthorityPolicyMismatch);
        };
        self.try_sign_multisig_with_policy(&policy, signers)
    }
    /// Sign a transaction whose authority uses a multisig controller, with
    /// the policy its `AccountId` embeds.
    ///
    /// TODO(account-id cutover): deleted with [`Self::try_sign_multisig`];
    /// callers move to [`Self::sign_multisig_with_policy`].
    ///
    /// # Panics
    ///
    /// Panics where [`Self::try_sign_multisig`] returns an error, including
    /// for a single-key authority and for a signer that is not a member of
    /// the policy.
    #[must_use]
    #[allow(single_use_lifetimes)]
    pub fn sign_multisig<'a>(
        self,
        signers: impl IntoIterator<Item = &'a iroha_crypto::PrivateKey>,
    ) -> SignedTransaction {
        self.try_sign_multisig(signers)
            .expect("multisig signing requires at least one valid signer")
    }
    /// Try to sign a transaction whose authority is controlled by `policy`
    /// (`specs/account_id_commitment.md` section 5.2).
    ///
    /// Checks `AccountId::new_multisig(policy) == payload.authority` first,
    /// then signs the payload with each key, naming each signer by its index
    /// in `policy`'s canonical member list, merges any bundle attached with
    /// [`Self::with_multisig_signatures`], and attaches `policy` as the
    /// transaction's witness. Duplicate signers are rejected.
    ///
    /// # Errors
    ///
    /// [`TransactionSignatureError::AuthorityPolicyMismatch`] when the policy
    /// does not control the authority; the payload-state errors;
    /// [`TransactionSignatureError::NoSignatures`] when no signer keys are
    /// provided; [`TransactionSignatureError::UnknownMultisigSigner`] for a key
    /// that is not a member; [`TransactionSignatureError::NonCanonicalMultisigSignatures`]
    /// for a duplicate signer; and a signature backend's error.
    #[allow(single_use_lifetimes)]
    pub fn try_sign_multisig_with_policy<'a>(
        self,
        policy: &MultisigPolicy,
        signers: impl IntoIterator<Item = &'a iroha_crypto::PrivateKey>,
    ) -> Result<SignedTransaction, TransactionSignatureError> {
        let authority_witness = bound_policy_witness(&self.payload.authority, policy)?;
        self.validate_payload_state()?;
        let payload = self.payload;
        let mut bundle = MultisigSignatures::from_signers(&payload, policy, signers)?;
        if let Some(existing) = self.multisig_signatures {
            bundle.signatures.extend(existing.signatures);
            bundle = MultisigSignatures::new(bundle.signatures);
        }
        bundle.validate_canonical()?;
        let primary_signature = bundle
            .signatures
            .first()
            .expect("multisig signing requires at least one signer")
            .signature
            .clone();
        Ok(SignedTransaction {
            signature: TransactionSignature(primary_signature),
            payload,
            multisig_signatures: Some(bundle),
            authority_witness,
            entrypoint_hash: EntrypointHashMemo::default(),
        })
    }
    /// Sign a transaction whose authority is controlled by `policy`.
    ///
    /// # Panics
    ///
    /// Panics where [`Self::try_sign_multisig_with_policy`] fails.
    #[must_use]
    #[allow(single_use_lifetimes)]
    pub fn sign_multisig_with_policy<'a>(
        self,
        policy: &MultisigPolicy,
        signers: impl IntoIterator<Item = &'a iroha_crypto::PrivateKey>,
    ) -> SignedTransaction {
        self.try_sign_multisig_with_policy(policy, signers)
            .expect("multisig signing requires the authority's policy and a valid signer")
    }
    /// Build a multisig signed transaction from member signatures that
    /// external signers made, attaching `policy` as the transaction's witness
    /// (`specs/account_id_commitment.md` sections 5.2 and 5.4).
    ///
    /// Each entry names its signer by its index in `policy`'s canonical member
    /// list. Checks `AccountId::new_multisig(policy) == payload.authority`
    /// first, merges any bundle attached with [`Self::with_multisig_signatures`],
    /// puts the entries in member order, and then runs the bundle checks of
    /// section 5.4 that [`MultisigSignatures::from_signers`] and signature
    /// verification run: at least one entry, no member twice, and every member
    /// index inside the policy. The primary signature is the first entry's.
    /// The signatures themselves are not verified, as in
    /// [`Self::try_build_with_signature`]; callers that receive them over the
    /// wire verify the returned transaction with
    /// [`SignedTransaction::verify_signature`].
    ///
    /// # Errors
    ///
    /// [`TransactionSignatureError::AuthorityPolicyMismatch`] when the policy
    /// does not control the authority;
    /// [`TransactionSignatureError::NoSignatures`] for an empty bundle;
    /// [`TransactionSignatureError::NonCanonicalMultisigSignatures`] when a
    /// member occurs twice; and
    /// [`TransactionSignatureError::UnknownMultisigSigner`] for a member index
    /// outside the policy's member list.
    pub fn try_build_with_multisig_signatures(
        self,
        policy: &MultisigPolicy,
        signatures: MultisigSignatures,
    ) -> Result<SignedTransaction, TransactionSignatureError> {
        let authority_witness = bound_policy_witness(&self.payload.authority, policy)?;
        let mut entries = signatures.signatures;
        if let Some(existing) = self.multisig_signatures {
            entries.extend(existing.signatures);
        }
        let bundle = MultisigSignatures::new(entries);
        let primary_signature = bundle
            .signatures
            .first()
            .ok_or(TransactionSignatureError::NoSignatures)?
            .signature
            .clone();
        bundle.validate_canonical()?;
        let member_count = policy.members().len();
        if bundle
            .signatures
            .iter()
            .any(|entry| usize::from(entry.member) >= member_count)
        {
            return Err(TransactionSignatureError::UnknownMultisigSigner);
        }
        Ok(SignedTransaction {
            signature: TransactionSignature(primary_signature),
            payload: self.payload,
            multisig_signatures: Some(bundle),
            authority_witness,
            entrypoint_hash: EntrypointHashMemo::default(),
        })
    }
    /// Build a single-key signed transaction from a signature an external
    /// signer made with the key `signer`, attaching `signer` as the
    /// transaction's witness (`specs/account_id_commitment.md` section 5.2).
    ///
    /// Checks that the authority is single-key and that
    /// `AccountId::new(signer) == payload.authority`; the signature itself is
    /// not verified, as in [`Self::build_with_signature`].
    ///
    /// # Errors
    ///
    /// [`TransactionSignatureError::UnsupportedMultisigAuthority`] for a
    /// multisig authority and [`TransactionSignatureError::AuthorityKeyMismatch`]
    /// when `signer` does not control the authority. A protocol authority has
    /// no controller, so no key controls it: `AuthorityKeyMismatch`.
    pub fn try_build_with_signature(
        self,
        signature: Signature,
        signer: &PublicKey,
    ) -> Result<SignedTransaction, TransactionSignatureError> {
        match self.payload.authority.class() {
            AccountClass::SingleKey => {}
            AccountClass::Multisig => {
                return Err(TransactionSignatureError::UnsupportedMultisigAuthority);
            }
            // TODO(account-id cutover): reachable once IDs carry their class;
            // until then a protocol account reports `SingleKey` and is refused
            // below by the same binding check.
            AccountClass::Protocol => {
                return Err(TransactionSignatureError::AuthorityKeyMismatch);
            }
        }
        if !self
            .payload
            .authority
            .is_bound_to(&AccountController::Single(signer.clone()))
        {
            return Err(TransactionSignatureError::AuthorityKeyMismatch);
        }
        let witness = single_key_witness(signer)?;
        Ok(self.build_with_witness(signature, witness))
    }
    /// Build a signed transaction from an authorization made elsewhere and the
    /// authority witness that came with it (`specs/account_id_commitment.md`
    /// sections 5.1 and 6.2, Musubi compact release envelope): `signature` is
    /// the primary signature, the bundle is the one attached with
    /// [`Self::with_multisig_signatures`], if any, and `witness` is attached
    /// as carried.
    ///
    /// The witness is bound as admission binds it, before anything is
    /// returned: steps W1 to W4 of section 5.3
    /// ([`SignedTransaction::bound_authority_witness`]) and, for a multisig
    /// authority, the bundle checks of section 5.4
    /// ([`BoundAuthorityWitness::authorizing_keys`]). No key is decoded and
    /// the witness is never converted to a [`MultisigPolicy`], so a member
    /// whose algorithm this build does not implement is refused only when the
    /// transaction is verified, and only if the bundle names it, with
    /// [`TransactionSignatureError::UnsupportedImplementation`] as in
    /// admission. Signatures are not verified, as in
    /// [`Self::try_build_with_signature`]; callers that receive them over the
    /// wire verify the returned transaction with
    /// [`SignedTransaction::verify_signature`].
    ///
    /// # Errors
    ///
    /// The errors of [`SignedTransaction::bound_authority_witness`] and then
    /// of [`BoundAuthorityWitness::authorizing_keys`], in admission's order:
    /// [`TransactionSignatureError::ProtocolAuthority`],
    /// [`TransactionSignatureError::AuthorityWitnessMismatch`] for a witness
    /// of the other class or one that does not bind the authority,
    /// [`TransactionSignatureError::UnexpectedMultisigSignatures`] and
    /// [`TransactionSignatureError::MissingMultisigSignatures`] for the
    /// bundle's presence, [`TransactionSignatureError::MalformedAuthorityWitness`]
    /// for the witness's structure, and then
    /// [`TransactionSignatureError::NoSignatures`],
    /// [`TransactionSignatureError::NonCanonicalMultisigSignatures`] (members
    /// not strictly increasing, or a primary signature that is not the first
    /// entry's) and [`TransactionSignatureError::UnknownMultisigSigner`].
    pub fn try_build_with_carried_witness(
        self,
        signature: Signature,
        witness: AuthorityWitness,
    ) -> Result<SignedTransaction, TransactionSignatureError> {
        let signed = self.build_with_witness(signature, witness);
        signed.bound_authority_witness()?.authorizing_keys()?;
        Ok(signed)
    }
}
/// The single-key witness of `key`: its algorithm and payload bytes.
///
/// # Errors
///
/// [`TransactionSignatureError::AuthorityKeyMismatch`] for a key that cannot
/// expose its parts, which no key bound to an authority is.
fn single_key_witness(key: &PublicKey) -> Result<AuthorityWitness, TransactionSignatureError> {
    let (algorithm, payload) = key
        .borrowed_parts()
        .map_err(|_| TransactionSignatureError::AuthorityKeyMismatch)?;
    Ok(AuthorityWitness::single(algorithm, payload.to_vec()))
}
/// The witness of `policy`, once `policy` is checked to control `authority`.
///
/// # Errors
///
/// [`TransactionSignatureError::AuthorityPolicyMismatch`] when `policy` does
/// not control `authority`.
fn bound_policy_witness(
    authority: &AccountId,
    policy: &MultisigPolicy,
) -> Result<AuthorityWitness, TransactionSignatureError> {
    let controller = AccountController::Multisig(policy.clone());
    if !authority.is_bound_to(&controller) {
        return Err(TransactionSignatureError::AuthorityPolicyMismatch);
    }
    AuthorityWitness::try_from_controller(&controller)
        .map_err(|_| TransactionSignatureError::AuthorityPolicyMismatch)
}
#[cfg(test)]
fn test_network_id(seed: u8) -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::<crate::block::BlockHeader>::from_untyped_unchecked(
        Hash::prehashed([seed; Hash::LENGTH]),
    ))
}
#[cfg(test)]
#[path = "signed/anonymous_ballot_tests.rs"]
mod anonymous_ballot_tests;
#[cfg(test)]
#[path = "signed/authorization_tests.rs"]
mod authorization_tests;
#[cfg(test)]
#[path = "signed/encode_budget_tests.rs"]
mod encode_budget_tests;
#[cfg(all(test, feature = "fault_injection"))]
#[path = "signed/fault_injection_tests.rs"]
mod fault_injection_tests;
#[cfg(test)]
#[path = "signed/signature_codec_tests.rs"]
mod signature_codec_tests;
#[cfg(test)]
#[path = "signed_model_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "signed/ttl_tests.rs"]
mod ttl_tests;
#[cfg(test)]
#[path = "signed/wire_v1_test_support.rs"]
mod wire_v1_test_support;
include!("signed/attachments_tests.rs");
impl TransactionEntrypoint {
    /// Account authorized to initiate this transaction when one exists.
    #[inline]
    pub fn authority_opt(&self) -> Option<&AccountId> {
        match self {
            TransactionEntrypoint::External(entrypoint) => Some(entrypoint.authority()),
            TransactionEntrypoint::SealedCommitment(entrypoint) => Some(entrypoint.authority()),
            TransactionEntrypoint::SealedReveal(entrypoint) => {
                Some(entrypoint.signed_transaction().authority())
            }
            TransactionEntrypoint::AnonymousBallot(_) => None,
        }
    }
    /// Creation timestamp in milliseconds when the entrypoint carries one.
    #[inline]
    pub fn creation_time_ms(&self) -> Option<u64> {
        match self {
            TransactionEntrypoint::External(entrypoint) => {
                u64::try_from(entrypoint.creation_time().as_millis()).ok()
            }
            TransactionEntrypoint::SealedReveal(entrypoint) => {
                u64::try_from(entrypoint.signed_transaction().creation_time().as_millis()).ok()
            }
            TransactionEntrypoint::SealedCommitment(_)
            | TransactionEntrypoint::AnonymousBallot(_) => None,
        }
    }
    /// Metadata attached to the entrypoint when one exists.
    #[inline]
    pub fn metadata(&self) -> Option<&Metadata> {
        match self {
            TransactionEntrypoint::External(entrypoint) => Some(entrypoint.metadata()),
            TransactionEntrypoint::SealedReveal(entrypoint) => {
                Some(entrypoint.signed_transaction().metadata())
            }
            TransactionEntrypoint::SealedCommitment(_)
            | TransactionEntrypoint::AnonymousBallot(_) => None,
        }
    }
    /// Hash for this transaction entrypoint.
    #[inline]
    pub fn hash(&self) -> HashOf<Self> {
        match self {
            Self::External(transaction) => transaction.hash_as_entrypoint(),
            Self::SealedCommitment(_) | Self::SealedReveal(_) | Self::AnonymousBallot(_) => {
                HashOf::new(self)
            }
        }
    }
    /// Actual network execution-call hash, distinct from a sealed reveal outer identity.
    ///
    /// Result leaves and block entrypoint Merkle trees always use [`Self::hash`]. A sealed reveal,
    /// however, executes its inner signed transaction, whose call hash keys execution-scoped
    /// evidence such as native batch receipts and FASTPQ transcripts. Other network entrypoints
    /// use their canonical outer hash. Internal invocation identities belong to typed outputs.
    #[inline]
    pub fn execution_call_hash(&self) -> HashOf<Self> {
        match self {
            Self::SealedReveal(reveal) => reveal.signed_transaction().hash_as_entrypoint(),
            _ => self.hash(),
        }
    }
}
impl TransactionResult {
    /// Construct a transaction result without independent-batch receipts.
    #[inline]
    #[must_use]
    pub fn new(inner: TransactionResultInner) -> Self {
        Self(
            inner,
            Vec::new(),
            None,
            crate::smart_contract::event::ContractEmissionsV1::default(),
        )
    }
    /// Durable per-leg receipts emitted by an independently settled native transfer batch.
    #[inline]
    #[must_use]
    pub fn batch_transfer_outcomes(&self) -> &[AssetBatchTransferOutcome] {
        &self.1
    }
    /// Replace the durable per-leg receipts committed by this transaction-result leaf.
    #[inline]
    pub fn set_batch_transfer_outcomes(&mut self, outcomes: Vec<AssetBatchTransferOutcome>) {
        self.1 = outcomes;
    }
    /// Exact actual Nexus settlement committed by this result leaf.
    #[inline]
    #[must_use]
    pub fn nexus_fee_receipt(&self) -> Option<&NexusFeeReceipt> {
        self.2.as_ref()
    }
    /// Set the execution owner's actual charge before result sizing and hashing.
    #[inline]
    pub fn set_nexus_fee_receipt(&mut self, receipt: Option<NexusFeeReceipt>) {
        self.2 = receipt;
    }
    /// Actual committed native contract emissions in execution order.
    #[inline]
    #[must_use]
    pub fn contract_events(&self) -> &crate::smart_contract::event::ContractEmissionsV1 {
        &self.3
    }
    /// Install the execution owner's immutable event collection before sizing and hashing.
    #[inline]
    pub fn set_contract_events(
        &mut self,
        events: crate::smart_contract::event::ContractEmissionsV1,
    ) {
        self.3 = events;
    }
    /// Hash for this transaction result.
    #[inline]
    pub fn hash(&self) -> HashOf<Self> {
        HashOf::new(self)
    }
    /// Hash for this transaction result computed from its inner representation.
    #[inline]
    pub fn hash_from_inner(inner: &TransactionResultInner) -> HashOf<Self> {
        HashOf::new(&TransactionResult::new(inner.clone()))
    }
}
impl From<TransactionResultInner> for TransactionResult {
    #[inline]
    fn from(inner: TransactionResultInner) -> Self {
        Self::new(inner)
    }
}
impl core::ops::Deref for TransactionResult {
    type Target = TransactionResultInner;
    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl core::fmt::Display for TransactionResult {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str("TransactionResult")
    }
}
include!("signed_norito_rpc_fixture_tests.rs");

#[cfg(test)]
mod checked_container_cleanup_tests {
    //! Original owning writer refusal and nested-depth controls.
    use super::*;
    use crate::checked_container_refusal_controls::{account, audit, definition};

    #[test]
    fn original_signed_entrypoints_checked_container_retain_all_signed_variants_and_depth() {
        let key = iroha_crypto::KeyPair::from_seed(vec![61; 32], iroha_crypto::Algorithm::Ed25519);
        let authority = crate::account::AccountId::new(key.public_key().clone());
        let network =
            crate::NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
                iroha_crypto::Hash::new(b"original network"),
            ));
        let fees = FeePaymentIntent::authority(
            vec![FeeChargeLimit::new(
                FeeChargeKind::Nexus,
                definition(),
                7_u32.into(),
            )],
            None,
        );
        let tx = TransactionBuilder::new(network, authority.clone(), fees)
            .with_instructions([crate::isi::Log::new(crate::Level::INFO, "original".into())])
            .sign(key.private_key());
        audit(&TransactionEntrypoint::External(tx));
        let commitment = SealedTransactionCommitmentPayload::new(
            network,
            authority,
            iroha_crypto::Hash::new(b"sealed original"),
            3,
            7,
            None,
        );
        audit(&TransactionEntrypoint::SealedCommitment(
            SignedSealedTransactionCommitment::sign(commitment, key.private_key()),
        ));
        let fees = FeePaymentIntent::authority(
            vec![FeeChargeLimit::new(
                FeeChargeKind::Nexus,
                definition(),
                7_u32.into(),
            )],
            None,
        );
        let reveal_tx = TransactionBuilder::new(network, account(61), fees)
            .with_instructions([crate::isi::Log::new(crate::Level::INFO, "reveal".into())])
            .sign(key.private_key());
        audit(&TransactionEntrypoint::SealedReveal(
            SealedTransactionReveal::new(
                iroha_crypto::Hash::new(b"original reveal"),
                reveal_tx,
                [7; 32],
            ),
        ));
    }

    #[test]
    fn original_transaction_result_checked_container_retains_success_rejection_and_depth() {
        audit(&TransactionResult::new(Ok(Vec::default())));
        let rejection = crate::transaction::error::TransactionRejectionReason::LimitCheck(
            crate::transaction::error::TransactionLimitError {
                reason: "original rejection".into(),
            },
        );
        audit(&TransactionResult::new(Err(rejection)));
    }
}

#[cfg(test)]
mod implementation_cause_tests {
    use super::*;
    use iroha_crypto::{CryptoOperation, UnsupportedImplementation};

    #[test]
    fn transaction_signature_conversion_preserves_original_capability_and_invalid_diagnostic() {
        let original = UnsupportedImplementation {
            algorithm: Algorithm::MlDsa,
            operation: CryptoOperation::VerifySignature,
        };
        assert_eq!(
            TransactionSignatureError::from(iroha_crypto::Error::UnsupportedImplementation(
                original
            )),
            TransactionSignatureError::UnsupportedImplementation(original)
        );
        let completed = iroha_crypto::Error::BadSignature;
        let diagnostic = completed.to_string();
        assert_eq!(
            TransactionSignatureError::from(completed),
            TransactionSignatureError::CryptoError(diagnostic)
        );
    }

    #[test]
    fn real_single_sealed_and_multisig_verification_preserve_missing_mldsa_backend() {
        fn signature<T: Encode>(
            key: Option<&iroha_crypto::KeyPair>,
            payload: &T,
        ) -> SignatureOf<T> {
            key.map_or_else(
                || SignatureOf::from_signature(Signature::try_from_bytes(&[0x51; 3309]).unwrap()),
                |key| SignatureOf::try_new(key.private_key(), payload).unwrap(),
            )
        }
        use crate::account::{MultisigMember, MultisigPolicy};
        let availability =
            Algorithm::MlDsa.require_implementation(CryptoOperation::VerifySignature);
        let key = availability.is_ok().then(|| {
            iroha_crypto::KeyPair::try_from_seed(vec![0x5D; 32], Algorithm::MlDsa).unwrap()
        });
        let public = key.as_ref().map_or_else(
            || PublicKey::from_bytes(Algorithm::MlDsa, &[0x51; 1952]).unwrap(),
            |key| key.public_key().clone(),
        );
        let expected = availability.map_err(TransactionSignatureError::UnsupportedImplementation);
        let payload = TransactionBuilder::new(
            test_network_id(0xB4),
            AccountId::new(public.clone()),
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([crate::isi::Log::new(
            crate::Level::INFO,
            "typed capability".into(),
        )])
        .payload()
        .clone();
        let single = SignedTransaction {
            entrypoint_hash: EntrypointHashMemo::default(),
            signature: TransactionSignature(signature(key.as_ref(), &payload)),
            payload,
            multisig_signatures: None,
            authority_witness: single_key_witness(&public).unwrap(),
        };
        assert_eq!(single.verify_signature(), expected);
        let payload = SealedTransactionCommitmentPayload::new(
            test_network_id(0xB4),
            AccountId::new(public.clone()),
            Hash::new(b"typed capability commitment"),
            3,
            7,
            None,
        );
        let sealed = SignedSealedTransactionCommitment {
            signature: signature(key.as_ref(), &payload),
            payload,
            authority_key: single_key_witness(&public).unwrap(),
        };
        assert_eq!(sealed.verify_signature(), expected);
        let policy = MultisigPolicy::new(1, vec![MultisigMember::new(public, 1).unwrap()]).unwrap();
        let witness =
            AuthorityWitness::try_from_controller(&AccountController::Multisig(policy.clone()))
                .unwrap();
        let payload = TransactionBuilder::new(
            test_network_id(0xB4),
            AccountId::new_multisig(policy),
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([crate::isi::Log::new(
            crate::Level::INFO,
            "typed multisig capability".into(),
        )])
        .payload()
        .clone();
        let signature = signature(key.as_ref(), &payload);
        let multisig = SignedTransaction {
            entrypoint_hash: EntrypointHashMemo::default(),
            signature: TransactionSignature(signature.clone()),
            payload,
            multisig_signatures: Some(MultisigSignatures::new(vec![MultisigSignature::new(
                0, signature,
            )])),
            authority_witness: witness,
        };
        assert_eq!(multisig.verify_signature(), expected);
    }
}
