//! Incentive and treasury data structures surfaced by the `SoraNet` anonymity layer.
//!
//! The types defined here capture the artefacts required by SNNet-7 to design a staking and
//! reward programme for relays. They provide Norito-serialisable policy descriptors, bandwidth
//! proofs produced by blinded measurement clients, epoch-level performance summaries, and payout
//! instructions targeting the XOR ledger (Sora Credits). Runtime components populate these
//! payloads so the treasury can remunerate reliable relays deterministically while exposing the
//! necessary observability hooks.
use super::{Digest32, RelayId};

use crate::{DeriveJsonDeserialize, DeriveJsonSerialize};
use crate::{
    NetworkId,
    account::{AccountId, SignerKeyError},
    asset::{AssetDefinitionId, AssetId},
    isi::{InstructionBox, Transfer},
};
use iroha_crypto::{PrivateKey, PublicKey, Signature};
use iroha_model_base::metadata::Metadata;
use iroha_primitives::numeric::Quantity;
use iroha_schema::IntoSchema;
use norito::codec::{Decode, Encode};

use norito::json::{self, JsonDeserialize, JsonSerialize, Parser};
/// Identifier assigned to blinded measurement clients.
pub type MeasurementId = Digest32;
/// Purpose of a bandwidth proof signature. No other use of a verifier key signs under it.
const BANDWIDTH_PROOF_CONTEXT: &str = "iroha.soranet.relay-bandwidth-proof.v1";
/// Canonical payload signed by a blinded measurement client for relay bandwidth proofs.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Decode,
    Encode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::soranet::incentives::RelayBandwidthProofPayloadV1")]
pub struct RelayBandwidthProofPayloadV1 {
    /// Genesis lineage of the network whose relay was measured.
    pub network_id: NetworkId,
    /// Relay fingerprint for which the bandwidth was measured.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub relay_id: RelayId,
    /// Identifier of the blinded measurement flow.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub measurement_id: MeasurementId,
    /// Epoch against which the measurement is recorded.
    pub epoch: u32,
    /// Total verified bytes relayed during the measurement window.
    pub verified_bytes: u128,
    /// Account authorised to operate the measurement client.
    pub verifier_id: AccountId,
    /// Timestamp (seconds since UNIX epoch) when the proof was sealed.
    pub issued_at_unix: u64,
    /// Confidence metadata associated with the measurement window.
    pub confidence: BandwidthConfidenceV1,
    /// Optional metadata surfaced to treasury/observability dashboards.
    #[norito(default)]
    pub metadata: Metadata,
}
impl RelayBandwidthProofPayloadV1 {
    /// Digest that the verifier signs: the canonical payload under the fixed purpose.
    fn signing_digest(&self) -> Result<Digest32, iroha_crypto::Error> {
        let wire = norito::encode_canonical(self)
            .map_err(|error| iroha_crypto::Error::Other(error.to_string()))?;
        Ok(blake3::derive_key(BANDWIDTH_PROOF_CONTEXT, &wire))
    }
}
/// Errors raised during relay bandwidth proof signature verification.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum RelayBandwidthProofSignatureError {
    /// The carried verifier key does not bind `verifier_id`: the verifier is a
    /// multisig or protocol account, or the key is another account's
    /// (`specs/account_id_commitment.md` section 6.2). Reported before the
    /// signature is verified.
    #[error("relay bandwidth proof verifier key does not match the verifier")]
    VerifierKeyMismatch,
    /// The verifier signature is malformed or does not verify.
    #[error("relay bandwidth proof signature verification failed: {0}")]
    Signature(#[from] iroha_crypto::Error),
}
/// Bond requirement and uptime floor for relays.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Decode,
    Encode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
pub struct RelayBondPolicyV1 {
    /// Minimum bond (denominated in XOR) required for relays that expose an exit hop.
    pub minimum_exit_bond: Quantity,
    /// XOR asset definition used for bonding and payouts.
    pub bond_asset_id: AssetDefinitionId,
    /// Minimum uptime ratio (per mille). An epoch below it earns nothing.
    pub uptime_floor_per_mille: u16,
}
impl RelayBondPolicyV1 {
    /// Returns `true` when the configured uptime floor exceeds 100%.
    #[must_use]
    pub const fn uptime_floor_is_strict(&self) -> bool {
        self.uptime_floor_per_mille > 1_000
    }
}
/// Ledger entry recording the bond posted by a `SoraNet` relay.
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::soranet::incentives::RelayBondLedgerEntryV1")]
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Decode,
    Encode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
pub struct RelayBondLedgerEntryV1 {
    /// Relay fingerprint as advertised in the directory.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub relay_id: RelayId,
    /// Total bond locked for the relay.
    pub bonded_amount: Quantity,
    /// Asset used for the bond (must match [`RelayBondPolicyV1::bond_asset_id`]).
    pub bond_asset_id: AssetDefinitionId,
    /// UNIX timestamp when the bond became active.
    pub bonded_since_unix: u64,
    /// Indicates whether the relay currently advertises exit capability.
    pub exit_capable: bool,
}
impl RelayBondLedgerEntryV1 {
    /// Returns `true` when an exit-capable relay satisfies the policy-defined minimum bond.
    #[must_use]
    pub fn meets_exit_minimum(&self, policy: &RelayBondPolicyV1) -> bool {
        if !self.exit_capable {
            return true;
        }
        if self.bond_asset_id != policy.bond_asset_id {
            return false;
        }
        self.bonded_amount >= policy.minimum_exit_bond
    }
}
/// Confidence metadata attached to a bandwidth proof.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Decode, Encode, IntoSchema)]
#[norito(tag = "status", content = "details")]
#[derive(DeriveJsonSerialize, DeriveJsonDeserialize)]
pub struct BandwidthConfidenceV1 {
    /// Number of path samples collected for the measurement window.
    pub sample_count: u16,
    /// 95th percentile jitter observed during sampling (milliseconds).
    pub jitter_p95_ms: u16,
    /// Statistical confidence expressed as per-mille (`1_000` == 100%).
    pub confidence_per_mille: u16,
}
impl BandwidthConfidenceV1 {
    /// Returns `true` when the confidence has reached full certainty (100%).
    #[must_use]
    pub const fn is_fully_confident(&self) -> bool {
        self.confidence_per_mille >= 1_000
    }
}
/// Proof emitted by a blinded measurement client verifying relay bandwidth contribution.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Decode,
    Encode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
