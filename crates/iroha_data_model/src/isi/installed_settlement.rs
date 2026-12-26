//! Definitions selected by the installed private settlement root (5046773326).
//!
//! The selected wire ID or storage definition fixes the decoder. A certificate's
//! signed delta commits to each IPNE output. Replacing one with a hybrid output
//! would invalidate the complete Prepare digest and both phase certificates.
//! Historical receipts therefore retain the installed body under an explicit tag.
//! Outstanding locks must drain under the selection that admitted them.

use iroha_crypto::Hash;
use iroha_schema::IntoSchema;
use norito::codec::{Decode, Encode};

use crate::{
    DeriveJsonDeserialize, DeriveJsonSerialize,
    nexus::{
        self as current, AtomicPrivateSettlementV1, PrivateSettlementAuthorityCatalogV1,
        PrivateSettlementDeltaV1, PrivateSettlementPhaseBodyV1,
    },
};

/// Installed BLS-normal phase certificate for one logical leg slot.
#[derive(
    Clone,
    Debug,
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
#[derive(norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_data_model::nexus::private_settlement::PrivateSettlementPhaseCertificateV1"
)]
pub struct PrivateSettlementPhaseCertificateV1 {
    /// Exact signed phase body.
    pub body: PrivateSettlementPhaseBodyV1,
    /// Logical leg-slot index resolved through the catalog's `leg_roster_indices` map.
    pub authority_catalog_index: u8,
    /// Four-bit LSB-first signer bitmap.
    pub signers_bitmap: u8,
    /// Compressed aggregate BLS-normal signature.
    pub aggregate_signature: Vec<u8>,
}

/// Installed complete all-Prepare barrier in canonical leg order.
#[derive(
    Clone,
    Debug,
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
#[derive(norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_data_model::nexus::private_settlement::PrivateSettlementPrepareBarrierV1"
)]
pub struct PrivateSettlementPrepareBarrierV1 {
    /// Barrier wire version.
    pub version: u8,
    /// Exact finalized public manifest.
    pub manifest: AtomicPrivateSettlementV1,
    /// Compact participant authority catalog with one logical slot per leg.
    pub authority_catalog: PrivateSettlementAuthorityCatalogV1,
    /// Every fixed-shape delta in canonical leg order.
    pub deltas: Vec<PrivateSettlementDeltaV1>,
    /// Every cryptographically valid Prepare QC in canonical leg order.
    pub prepare_certificates: Vec<PrivateSettlementPhaseCertificateV1>,
    /// Canonical digest of all preceding fields except `version`.
    pub prepared_bundle_digest: Hash,
}

/// Installed public delta and phase certificates for one leg.
#[derive(
    Clone,
    Debug,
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
#[derive(norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_data_model::nexus::private_settlement::PrivateSettlementLegReceiptV1"
)]
pub struct PrivateSettlementLegReceiptV1 {
    /// Fixed-shape public state delta.
    pub delta: PrivateSettlementDeltaV1,
    /// Participant Prepare certificate.
    pub prepare: PrivateSettlementPhaseCertificateV1,
    /// Participant Commit certificate.
    pub commit: PrivateSettlementPhaseCertificateV1,
}

/// Installed pre-finality bundle, without a consensus-assigned height.
#[derive(
    Clone,
    Debug,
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
#[derive(norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_data_model::nexus::private_settlement::PrivateSettlementCommitBundleV1"
)]
pub struct PrivateSettlementCommitBundleV1 {
    /// Carrier wire version.
    pub version: u8,
    /// Exact public manifest.
    pub manifest: AtomicPrivateSettlementV1,
    /// Compact participant authority catalog with one logical slot per leg.
    pub authority_catalog: PrivateSettlementAuthorityCatalogV1,
    /// One Prepare/Commit-certified row per canonical participant leg.
    pub legs: Vec<PrivateSettlementLegReceiptV1>,
}

/// Installed terminal receipt with its consensus-assigned finalization height.
#[derive(
    Clone,
    Debug,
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
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::private_settlement::PrivateSettlementReceiptV1")]
pub struct PrivateSettlementReceiptV1 {
    /// Receipt wire version.
    pub version: u8,
    /// Exact public manifest.
    pub manifest: AtomicPrivateSettlementV1,
    /// Compact participant authority catalog with one logical slot per leg.
    pub authority_catalog: PrivateSettlementAuthorityCatalogV1,
    /// One finalized leg record per canonical participant leg.
    pub legs: Vec<PrivateSettlementLegReceiptV1>,
    /// Global height at which every delta became active atomically.
    pub finalized_height: u64,
}