pub struct RelayBandwidthProofV1 {
    /// Genesis lineage of the network whose relay was measured.
    pub network_id: NetworkId,
    /// Relay fingerprint for which the bandwidth was measured.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub relay_id: RelayId,
    /// Identifier of the blinded measurement flow.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub measurement_id: MeasurementId,
    /// Epoch against which the measurement is recorded.
    pub epoch: u32,
    /// Total verified bytes relayed during the measurement window.
    pub verified_bytes: u128,
    /// Account authorised to operate the measurement client.
    pub verifier_id: AccountId,
    /// Timestamp (seconds since UNIX epoch) when the proof was sealed.
    pub issued_at_unix: u64,
    /// Confidence metadata associated with the measurement window.
    pub confidence: BandwidthConfidenceV1,
    /// Signature covering the Norito payload to prevent tampering.
    pub signature: Signature,
    /// The verifier's key, carried after the signature and outside the signed
    /// payload (`specs/account_id_commitment.md` section 6.2). Private: it is
    /// read only through [`Self::verifier_key`], which binds it to
    /// [`Self::verifier_id`].
    verifier_key: PublicKey,
    /// Optional metadata surfaced to treasury/observability dashboards.
    #[norito(default)]
    pub metadata: Metadata,
}
impl RelayBandwidthProofV1 {
    /// Build and sign a relay bandwidth proof from its canonical payload.
    ///
    /// # Errors
    ///
    /// Returns [`iroha_crypto::Error::Other`] when the payload verifier does not match the signing
    /// key, or a signing error when the cryptographic backend rejects the private key.
    pub fn try_sign(
        payload: RelayBandwidthProofPayloadV1,
        private_key: &PrivateKey,
    ) -> Result<Self, iroha_crypto::Error> {
        let verifier_public_key = PublicKey::from(private_key.clone());
        if payload
            .verifier_id
            .bind_signer_key(&verifier_public_key)
            .is_err()
        {
            return Err(iroha_crypto::Error::Other(
                "relay bandwidth proof verifier_id does not match signing private key".to_owned(),
            ));
        }
        let signature = Signature::try_new(private_key, &payload.signing_digest()?)?;
        Ok(Self::new(payload, signature, verifier_public_key))
    }
    /// Assemble a proof from its signed payload, a signature produced elsewhere
    /// and the verifier's key. Nothing is checked here:
    /// [`Self::verify_signature`] binds the key and verifies the signature, as
    /// for a decoded proof.
    #[must_use]
    pub fn new(
        payload: RelayBandwidthProofPayloadV1,
        signature: Signature,
        verifier_key: PublicKey,
    ) -> Self {
        Self {
            network_id: payload.network_id,
            relay_id: payload.relay_id,
            measurement_id: payload.measurement_id,
            epoch: payload.epoch,
            verified_bytes: payload.verified_bytes,
            verifier_id: payload.verifier_id,
            issued_at_unix: payload.issued_at_unix,
            confidence: payload.confidence,
            signature,
            verifier_key,
            metadata: payload.metadata,
        }
    }
    /// Return the canonical signed payload view of this proof.
    #[must_use]
    pub fn payload(&self) -> RelayBandwidthProofPayloadV1 {
        RelayBandwidthProofPayloadV1 {
            network_id: self.network_id,
            relay_id: self.relay_id,
            measurement_id: self.measurement_id,
            epoch: self.epoch,
            verified_bytes: self.verified_bytes,
            verifier_id: self.verifier_id.clone(),
            issued_at_unix: self.issued_at_unix,
            confidence: self.confidence,
            metadata: self.metadata.clone(),
        }
    }
    /// Verify the blinded measurement client signature over the canonical proof payload, in the
    /// order of `specs/account_id_commitment.md` section 6.2: the verifier's class and the
    /// carried key's binding, then the signature. The caller must also compare [`Self::network_id`]
    /// with its own network.
    ///
    /// # Errors
    ///
    /// Returns [`RelayBandwidthProofSignatureError`] when the carried verifier key does not bind
    /// the verifier, the signature payload is malformed, or signature verification fails.
    pub fn verify_signature(&self) -> Result<(), RelayBandwidthProofSignatureError> {
        let verifier_public_key = self
            .verifier_key()
            .map_err(|_| RelayBandwidthProofSignatureError::VerifierKeyMismatch)?;
        let signature =
            super::signature_for_public_key_algorithm(verifier_public_key, &self.signature)?;
        signature.verify(verifier_public_key, &self.payload().signing_digest()?)?;
        Ok(())
    }
    /// The carried verifier key, once it binds [`Self::verifier_id`] as
    /// `AccountId::new(verifier_key) == verifier_id`
    /// (`specs/account_id_commitment.md` section 6.2). The class is checked
    /// first.
    ///
    /// A verifier maps both errors to
    /// [`RelayBandwidthProofSignatureError::VerifierKeyMismatch`] before it
    /// verifies the signature.
    ///
    /// # Errors
    ///
    /// [`SignerKeyError::NotSingleKey`] for a multisig or protocol verifier,
    /// and [`SignerKeyError::KeyMismatch`] for a key that is not the
    /// verifier's.
    pub fn verifier_key(&self) -> Result<&PublicKey, SignerKeyError> {
        self.verifier_id.bind_signer_key(&self.verifier_key)
    }
    /// Returns `true` when the proof falls within the supplied epoch window.
    #[must_use]
    pub fn matches_epoch(&self, epoch: u32) -> bool {
        self.epoch == epoch
    }
}
/// Relay compliance status used when calculating rewards or penalties.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Decode, Encode, IntoSchema)]
#[allow(clippy::exhaustive_enums)]
pub enum RelayComplianceStatusV1 {
    /// Relay is in good standing with no outstanding incidents.
    Clean,
    /// Relay has minor incidents recorded but remains eligible for rewards.
    Warning,
    /// Relay is suspended or under investigation and should not be rewarded.
    Suspended,
}
impl RelayComplianceStatusV1 {
    /// Returns `true` when the relay may receive rewards.
    #[must_use]
    pub const fn is_reward_eligible(&self) -> bool {
        match self {
            Self::Clean | Self::Warning => true,
            Self::Suspended => false,
        }
    }
    #[must_use]
    fn label(self) -> &'static str {
        match self {
            Self::Clean => "clean",
            Self::Warning => "warning",
            Self::Suspended => "suspended",
        }
    }
}

impl JsonSerialize for RelayComplianceStatusV1 {
    fn json_serialize(&self, out: &mut String) {
        json::write_json_string(self.label(), out);
    }
    fn json_serialize_to(
        &self,
        out: &mut dyn json::JsonWriteSink,
    ) -> Result<(), json::BoundedJsonError> {
        json::write_json_string_to(self.label(), out)
    }
}

impl JsonDeserialize for RelayComplianceStatusV1 {
    fn json_deserialize(parser: &mut Parser<'_>) -> Result<Self, json::Error> {
        let parsed = String::json_deserialize(parser)?;
        match parsed.to_ascii_lowercase().as_str() {
            "clean" => Ok(Self::Clean),
            "warning" => Ok(Self::Warning),
            "suspended" => Ok(Self::Suspended),
            other => Err(json::Error::Message(format!(
                "invalid relay compliance status: {other}"
            ))),
        }
    }
}
/// Aggregated metrics for a relay within a specific epoch window.
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::soranet::incentives::RelayEpochMetricsV1")]
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Decode,
    Encode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
pub struct RelayEpochMetricsV1 {
    /// Relay fingerprint as advertised in the directory consensus.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub relay_id: RelayId,
    /// Epoch identifier associated with this metrics record.
    pub epoch: u32,
    /// Number of seconds the relay was observed online during the epoch.
    pub uptime_seconds: u64,
    /// Expected uptime window (seconds) for the epoch (used as denominator).
    pub scheduled_uptime_seconds: u64,
    /// Sum of verified bytes across all accepted bandwidth proofs.
    pub verified_bandwidth_bytes: u128,
    /// Compliance status recorded for the epoch.
    pub compliance: RelayComplianceStatusV1,
    /// Reward score calculated by the treasury pipeline.
    pub reward_score: u64,
    /// Lowest confidence that a verifier signed for an accepted proof (per-mille). Zero without
    /// proofs.
    pub confidence_floor_per_mille: u16,
    /// Blinded measurement identifiers attached to the record for auditability.
    #[norito(default)]
    pub measurement_ids: Vec<MeasurementId>,
    /// Optional metadata (region, rack deployment, operator hints).
    #[norito(default)]
    pub metadata: Metadata,
}
impl RelayEpochMetricsV1 {
    /// Compute the uptime ratio expressed in per-mille (0‒1000).
    #[must_use]
    pub fn uptime_ratio_per_mille(&self) -> u16 {
        if self.scheduled_uptime_seconds == 0 {
            return 0;
        }
        let ratio = u128::from(self.uptime_seconds)
            .saturating_mul(1_000)
            .checked_div(u128::from(self.scheduled_uptime_seconds))
            .unwrap_or(0);
        u16::try_from(ratio.min(1_000)).unwrap_or(1_000)
    }
    /// Returns `true` when the relay meets the uptime floor defined by the policy.
    #[must_use]
    pub fn meets_uptime_floor(&self, policy: &RelayBondPolicyV1) -> bool {
        self.uptime_ratio_per_mille() >= policy.uptime_floor_per_mille.min(1_000)
    }
}
/// Instruction surfaced to the XOR treasury for rewarding a relay.
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::soranet::incentives::RelayRewardInstructionV1")]
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Decode,
    Encode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
pub struct RelayRewardInstructionV1 {
    /// Relay fingerprint for which the payout is being issued.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub relay_id: RelayId,
    /// Epoch for which the payout applies.
    pub epoch: u32,
    /// Account that will receive the XOR payout.
    pub beneficiary: AccountId,
    /// XOR asset definition (typically the same as [`RelayBondPolicyV1::bond_asset_id`]).
    pub payout_asset_id: AssetDefinitionId,
    /// Amount of XOR awarded to the relay for the epoch.
    pub payout_amount: Quantity,
    /// Reward score used to derive the payout (mirrors [`RelayEpochMetricsV1::reward_score`]).
    pub reward_score: u64,
    /// Governance approval artefact emitted by the Sora Parliament budgeting flow.
    #[norito(json = "crate::json_helpers::fixed_bytes::option")]
    #[norito(default)]
    pub budget_approval_id: Option<Digest32>,
    /// Optional metadata (treasury notes, distribution batch ID, audit flags).
    #[norito(default)]
    pub metadata: Metadata,
}
impl RelayRewardInstructionV1 {
    /// Returns `true` when the payout amount is zero.
    #[must_use]
    pub fn is_zero_amount(&self) -> bool {
        self.payout_amount.is_zero()
    }
    /// Convert the reward instruction into a [`Transfer`] instruction from the provided treasury account.
    #[must_use]
    pub fn to_transfer_instruction(&self, treasury_account: &AccountId) -> InstructionBox {
        let asset = AssetId::new(self.payout_asset_id.clone(), treasury_account.clone());
        Transfer::asset_quantity(asset, self.payout_amount.clone(), self.beneficiary.clone()).into()
    }
}
/// Status of a relay reward dispute raised against a payout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Decode, Encode, IntoSchema)]
pub enum RelayRewardDisputeStatusV1 {
    /// Dispute has been recorded and awaits treasury review.
    Pending,
    /// Dispute was accepted and the payout will be adjusted.
    Accepted,
    /// Dispute was rejected (payout remains unchanged).
    Rejected,
}
#[allow(clippy::derivable_impls)]
impl Default for RelayRewardDisputeStatusV1 {
    fn default() -> Self {
        Self::Pending
    }
}

impl JsonSerialize for RelayRewardDisputeStatusV1 {
    fn json_serialize(&self, out: &mut String) {
        let variant = match self {
            Self::Pending => "Pending",
            Self::Accepted => "Accepted",
            Self::Rejected => "Rejected",
        };
        JsonSerialize::json_serialize(&variant, out);
    }
    fn json_serialize_to(
        &self,
        out: &mut dyn json::JsonWriteSink,
    ) -> Result<(), json::BoundedJsonError> {
        let variant = match self {
            Self::Pending => "Pending",
            Self::Accepted => "Accepted",
            Self::Rejected => "Rejected",
        };
        JsonSerialize::json_serialize_to(&variant, out)
    }
}

impl JsonDeserialize for RelayRewardDisputeStatusV1 {
    fn json_deserialize(parser: &mut Parser<'_>) -> Result<Self, json::Error> {
        let variant = String::json_deserialize(parser)?;
        match variant.as_str() {
            "Pending" => Ok(Self::Pending),
            "Accepted" => Ok(Self::Accepted),
            "Rejected" => Ok(Self::Rejected),
            other => Err(json::Error::Message(format!(
                "invalid dispute status `{other}`"
            ))),
        }
    }
}
/// Record describing a relay reward dispute submitted to the treasury.
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::soranet::incentives::RelayRewardDisputeV1")]
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Decode,
    Encode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