isi! {
    /// Register one complete all-Prepare barrier as globally replicated control locks.
    ///
    /// This sponsor-authorized control carrier runs before Commit voting. It
    /// contains only the already-public manifest, opaque fixed-shape deltas,
    /// compact authority catalog, and Prepare QCs. Execution requires each
    /// leg's anchor to be a retained root of its pool inside the anchor window,
    /// reserves note-tree capacity for the leg, and locks every referenced
    /// nullifier, output commitment, and one-time recipient until exact
    /// finalization, abort, or expiry reconciliation. No lock covers a pool
    /// head; finalization appends to the head current at that block.
    /// An account-bridge bundle carries the exact ordinary-account plan that its
    /// Finalize will carry, so the reservation for that Finalize covers it.
    #[derive (DeriveJsonSerialize , DeriveJsonDeserialize)]
    #[norito(deny_unknown_fields)]
    #[norito_schema(name = "iroha_data_model::isi::private_settlement::RegisterAtomicPrivateSettlementPrepareV1")]
    pub struct RegisterAtomicPrivateSettlementPrepareV1 {
        /// Independently ordered normal-account endpoints for a bridge bundle.
        #[norito(required)]
        pub account_batch: Option<crate::nexus::account_bridge::PrivateSettlementAccountBatchV1>,
        /// Complete cryptographically certified all-Prepare barrier.
        pub barrier: PrivateSettlementPrepareBarrierV1,
    }
}

impl crate::seal::Instruction for RegisterAtomicPrivateSettlementPrepareV1 {}

impl RegisterAtomicPrivateSettlementPrepareV1 {
    /// Canonical first-release Norito instruction identifier.
    pub const WIRE_ID: &'static str = "iroha.private_settlement.register_atomic_prepare.v1";
}

isi! {
    /// Finalize one complete, committee-certified private settlement bundle.
    ///
    /// Consensus accepts this instruction only as the exact direct instruction
    /// of a transaction signed by the manifest sponsor with the identical fee
    /// intent. Core then validates every participant certificate and applies all
    /// opaque state deltas in one ledger state transaction.
    #[derive (DeriveJsonSerialize , DeriveJsonDeserialize)]
    #[norito(deny_unknown_fields)]
    #[norito_schema(name = "iroha_data_model::isi::private_settlement::FinalizeAtomicPrivateSettlementV1")]
    pub struct FinalizeAtomicPrivateSettlementV1 {
        /// Independently ordered normal-account endpoints for a bridge receipt.
        #[norito(required)]
        pub account_batch: Option<crate::nexus::account_bridge::PrivateSettlementAccountBatchV1>,
        /// Complete compact certified bundle for every canonical participant leg.
        pub commit_bundle: PrivateSettlementCommitBundleV1,
    }
}

impl crate::seal::Instruction for FinalizeAtomicPrivateSettlementV1 {}

impl FinalizeAtomicPrivateSettlementV1 {
    /// Canonical first-release Norito instruction identifier.
    pub const WIRE_ID: &'static str = "iroha.private_settlement.finalize_atomic_bundle.v1";
}

/// A checked, canonical installed receipt frame.
///
/// An explicit frame keeps the installed receipt's schema independent of the
/// successor receipt with the same leaf name. No caller can supply unchecked
/// bytes, including through the binary or JSON decoders.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields, validate = "Self::checked")]
#[norito_schema(name = "iroha_data_model::isi::installed_settlement::InstalledReceiptFrameV1")]
pub struct InstalledReceiptFrameV1 {
    #[norito(json = "crate::isi::installed_settlement::receipt_frame_json")]
    canonical: Vec<u8>,
}

// Norito's binary validation hook does not apply to the JSON field decoder.
// Keep the same canonical byte array and reject its length before allocation.
mod receipt_frame_json {
    use norito::json::{
        BoundedJsonError, Error, JsonDeserialize as _, JsonSerialize as _, JsonWriteSink, Parser,
    };

    use super::{InstalledReceiptFrameV1, current};

    pub(super) fn serialize(bytes: &[u8], out: &mut String) {
        bytes.json_serialize(out);
    }

    pub(super) fn serialize_bounded(
        bytes: &[u8],
        out: &mut dyn JsonWriteSink,
    ) -> Result<(), BoundedJsonError> {
        bytes.json_serialize_to(out)
    }

    pub(super) fn deserialize(parser: &mut Parser<'_>) -> Result<Vec<u8>, Error> {
        let canonical = parser.parse_array_with(
            |count| {
                if count > current::PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1 {
                    return Err(Error::Message("oversized installed receipt frame".into()));
                }
                norito::core::reserve_decode_allocation(count)
                    .map_err(Error::from_decode_resource)?;
                let mut bytes = Vec::new();
                bytes.try_reserve_exact(count).map_err(|_| {
                    Error::from_decode_resource(norito::Error::AllocationFailed {
                        bytes: u64::try_from(count).unwrap_or(u64::MAX),
                    })
                })?;
                Ok(bytes)
            },
            u8::json_deserialize,
            Vec::push,
        )?;
        InstalledReceiptFrameV1 { canonical }
            .checked()
            .map(|frame| frame.canonical)
            .map_err(Error::from_decode_resource)
    }
}

/// Receipt storage selected after the committee and output codec change.
///
/// The discriminant separates immutable installed history from newly executed
/// receipts. Only the current variant may be constructed by new finalizations.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(
    tag = "definition",
    content = "receipt",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[norito_schema(
    name = "iroha_data_model::isi::installed_settlement::PrivateSettlementReceiptRecordV1"
)]
pub enum PrivateSettlementReceiptRecordV1 {
    /// The exact receipt admitted by the installed selection.
    Installed(InstalledReceiptFrameV1),
    /// Receipt produced with the successor committee and output codecs.
    Current(current::PrivateSettlementReceiptV1),
}