pub struct RelayRewardDisputeV1 {
    /// Relay fingerprint associated with the disputed payout.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub relay_id: RelayId,
    /// Epoch identifier for which the payout was calculated.
    pub epoch: u32,
    /// Account identifier of the operator submitting the dispute.
    pub submitted_by: AccountId,
    /// UNIX timestamp when the dispute was filed.
    pub submitted_at_unix: u64,
    /// Original payout instruction that triggered the dispute.
    pub original_instruction: RelayRewardInstructionV1,
    /// Requested amount (in XOR) the operator believes should have been paid out.
    pub requested_amount: Quantity,
    /// Free-form textual reason supplied by the operator.
    pub reason: String,
    /// Current status of the dispute.
    #[norito(default)]
    pub status: RelayRewardDisputeStatusV1,
    /// Optional metadata captured during review/resolution.
    #[norito(default)]
    pub resolution_metadata: Metadata,
}
impl RelayRewardDisputeV1 {
    /// Construct a new dispute using the original reward instruction and requested amount.
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn new(
        relay_id: RelayId,
        epoch: u32,
        submitted_by: AccountId,
        submitted_at_unix: u64,
        original_instruction: RelayRewardInstructionV1,
        requested_amount: Quantity,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            relay_id,
            epoch,
            submitted_by,
            submitted_at_unix,
            original_instruction,
            requested_amount,
            reason: reason.into(),
            status: RelayRewardDisputeStatusV1::Pending,
            resolution_metadata: Metadata::default(),
        }
    }
    /// Mark the dispute resolved with the supplied status and attach resolution metadata.
    pub fn resolve(&mut self, status: RelayRewardDisputeStatusV1, metadata: Metadata) {
        self.status = status;
        self.resolution_metadata = metadata;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::isi::TransferBox;
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_model_base::domain::DomainId;
    use iroha_model_base::name::Name;
    use iroha_primitives::{json::Json, numeric::Numeric};
    use std::str::FromStr;
    const SMALL_ORDER_ED25519_R: [u8; 32] = [
        1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0,
    ];
    const NONCANONICAL_ED25519_R: [u8; 32] = [
        0xee, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0x7f,
    ];
    fn quantity(value: u64) -> Quantity {
        Quantity::from(value)
    }

    fn assert_exact_json<T: JsonSerialize>(value: &T) {
        let legacy = json::to_json(value).expect("serialize legacy JSON");
        assert_eq!(
            json::to_json_bounded(value, legacy.len()).expect("serialize at exact bound"),
            legacy
        );
        assert_eq!(
            json::to_json_bounded(value, legacy.len() - 1),
            Err(json::BoundedJsonError::BodyTooLarge)
        );
    }

    #[test]
    fn relay_status_json_families_have_exact_checked_bounds() {
        assert_exact_json(&RelayComplianceStatusV1::Warning);
        assert_exact_json(&RelayRewardDisputeStatusV1::Accepted);
    }
    fn sample_keypair(seed: u8) -> KeyPair {
        KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
            .expect("derive checked Soranet incentives fixture account keypair")
    }
    fn sample_account(seed: u8) -> AccountId {
        let _domain = DomainId::try_new("sora", "universal").expect("domain id");
        AccountId::new(sample_keypair(seed).public_key().clone())
    }
    fn xor_asset_id() -> AssetDefinitionId {
        AssetDefinitionId::derive_from_components(
            DomainId::try_new("sora", "universal").expect("domain id"),
            "xor".parse().expect("asset name"),
        )
    }
    #[derive(Encode)]
    struct ForgedRelayBondPolicyV1 {
        minimum_exit_bond: Numeric,
        bond_asset_id: AssetDefinitionId,
        uptime_floor_per_mille: u16,
    }
    #[derive(Encode)]
    struct ForgedRelayBondLedgerEntryV1 {
        relay_id: RelayId,
        bonded_amount: Numeric,
        bond_asset_id: AssetDefinitionId,
        bonded_since_unix: u64,
        exit_capable: bool,
    }
    #[derive(Encode)]
    struct ForgedRelayRewardInstructionV1 {
        relay_id: RelayId,
        epoch: u32,
        beneficiary: AccountId,
        payout_asset_id: AssetDefinitionId,
        payout_amount: Numeric,
        reward_score: u64,
        budget_approval_id: Option<Digest32>,
        metadata: Metadata,
    }
    #[derive(Encode)]
    struct ForgedRelayRewardDisputeV1 {
        relay_id: RelayId,
        epoch: u32,
        submitted_by: AccountId,
        submitted_at_unix: u64,
        original_instruction: RelayRewardInstructionV1,
        requested_amount: Numeric,
        reason: String,
        status: RelayRewardDisputeStatusV1,
        resolution_metadata: Metadata,
    }
    #[test]
    fn relay_bond_policy_rejects_forged_negative_quantity() {
        let forged = ForgedRelayBondPolicyV1 {
            minimum_exit_bond: Numeric::new(-1_i32, 0),
            bond_asset_id: xor_asset_id(),
            uptime_floor_per_mille: 900,
        };
        let encoded = forged.encode();
        let mut input = encoded.as_slice();
        assert!(
            <RelayBondPolicyV1 as Decode>::decode(&mut input).is_err(),
            "relay bond policy must reject a forged negative minimum bond"
        );
    }
    #[test]
    fn relay_reward_instruction_rejects_forged_negative_quantity() {
        let forged = ForgedRelayRewardInstructionV1 {
            relay_id: [0xA5; 32],
            epoch: 1,
            beneficiary: sample_account(7),
            payout_asset_id: xor_asset_id(),
            payout_amount: Numeric::new(-1_i32, 0),
            reward_score: 1_000,
            budget_approval_id: None,
            metadata: Metadata::default(),
        };
        let encoded = forged.encode();
        let mut input = encoded.as_slice();
        assert!(
            <RelayRewardInstructionV1 as Decode>::decode(&mut input).is_err(),
            "relay payout decoding must reject a forged negative quantity"
        );
    }
    #[test]
    fn relay_bond_ledger_rejects_forged_negative_quantity() {
        let forged = ForgedRelayBondLedgerEntryV1 {
            relay_id: [0xA4; 32],
            bonded_amount: Numeric::new(-1_i32, 0),
            bond_asset_id: xor_asset_id(),
            bonded_since_unix: 1,
            exit_capable: true,
        };
        let encoded = forged.encode();
        let mut input = encoded.as_slice();
        assert!(
            <RelayBondLedgerEntryV1 as Decode>::decode(&mut input).is_err(),
            "relay bond ledger must reject a forged negative bonded quantity"
        );
    }
    #[test]
    fn relay_reward_dispute_rejects_forged_negative_quantity() {
        let instruction = RelayRewardInstructionV1 {
            relay_id: [0xA5; 32],
            epoch: 1,
            beneficiary: sample_account(7),
            payout_asset_id: xor_asset_id(),
            payout_amount: Quantity::from(1_u32),
            reward_score: 1_000,
            budget_approval_id: None,
            metadata: Metadata::default(),
        };
        let forged = ForgedRelayRewardDisputeV1 {
            relay_id: instruction.relay_id,
            epoch: instruction.epoch,
            submitted_by: sample_account(8),
            submitted_at_unix: 1,
            original_instruction: instruction,
            requested_amount: Numeric::new(-1_i32, 0),
            reason: "forged".to_owned(),
            status: RelayRewardDisputeStatusV1::Pending,
            resolution_metadata: Metadata::default(),
        };
        let encoded = forged.encode();
        let mut input = encoded.as_slice();
        assert!(
            <RelayRewardDisputeV1 as Decode>::decode(&mut input).is_err(),
            "relay reward dispute must reject a forged negative requested quantity"
        );
    }
    fn network(seed: u8) -> NetworkId {
        NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            iroha_crypto::Hash::new([seed]),
        ))
    }
    fn sample_bandwidth_payload() -> RelayBandwidthProofPayloadV1 {
        RelayBandwidthProofPayloadV1 {
            network_id: network(1),
            relay_id: [0_u8; 32],
            measurement_id: [1_u8; 32],
            epoch: 42,
            verified_bytes: 1_024,
            verifier_id: sample_account(1),
            issued_at_unix: 5,
            confidence: BandwidthConfidenceV1 {
                sample_count: 16,
                jitter_p95_ms: 20,
                confidence_per_mille: 800,
            },
            metadata: Metadata::default(),
        }
    }
    fn signed_bandwidth_proof() -> RelayBandwidthProofV1 {
        let verifier = sample_keypair(1);
        RelayBandwidthProofV1::try_sign(sample_bandwidth_payload(), verifier.private_key())
            .expect("sign checked SoraNet bandwidth proof")
    }
    fn signature_with_malformed_ed25519_r(
        signature: &Signature,
        replacement_r: &[u8; 32],
    ) -> Signature {
        let mut payload = signature.payload().to_vec();
        payload[..replacement_r.len()].copy_from_slice(replacement_r);
        Signature::from_bytes(&payload)
    }
    #[test]
    fn exit_minimum_passes_when_bond_sufficient() {
        let policy = RelayBondPolicyV1 {
            minimum_exit_bond: quantity(1_000),
            bond_asset_id: AssetDefinitionId::derive_from_components(
                DomainId::try_new("sora", "universal").unwrap(),
                "xor".parse().unwrap(),
            ),
            uptime_floor_per_mille: 950,
        };
        let entry = RelayBondLedgerEntryV1 {
            relay_id: [0_u8; 32],
            bonded_amount: quantity(5_000),
            bond_asset_id: AssetDefinitionId::derive_from_components(
                DomainId::try_new("sora", "universal").unwrap(),
                "xor".parse().unwrap(),
            ),
            bonded_since_unix: 1_000,
            exit_capable: true,
        };
        assert_eq!(
            <RelayBondLedgerEntryV1 as norito::NoritoSchema>::nominal_name(),
            "iroha_data_model::soranet::incentives::RelayBondLedgerEntryV1"
        );
        let frame = norito::encode_canonical(&entry).expect("encode declared owner frame");
        assert_eq!(
            frame[6..22],
            norito::core::schema_hash_for_name(
                "iroha_data_model::soranet::incentives::RelayBondLedgerEntryV1"
            )
        );
        let restored: RelayBondLedgerEntryV1 =
            norito::decode_canonical(&frame).expect("decode declared owner frame");
        assert_eq!(
            norito::encode_canonical(&restored).expect("reencode restored owner"),
            frame
        );
        let mut wrong_owner = frame.clone();
        wrong_owner[6] ^= 1;
        assert!(matches!(
            norito::decode_canonical::<RelayBondLedgerEntryV1>(&wrong_owner),
            Err(norito::Error::SchemaMismatch)
        ));
        assert!(
            norito::decode_canonical::<RelayBondLedgerEntryV1>(&frame[..frame.len() - 1]).is_err()
        );
        let mut trailing = frame;
        trailing.push(0);
        assert!(norito::decode_canonical::<RelayBondLedgerEntryV1>(&trailing).is_err());
        assert!(entry.meets_exit_minimum(&policy));
    }
    #[test]
    fn exit_minimum_fails_when_asset_mismatch() {
        let policy = RelayBondPolicyV1 {
            minimum_exit_bond: quantity(1_000),
            bond_asset_id: AssetDefinitionId::derive_from_components(
                DomainId::try_new("sora", "universal").unwrap(),
                "xor".parse().unwrap(),
            ),
            uptime_floor_per_mille: 950,
        };
        let entry = RelayBondLedgerEntryV1 {
            relay_id: [0_u8; 32],
            bonded_amount: quantity(5_000),
            bond_asset_id: AssetDefinitionId::derive_from_components(
                DomainId::try_new("sora", "universal").unwrap(),
                "usd".parse().unwrap(),
            ),
            bonded_since_unix: 1_000,
            exit_capable: true,
        };
        assert!(!entry.meets_exit_minimum(&policy));
    }
    #[test]
    fn uptime_floor_detects_strict_threshold() {
        let policy = RelayBondPolicyV1 {
            minimum_exit_bond: quantity(500),
            bond_asset_id: AssetDefinitionId::derive_from_components(
                DomainId::try_new("sora", "universal").unwrap(),
                "xor".parse().unwrap(),
            ),
            uptime_floor_per_mille: 1_250,
        };
        assert!(policy.uptime_floor_is_strict());
    }
    #[test]
    fn bandwidth_confidence_detects_full_confidence() {
        let confidence = BandwidthConfidenceV1 {
            sample_count: 128,
            jitter_p95_ms: 12,
            confidence_per_mille: 1_000,
        };
        assert!(confidence.is_fully_confident());
    }
    #[test]
    fn bandwidth_proof_epoch_matching() {
        let proof = signed_bandwidth_proof();
        assert!(proof.matches_epoch(42));
        assert!(!proof.matches_epoch(41));
    }
    #[test]
    fn bandwidth_proof_signature_verifies_payload() {
        signed_bandwidth_proof()
            .verify_signature()
            .expect("checked bandwidth proof signature verifies");
    }
    fn multisig_verifier() -> AccountId {
        AccountId::new_multisig(
            crate::account::MultisigPolicy::new(
                1,
                vec![
                    crate::account::MultisigMember::new(sample_keypair(1).public_key().clone(), 1)
                        .expect("member"),
                    crate::account::MultisigMember::new(sample_keypair(2).public_key().clone(), 1)
                        .expect("member"),
                ],
            )
            .expect("policy"),
        )
    }
    /// The forgery input: a proof naming verifier 1, carrying and signed by
    /// key 2 over the unchanged payload.
    fn forged_bandwidth_proof() -> RelayBandwidthProofV1 {
        let forger = sample_keypair(2);
        let payload = sample_bandwidth_payload();
        let signature = Signature::try_new(
            forger.private_key(),
            &payload.signing_digest().expect("digest"),
        )
        .expect("the forger signs");
        RelayBandwidthProofV1::new(payload, signature, forger.public_key().clone())
    }
    #[test]
    fn bandwidth_proof_carries_the_verifier_key_right_after_the_signature() {
        #[derive(Encode)]
        struct ExpectedLayout {
            network_id: NetworkId,
            relay_id: RelayId,
            measurement_id: MeasurementId,
            epoch: u32,
            verified_bytes: u128,
            verifier_id: AccountId,
            issued_at_unix: u64,
            confidence: BandwidthConfidenceV1,
            signature: Signature,
            verifier_key: PublicKey,
            metadata: Metadata,
        }
        let proof = signed_bandwidth_proof();
        let expected = ExpectedLayout {
            network_id: proof.network_id,
            relay_id: proof.relay_id,
            measurement_id: proof.measurement_id,
            epoch: proof.epoch,
            verified_bytes: proof.verified_bytes,
            verifier_id: proof.verifier_id.clone(),
            issued_at_unix: proof.issued_at_unix,
            confidence: proof.confidence,
            signature: proof.signature.clone(),
            verifier_key: sample_keypair(1).public_key().clone(),
            metadata: proof.metadata.clone(),
        };
        assert_eq!(proof.encode(), expected.encode());
        let text = json::to_json(&proof).expect("bandwidth proof JSON");
        let at = |member: &str| {
            text.find(&format!("\"{member}\""))
                .unwrap_or_else(|| panic!("bandwidth proof JSON lacks `{member}`"))
        };
        assert!(at("signature") < at("verifier_key") && at("verifier_key") < at("metadata"));
    }
    #[test]
    fn bandwidth_proof_try_sign_keeps_the_payload_and_carries_the_bound_key() {
        let proof = signed_bandwidth_proof();
        // The signed bytes are the payload's, without the key.
        assert_eq!(proof.payload(), sample_bandwidth_payload());
        let digest = sample_bandwidth_payload().signing_digest().expect("digest");
        let expected = Signature::try_new(sample_keypair(1).private_key(), &digest)
            .expect("sign the unchanged payload");
        assert_eq!(proof.signature, expected);
        assert_eq!(proof.verifier_key(), Ok(sample_keypair(1).public_key()));
        assert_eq!(proof.verify_signature(), Ok(()));
    }
    #[test]
    fn bandwidth_proof_signature_is_bound_to_its_network_and_purpose() {
        let mut moved = signed_bandwidth_proof();
        moved.network_id = network(2);
        assert!(matches!(
            moved.verify_signature(),
            Err(RelayBandwidthProofSignatureError::Signature(
                iroha_crypto::Error::BadSignature
            ))
        ));
        // Signing the same payload for any other purpose does not make a measurement.
        let payload = sample_bandwidth_payload();
        let key = sample_keypair(1);
        let wire = norito::encode_canonical(&payload).expect("encode");
        for signature in [
            iroha_crypto::SignatureOf::try_new(key.private_key(), &payload)
                .expect("typed signature")
                .into(),
            Signature::try_new(key.private_key(), &wire).expect("plain signature"),
            Signature::try_new(key.private_key(), &blake3::derive_key("other", &wire))
                .expect("other purpose"),
        ] {
            let proof =
                RelayBandwidthProofV1::new(payload.clone(), signature, key.public_key().clone());
            assert!(proof.verify_signature().is_err());
        }
    }
    #[test]
    fn bandwidth_proof_verifier_key_binds_the_carried_key_to_the_verifier() {
        assert_eq!(
            forged_bandwidth_proof().verifier_key(),
            Err(SignerKeyError::KeyMismatch)
        );
        let mut multisig = signed_bandwidth_proof();
        multisig.verifier_id = multisig_verifier();
        assert_eq!(
            multisig.verifier_key(),
            Err(SignerKeyError::NotSingleKey(
                crate::account::AccountClass::Multisig
            ))
        );
    }
    #[test]
    fn bandwidth_proof_verification_refuses_an_unbound_key_before_the_signature() {
        // The forger's signature verifies under the carried key, so only the
        // binding refuses the proof.
        let forged = forged_bandwidth_proof();
        assert_eq!(
            forged.verify_signature(),
            Err(RelayBandwidthProofSignatureError::VerifierKeyMismatch)
        );
        // The binding is reported before the signature: a mismatched key with
        // a signature that verifies under no key.
        let mut unsigned = forged_bandwidth_proof();
        unsigned.signature = Signature::from_bytes(&[0u8; 64]);
        assert_eq!(
            unsigned.verify_signature(),
            Err(RelayBandwidthProofSignatureError::VerifierKeyMismatch)
        );
        // A multisig verifier is refused by its class with the same error.
        let mut multisig = signed_bandwidth_proof();
        multisig.verifier_id = multisig_verifier();
        assert_eq!(
            multisig.verify_signature(),
            Err(RelayBandwidthProofSignatureError::VerifierKeyMismatch)
        );
        assert_eq!(
            RelayBandwidthProofSignatureError::VerifierKeyMismatch.to_string(),
            "relay bandwidth proof verifier key does not match the verifier"
        );
    }
    #[test]
    fn bandwidth_proof_decoders_and_encoders_agree_and_require_the_verifier_key() {
        let proof = signed_bandwidth_proof();
        let bytes = proof.encode();
        assert_eq!(
            RelayBandwidthProofV1::decode(&mut bytes.as_slice()).expect("decode bandwidth proof"),
            proof
        );
        for cut in 0..bytes.len() {
            assert!(
                RelayBandwidthProofV1::decode(&mut &bytes[..cut]).is_err(),
                "a proof cut at byte {cut} decodes"
            );
        }
        let value = json::to_value(&proof).expect("bandwidth proof JSON");
        assert_eq!(
            json::from_value::<RelayBandwidthProofV1>(value.clone()).unwrap(),
            proof
        );
        let mut missing = value;
        missing
            .as_object_mut()
            .expect("bandwidth proof JSON object")
            .remove("verifier_key");
        assert!(json::from_value::<RelayBandwidthProofV1>(missing).is_err());
    }
    #[test]
    fn bandwidth_proof_try_sign_rejects_verifier_private_key_mismatch() {
        let wrong_key = sample_keypair(2);
        let err =
            RelayBandwidthProofV1::try_sign(sample_bandwidth_payload(), wrong_key.private_key())
                .expect_err("verifier mismatch must reject before signing");
        let refused = |err: &iroha_crypto::Error| {
            matches!(
                err,
                iroha_crypto::Error::Other(message)
                    if message
                        == "relay bandwidth proof verifier_id does not match signing private key"
            )
        };
        assert!(refused(&err));
        // A multisig verifier has no single signing key, even for a member's key.
        let mut payload = sample_bandwidth_payload();
        payload.verifier_id = AccountId::new_multisig(
            crate::account::MultisigPolicy::new(
                1,
                vec![
                    crate::account::MultisigMember::new(sample_keypair(1).public_key().clone(), 1)
                        .expect("member"),
                ],
            )
            .expect("policy"),
        );
        let err = RelayBandwidthProofV1::try_sign(payload, sample_keypair(1).private_key())
            .expect_err("a multisig verifier must reject before signing");
        assert!(refused(&err));
    }
    #[test]
    fn bandwidth_proof_signature_rejects_tampered_payload() {
        let mut proof = signed_bandwidth_proof();
        proof.verified_bytes += 1;
        assert!(matches!(
            proof.verify_signature(),
            Err(RelayBandwidthProofSignatureError::Signature(
                iroha_crypto::Error::BadSignature
            ))
        ));
    }
    #[test]
    fn bandwidth_proof_signature_rejects_all_zero_signature_material() {
        let mut proof = signed_bandwidth_proof();
        proof.signature = Signature::from_bytes(&[0u8; 64]);
        assert!(matches!(
            proof.verify_signature(),
            Err(RelayBandwidthProofSignatureError::Signature(
                iroha_crypto::Error::BadSignature
            ))
        ));
    }
    #[test]
    fn bandwidth_proof_signature_rejects_malformed_ed25519_signature_r() {
        let valid_signature = signed_bandwidth_proof().signature;
        for (label, replacement_r) in [
            ("small-order", SMALL_ORDER_ED25519_R),
            ("noncanonical", NONCANONICAL_ED25519_R),
        ] {
            let mut proof = signed_bandwidth_proof();
            proof.signature = signature_with_malformed_ed25519_r(&valid_signature, &replacement_r);
            assert!(
                matches!(
                    proof.verify_signature(),
                    Err(RelayBandwidthProofSignatureError::Signature(
                        iroha_crypto::Error::BadSignature
                    ))
                ),
                "{label} bandwidth proof signature R must fail Ed25519 admission"
            );
        }
    }
    #[test]
    fn compliance_status_reward_eligibility_flags() {
        assert!(RelayComplianceStatusV1::Clean.is_reward_eligible());
        assert!(RelayComplianceStatusV1::Warning.is_reward_eligible());
        assert!(!RelayComplianceStatusV1::Suspended.is_reward_eligible());
    }
    #[test]
    fn relay_epoch_metrics_canonical_frame_declares_identity_and_roundtrips() {
        let metrics = RelayEpochMetricsV1 {
            relay_id: [0x53; 32],
            epoch: 7,
            uptime_seconds: 90,
            scheduled_uptime_seconds: 100,
            verified_bandwidth_bytes: 4_096,
            compliance: RelayComplianceStatusV1::Warning,
            reward_score: 91,
            confidence_floor_per_mille: 950,
            measurement_ids: vec![[0x42; 32]],
            metadata: Metadata::default(),
        };
        let bytes = norito::encode_canonical(&metrics).expect("canonical metrics frame");
        let header = norito::core::Header::read(bytes.as_slice()).expect("metrics header");
        assert_eq!(
            header.schema,
            norito::core::schema_hash_for_name(
                "iroha_data_model::soranet::incentives::RelayEpochMetricsV1"
            )
        );
        let decoded: RelayEpochMetricsV1 =
            norito::decode_canonical(&bytes).expect("decode canonical metrics");
        assert_eq!(decoded, metrics);
        assert_eq!(norito::encode_canonical(&decoded).unwrap(), bytes);
    }
    #[test]
    fn relay_epoch_metrics_frame_preserves_epoch_and_measurement_binding() {
        let mut metadata = Metadata::default();
        metadata.insert(
            "region".parse().expect("metadata name"),
            crate::prelude::Json::new("jp"),
        );
        let metrics = RelayEpochMetricsV1 {
            relay_id: [0x31; 32],
            epoch: 7,
            uptime_seconds: 57,
            scheduled_uptime_seconds: 60,
            verified_bandwidth_bytes: 1_u128 << 65,
            compliance: RelayComplianceStatusV1::Warning,
            reward_score: 19,
            confidence_floor_per_mille: 900,
            measurement_ids: vec![[0x42; 32], [0x43; 32]],
            metadata,
        };
        assert_eq!(
            <RelayEpochMetricsV1 as norito::NoritoSchema>::nominal_name(),
            "iroha_data_model::soranet::incentives::RelayEpochMetricsV1"
        );
        let frame = norito::encode_canonical(&metrics).expect("metrics frame");
        assert_eq!(
            frame[6..22],
            norito::schema::identity::frame_hash::<RelayEpochMetricsV1>()
        );
        let restored: RelayEpochMetricsV1 =
            norito::decode_canonical(&frame).expect("metrics roundtrip");
        assert_eq!(restored, metrics);
        let mut next_epoch = metrics.clone();
        next_epoch.epoch += 1;
        assert_ne!(
            norito::encode_canonical(&next_epoch).expect("next epoch frame"),
            frame
        );
        let mut wrong_owner = frame.clone();
        wrong_owner[6..22].copy_from_slice(&norito::schema::identity::frame_hash::<
            RelayBandwidthProofPayloadV1,
        >());
        assert!(matches!(
            norito::decode_canonical::<RelayEpochMetricsV1>(&wrong_owner),
            Err(norito::Error::SchemaMismatch)
        ));
        assert!(
            norito::decode_canonical::<RelayEpochMetricsV1>(&frame[..frame.len() - 1]).is_err()
        );
        let mut trailing = frame;
        trailing.push(0);
        assert!(norito::decode_canonical::<RelayEpochMetricsV1>(&trailing).is_err());
    }
    #[test]
    fn uptime_ratio_handles_zero_schedule() {
        let metrics = RelayEpochMetricsV1 {
            relay_id: [0_u8; 32],
            epoch: 7,
            uptime_seconds: 10,
            scheduled_uptime_seconds: 0,
            verified_bandwidth_bytes: 0,
            compliance: RelayComplianceStatusV1::Clean,
            reward_score: 0,
            confidence_floor_per_mille: 0,
            measurement_ids: Vec::new(),
            metadata: Metadata::default(),
        };
        assert_eq!(metrics.uptime_ratio_per_mille(), 0);
    }
    #[test]
    fn uptime_ratio_caps_at_one_thousand() {
        let metrics = RelayEpochMetricsV1 {
            relay_id: [0_u8; 32],
            epoch: 7,
            uptime_seconds: 2,
            scheduled_uptime_seconds: 1,
            verified_bandwidth_bytes: 0,
            compliance: RelayComplianceStatusV1::Clean,
            reward_score: 0,
            confidence_floor_per_mille: 0,
            measurement_ids: Vec::new(),
            metadata: Metadata::default(),
        };
        assert_eq!(metrics.uptime_ratio_per_mille(), 1_000);
    }
    #[test]
    fn meets_uptime_floor_tracks_policy() {
        let policy = RelayBondPolicyV1 {
            minimum_exit_bond: quantity(1_000),
            bond_asset_id: AssetDefinitionId::derive_from_components(
                DomainId::try_new("sora", "universal").unwrap(),
                "xor".parse().unwrap(),
            ),
            uptime_floor_per_mille: 900,
        };
        let metrics = RelayEpochMetricsV1 {
            relay_id: [0_u8; 32],
            epoch: 7,
            uptime_seconds: 9,
            scheduled_uptime_seconds: 10,
            verified_bandwidth_bytes: 0,
            compliance: RelayComplianceStatusV1::Clean,
            reward_score: 0,
            confidence_floor_per_mille: 0,
            measurement_ids: Vec::new(),
            metadata: Metadata::default(),
        };
        assert!(metrics.meets_uptime_floor(&policy));
    }
    #[test]
    fn reward_instruction_reports_zero_amount() {
        let instruction = RelayRewardInstructionV1 {
            relay_id: [0_u8; 32],
            epoch: 7,
            beneficiary: sample_account(2),
            payout_asset_id: AssetDefinitionId::derive_from_components(
                DomainId::try_new("sora", "universal").unwrap(),
                "xor".parse().unwrap(),
            ),
            payout_amount: Quantity::zero(),
            reward_score: 42,
            budget_approval_id: Some([0xA1; 32]),
            metadata: Metadata::default(),
        };
        assert_eq!(
            <RelayRewardInstructionV1 as norito::NoritoSchema>::nominal_name(),
            "iroha_data_model::soranet::incentives::RelayRewardInstructionV1"
        );
        let frame = norito::encode_canonical(&instruction).expect("encode declared owner frame");
        assert_eq!(
            frame[6..22],
            norito::core::schema_hash_for_name(
                "iroha_data_model::soranet::incentives::RelayRewardInstructionV1"
            )
        );
        let restored: RelayRewardInstructionV1 =
            norito::decode_canonical(&frame).expect("decode declared owner frame");
        assert_eq!(
            norito::encode_canonical(&restored).expect("reencode restored owner"),
            frame
        );
        let mut wrong_owner = frame.clone();
        wrong_owner[6] ^= 1;
        assert!(matches!(
            norito::decode_canonical::<RelayRewardInstructionV1>(&wrong_owner),
            Err(norito::Error::SchemaMismatch)
        ));
        assert!(
            norito::decode_canonical::<RelayRewardInstructionV1>(&frame[..frame.len() - 1])
                .is_err()
        );
        let mut trailing = frame;
        trailing.push(0);
        assert!(norito::decode_canonical::<RelayRewardInstructionV1>(&trailing).is_err());
        assert!(instruction.is_zero_amount());
    }
    #[test]
    fn reward_instruction_produces_transfer() {
        let instruction = RelayRewardInstructionV1 {
            relay_id: [0xAB; 32],
            epoch: 5,
            beneficiary: sample_account(3),
            payout_asset_id: AssetDefinitionId::derive_from_components(
                DomainId::try_new("sora", "universal").unwrap(),
                "xor".parse().unwrap(),
            ),
            payout_amount: Quantity::from(50_u32),
            reward_score: 875,
            budget_approval_id: Some([0xCD; 32]),
            metadata: Metadata::default(),
        };
        let treasury = sample_account(4);
        let instruction_box = instruction.to_transfer_instruction(&treasury);
        let transfer_box = instruction_box
            .as_any()
            .downcast_ref::<TransferBox>()
            .expect("transfer instruction");
        let TransferBox::Asset(transfer) = transfer_box else {
            panic!("expected asset transfer");
        };
        assert_eq!(transfer.source.definition(), &instruction.payout_asset_id);
        assert_eq!(transfer.source.account(), &treasury);
        assert_eq!(transfer.destination, instruction.beneficiary);
        assert_eq!(transfer.object, instruction.payout_amount);
    }
    #[test]
    fn reward_dispute_defaults_to_pending() {
        let instruction = RelayRewardInstructionV1 {
            relay_id: [0x01; 32],
            epoch: 12,
            beneficiary: sample_account(1),
            payout_asset_id: AssetDefinitionId::derive_from_components(
                DomainId::try_new("sora", "universal").unwrap(),
                "xor".parse().unwrap(),
            ),
            payout_amount: Quantity::from(15_u32),
            reward_score: 800,
            budget_approval_id: Some([0xD1; 32]),
            metadata: Metadata::default(),
        };
        let mut dispute = RelayRewardDisputeV1::new(
            instruction.relay_id,
            instruction.epoch,
            sample_account(9),
            1_700_000_000,
            instruction.clone(),
            Quantity::from(16_u32),
            "bandwidth weighting mismatch",
        );
        assert_eq!(
            <RelayRewardDisputeV1 as norito::NoritoSchema>::nominal_name(),
            "iroha_data_model::soranet::incentives::RelayRewardDisputeV1"
        );
        let frame = norito::encode_canonical(&dispute).expect("encode declared owner frame");
        assert_eq!(
            frame[6..22],
            norito::core::schema_hash_for_name(
                "iroha_data_model::soranet::incentives::RelayRewardDisputeV1"
            )
        );
        let restored: RelayRewardDisputeV1 =
            norito::decode_canonical(&frame).expect("decode declared owner frame");
        assert_eq!(
            norito::encode_canonical(&restored).expect("reencode restored owner"),
            frame
        );
        let mut wrong_owner = frame.clone();
        wrong_owner[6] ^= 1;
        assert!(matches!(
            norito::decode_canonical::<RelayRewardDisputeV1>(&wrong_owner),
            Err(norito::Error::SchemaMismatch)
        ));
        assert!(
            norito::decode_canonical::<RelayRewardDisputeV1>(&frame[..frame.len() - 1]).is_err()
        );
        let mut trailing = frame;
        trailing.push(0);
        assert!(norito::decode_canonical::<RelayRewardDisputeV1>(&trailing).is_err());
        assert_eq!(dispute.status, RelayRewardDisputeStatusV1::Pending);
        assert_eq!(dispute.original_instruction, instruction);
        let mut resolution = Metadata::default();
        let key = Name::from_str("decision").expect("name");
        resolution.insert(key, Json::new("adjusted"));
        dispute.resolve(RelayRewardDisputeStatusV1::Accepted, resolution.clone());
        assert_eq!(dispute.status, RelayRewardDisputeStatusV1::Accepted);
        assert_eq!(dispute.resolution_metadata, resolution);
    }
}

#[cfg(test)]
mod captured_incentives_schema_tests;