/// Refusal to reinterpret a signed settlement or alter a storage identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MigrationError {
    /// The storage key differs from the manifest's bundle identifier.
    #[error("private settlement storage key does not match its bundle")]
    WrongKey,
    /// The installed receipt exceeds its original bound.
    #[error("installed private settlement receipt exceeds its canonical size limit")]
    ReceiptTooLarge,
    /// The manifest, delta or authority catalog violates an installed invariant.
    #[error("invalid installed private settlement evidence")]
    InvalidEvidence,
    /// A certificate does not bind to its leg or to the complete Prepare set.
    #[error("installed private settlement certificate binding mismatch")]
    BindingMismatch,
    /// A validator proof of possession or BLS quorum signature failed.
    #[error("invalid installed private settlement authority or signature")]
    InvalidSignature,
    /// IPNE and hybrid ciphertexts cannot attest to the same certified delta.
    #[error("settle or expire installed private settlement locks before switching output codecs")]
    DrainRequired,
}

impl InstalledReceiptFrameV1 {
    fn checked(self) -> Result<Self, norito::Error> {
        // The enclosing decoder must see a caller's refusal with its original
        // resource identity. Only a failed evidence check is a new verdict.
        self.verified(core::convert::identity, |_| {
            norito::Error::NonCanonicalEncoding
        })?;
        Ok(self)
    }

    /// Borrow the installed canonical frame, including its original header.
    #[must_use]
    pub fn canonical_bytes(&self) -> &[u8] {
        &self.canonical
    }

    /// Read the installed body and verify its public evidence.
    ///
    /// # Errors
    ///
    /// Rejects an oversized, noncanonical or invalid installed receipt.
    pub fn receipt(&self) -> Result<PrivateSettlementReceiptV1, MigrationError> {
        self.verified(|_| MigrationError::InvalidEvidence, core::convert::identity)
    }

    fn verified<E>(
        &self,
        on_decode: impl FnOnce(norito::Error) -> E,
        on_evidence: impl FnOnce(MigrationError) -> E,
    ) -> Result<PrivateSettlementReceiptV1, E> {
        if self.canonical.len() > current::PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1 {
            return Err(on_evidence(MigrationError::ReceiptTooLarge));
        }
        let receipt = norito::core::decode_nested_attempt(|| {
            norito::decode_canonical::<PrivateSettlementReceiptV1>(&self.canonical)
        })
        .map_err(on_decode)?;
        receipt.validate_evidence().map_err(on_evidence)?;
        Ok(receipt)
    }
}

impl PrivateSettlementReceiptV1 {
    /// Retain the original authenticated public receipt under the same bundle key.
    ///
    /// Verification binds both phase signatures to the rosters present here. The
    /// authenticated source state establishes which rosters governed those routes.
    ///
    /// # Errors
    ///
    /// Rejects a substituted key, oversized frame, invalid binding or bad signature.
    pub fn migrate(self, key: &Hash) -> Result<PrivateSettlementReceiptRecordV1, MigrationError> {
        if key != &self.manifest.bundle_id {
            return Err(MigrationError::WrongKey);
        }
        if norito::canonical_frame_len(&self).map_err(|_| MigrationError::InvalidEvidence)?
            > current::PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1
        {
            return Err(MigrationError::ReceiptTooLarge);
        }
        self.validate_evidence()?;
        let canonical =
            norito::encode_canonical(&self).map_err(|_| MigrationError::InvalidEvidence)?;
        Ok(PrivateSettlementReceiptRecordV1::Installed(
            InstalledReceiptFrameV1 { canonical },
        ))
    }
}

impl PrivateSettlementPrepareBarrierV1 {
    /// Require installed locks to settle, abort or expire before activation.
    ///
    /// # Errors
    ///
    /// Always refuses a live obligation. A hybrid delta needs new certificates.
    pub fn migrate(
        self,
        key: &Hash,
    ) -> Result<current::PrivateSettlementPrepareBarrierV1, MigrationError> {
        if key != &self.manifest.bundle_id {
            return Err(MigrationError::WrongKey);
        }
        Err(MigrationError::DrainRequired)
    }
}

impl TryFrom<RegisterAtomicPrivateSettlementPrepareV1>
    for super::private_settlement::RegisterAtomicPrivateSettlementPrepareV1
{
    type Error = MigrationError;

    fn try_from(_: RegisterAtomicPrivateSettlementPrepareV1) -> Result<Self, Self::Error> {
        Err(MigrationError::DrainRequired)
    }
}

impl TryFrom<FinalizeAtomicPrivateSettlementV1>
    for super::private_settlement::FinalizeAtomicPrivateSettlementV1
{
    type Error = MigrationError;

    fn try_from(_: FinalizeAtomicPrivateSettlementV1) -> Result<Self, Self::Error> {
        Err(MigrationError::DrainRequired)
    }
}
#[cfg(test)]
mod tests;
mod validation;
