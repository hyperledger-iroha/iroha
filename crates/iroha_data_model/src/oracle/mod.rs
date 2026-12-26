//! Oracle layer data model and scheduling helpers.
//!
//! This module defines the schemas and deterministic helpers required by the validator-operated
//! oracle layer (see `specs/soracles.md`). The data model covers feed configuration, signed
//! observations, aggregated reports, and replay protection/gossip keys used to distribute oracle
//! messages across validators.

use crate::{DeriveJsonDeserialize, DeriveJsonSerialize};
use crate::{
    account::{AccountId, SignerKeyError},
    nexus::UniversalAccountId,
};
use iroha_crypto::{Hash, HashOf, PublicKey, SignatureOf};
use iroha_model_base::{error::ParseError, name::Name};
use iroha_primitives::numeric::Quantity;
use iroha_schema::IntoSchema;
use norito::codec::{Decode, Encode};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
    fmt,
    num::{NonZeroU64, NonZeroUsize},
    str::FromStr,
};
/// Oracle identifier (validator-bound oracle signing key).
pub type OracleId = AccountId;
/// Slot index used by oracle feeds.
pub type FeedSlot = u64;
/// `DeFi` oracle domain for perps market payloads.
pub const DEFI_ORACLE_DOMAIN_PERPS_MARKET: u32 = 1;
/// `DeFi` oracle domain for options series settlement payloads.
pub const DEFI_ORACLE_DOMAIN_OPTIONS_SERIES: u32 = 2;
/// `DeFi` oracle domain for options shout exercise payloads.
pub const DEFI_ORACLE_DOMAIN_OPTIONS_SHOUT: u32 = 3;
/// `DeFi` oracle domain for cover policy observation payloads.
pub const DEFI_ORACLE_DOMAIN_COVER_POLICY: u32 = 4;
/// Key used to store `DeFi` oracle attestations by contract ABI domain and subject id.
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::oracle::DefiOracleAttestationKey")]
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
pub struct DefiOracleAttestationKey {
    /// `DeFi` oracle domain (`1=perps_market`, `2=options_series`,
    /// `3=options_shout`, `4=cover_policy`).
    pub domain: u32,
    /// Subject id inside the domain (`market_id`, `series_id`, `position_id`, or `policy_id`).
    pub subject_id: u64,
}
impl DefiOracleAttestationKey {
    /// Construct an attestation key.
    #[must_use]
    pub const fn new(domain: u32, subject_id: u64) -> Self {
        Self { domain, subject_id }
    }
    /// Return `true` when the domain is one of the `DeFi` oracle ABI domains.
    #[must_use]
    pub const fn has_supported_domain(&self) -> bool {
        matches!(
            self.domain,
            DEFI_ORACLE_DOMAIN_PERPS_MARKET
                | DEFI_ORACLE_DOMAIN_OPTIONS_SERIES
                | DEFI_ORACLE_DOMAIN_OPTIONS_SHOUT
                | DEFI_ORACLE_DOMAIN_COVER_POLICY
        )
    }
    /// Payload subject field expected for the key domain.
    #[must_use]
    pub const fn subject_field(&self) -> Option<&'static str> {
        match self.domain {
            DEFI_ORACLE_DOMAIN_PERPS_MARKET => Some("market_id"),
            DEFI_ORACLE_DOMAIN_OPTIONS_SERIES => Some("series_id"),
            DEFI_ORACLE_DOMAIN_OPTIONS_SHOUT => Some("position_id"),
            DEFI_ORACLE_DOMAIN_COVER_POLICY => Some("policy_id"),
            _ => None,
        }
    }
}
/// Reference to a native oracle feed event that supports a `DeFi` attestation field.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
pub struct DefiOracleAttestationSource {
    /// Source feed identifier.
    pub feed_id: FeedId,
    /// Source feed slot.
    pub slot: FeedSlot,
    /// Source feed request hash.
    pub request_hash: Hash,
    /// Payload field whose integer value must match the retained feed event value.
    pub field: String,
}
/// Native Soracles attestation carrying ABI-compatible `DeFi` oracle bytes.
///
/// `source_events` can link the attestation back to retained native feed events for full
/// auditability. Empty `source_events` are also valid for direct provider-signed attestations when
/// the provider account is itself the submitting authority and signature controller.
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::oracle::DefiOracleAttestation")]
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
pub struct DefiOracleAttestation {
    /// Domain and subject id this attestation is valid for.
    pub key: DefiOracleAttestationKey,
    /// Oracle provider account that submitted the attestation.
    pub provider: OracleId,
    /// Oracle slot embedded in the contract payload.
    pub oracle_slot: FeedSlot,
    /// Payload status flags embedded in the contract payload.
    pub status_flags: u32,
    /// Deterministic non-zero attestation hash embedded in the contract payload.
    pub attestation_hash: u64,
    /// Exact compact JSON bytes signed for the existing `DeFi` contract ABI.
    pub oracle_payload: Vec<u8>,
    /// Signature bytes over [`Self::oracle_payload`].
    pub oracle_signature: Vec<u8>,
    /// Signer public key bytes for [`Self::oracle_signature`].
    pub signer_public_key: Vec<u8>,
    /// Signature scheme for the oracle payload (`1` is Ed25519).
    pub oracle_scheme: u32,
    /// Optional native feed events retained on-chain that justify payload field values.
    #[norito(default)]
    pub source_events: Vec<DefiOracleAttestationSource>,
}
/// Identifier for an oracle feed.
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::oracle::FeedId")]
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
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
pub struct FeedId(pub Name);
impl FeedId {
    /// Borrow the feed identifier as a string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_ref()
    }
}
impl fmt::Display for FeedId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}
impl FromStr for FeedId {
    type Err = ParseError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(Self(Name::from_str(s)?))
    }
}
/// Version number for a feed configuration (monotonic per feed).
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::oracle::FeedConfigVersion")]
#[derive(
    Copy,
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
    Default,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
pub struct FeedConfigVersion(pub u32);
impl From<u32> for FeedConfigVersion {
    fn from(value: u32) -> Self {
        Self(value)
    }
}
/// Risk classification attached to a feed; drives quorum/dispute policy.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    Default,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(tag = "risk_class", content = "value")]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::oracle::RiskClass")]
pub enum RiskClass {
    /// Low-risk feeds (reduced quorum, lighter dispute windows).
    Low,
    /// Medium-risk feeds (standard quorum, dispute windows).
    #[default]
    Medium,
    /// High-risk feeds (elevated quorum, extended dispute windows).
    High,
}
/// Change classification for oracle governance proposals.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Default,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(tag = "change_class", content = "value")]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::oracle::OracleChangeClass")]
pub enum OracleChangeClass {
    /// Low-impact change (routine rotations, cosmetic manifest updates).
    Low,
    /// Medium-impact change (provider set updates, cadence adjustments).
    #[default]
    Medium,
    /// High-impact change (risk policy shifts, schema/signature changes).
    High,
}
impl OracleChangeClass {
    /// Minimum approvals required for the class using the provided thresholds.
    #[must_use]
    pub fn required_votes(
        self,
        low: NonZeroUsize,
        medium: NonZeroUsize,
        high: NonZeroUsize,
    ) -> NonZeroUsize {
        match self {
            Self::Low => low,
            Self::Medium => medium,
            Self::High => high,
        }
    }
}
/// Pipeline stage for oracle change governance.
#[derive(
    Copy,
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    Hash,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(tag = "oracle_change_stage", content = "value")]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::oracle::OracleChangeStage")]
pub enum OracleChangeStage {
    /// Intake stage used to admit the proposal.
    Intake,
    /// Rules Committee review and normalization.
    RulesCommittee,
    /// COP review with elevated quorum for high-risk changes.
    CopReview,
    /// Technical audit of connector/manifest and risk deltas.
    TechnicalAudit,
    /// Policy Jury approval prior to enactment.
    PolicyJury,
    /// Enactment stage that applies the change.
    Enactment,
}
impl OracleChangeStage {
    /// Deterministic ordering index.
    #[must_use]
    pub const fn order(self) -> usize {
        match self {
            Self::Intake => 0,
            Self::RulesCommittee => 1,
            Self::CopReview => 2,
            Self::TechnicalAudit => 3,
            Self::PolicyJury => 4,
            Self::Enactment => 5,
        }
    }
    /// Next stage in the pipeline, or `None` when this is the terminal stage.
    #[must_use]
    pub const fn next(self) -> Option<Self> {
        match self {
            Self::Intake => Some(Self::RulesCommittee),
            Self::RulesCommittee => Some(Self::CopReview),
            Self::CopReview => Some(Self::TechnicalAudit),
            Self::TechnicalAudit => Some(Self::PolicyJury),
            Self::PolicyJury => Some(Self::Enactment),
            Self::Enactment => None,
        }
    }
}
/// Failure modes for a stage.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(tag = "oracle_change_failure", content = "value")]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::oracle::OracleChangeStageFailure")]
pub enum OracleChangeStageFailure {
    /// The stage missed its deadline.
    DeadlineMissed,
    /// Stage votes explicitly rejected the proposal.
    Rejected,
    /// Evidence requirements were not met for the stage.
    EvidenceMissing,
    /// Explicit rollback with a human-readable reason.
    Rollback(String),
}
/// Failure details captured when a proposal cannot complete.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::oracle::OracleChangeFailure")]
pub struct OracleChangeFailure {
    /// Stage that triggered the failure.
    pub stage: OracleChangeStage,
    /// Reason for the failure.
    pub reason: OracleChangeStageFailure,
    /// Block height when the failure was recorded.
    pub at: u64,
}
/// Lifecycle status for an oracle change proposal.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(tag = "oracle_change_status", content = "value")]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::oracle::OracleChangeStatus")]
pub enum OracleChangeStatus {
    /// Proposal is still progressing through the pipeline.
    Pending,
    /// Proposal completed enactment.
    Enacted(u64),
    /// Proposal rolled back or failed at a specific stage.
    Failed(OracleChangeFailure),
}
impl OracleChangeStatus {
    /// Returns `true` when the change reached a terminal state.
    #[must_use]
    pub fn is_terminal(&self) -> bool {
        !matches!(self, Self::Pending)
    }
}
/// Identifier for oracle change proposals (hash).
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::oracle::OracleChangeId")]
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
pub struct OracleChangeId(pub Hash);
impl OracleChangeId {
    /// Borrow the underlying hash bytes.
    #[must_use]
    pub fn as_hash(&self) -> &Hash {
        &self.0
    }
}
impl From<Hash> for OracleChangeId {
    fn from(value: Hash) -> Self {
        Self(value)
    }
}
/// Evidence pointer attached to a pipeline stage (e.g., `SoraFS` bundle hash).
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::oracle::OracleChangeEvidence")]
pub struct OracleChangeEvidence {
    /// Stage the evidence applies to.
    pub stage: OracleChangeStage,
    /// Hash of the evidence packet or `SoraFS` artefact.
    pub evidence_hash: Hash,
    /// Optional free-form note describing the artefact contents.
    #[norito(default)]
    pub note: Option<String>,
}
/// Per-stage record for oracle change governance.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::oracle::OracleChangeStageRecord")]
pub struct OracleChangeStageRecord {
    /// Stage identifier.
    pub stage: OracleChangeStage,
    /// Accounts that approved this stage.
    #[norito(default)]
    pub approvals: BTreeSet<AccountId>,
    /// Accounts that rejected this stage.
    #[norito(default)]
    pub rejections: BTreeSet<AccountId>,
    /// Evidence hashes recorded for this stage.
    #[norito(default)]
    pub evidence: Vec<Hash>,
    /// Block height when the stage started (if any).
    pub started_at: Option<u64>,
    /// Deadline height after which the stage should be rolled back.
    pub deadline: Option<u64>,
    /// Block height when the stage completed successfully.
    pub completed_at: Option<u64>,
    /// Failure reason when the stage rolled back or was rejected.
    pub failure: Option<OracleChangeStageFailure>,
}
impl OracleChangeStageRecord {
    /// Returns `true` when the stage has not completed or failed.
    #[must_use]
    pub fn is_pending(&self) -> bool {
        self.completed_at.is_none() && self.failure.is_none()
    }
}
/// Governance proposal for an oracle feed change.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::oracle::OracleChangeProposal")]
pub struct OracleChangeProposal {
    /// Unique identifier for the change (hash).
    pub id: OracleChangeId,
    /// Feed configuration that will be enacted after approval.
    pub feed: FeedConfig,
    /// Risk classification for the proposal pipeline.
    pub class: OracleChangeClass,
    /// Hash of the change manifest or `SoraFS` artefact.
    pub payload_hash: Hash,
    /// Account that submitted the change.
    pub proposer: AccountId,
    /// Block height when the change was proposed.
    pub created_at: u64,
    /// Evidence packets attached to the proposal.
    #[norito(default)]
    pub evidence: Vec<OracleChangeEvidence>,
    /// Pipeline stages and approvals.
    #[norito(default)]
    pub stages: Vec<OracleChangeStageRecord>,
    /// Current lifecycle status for the proposal.
    pub status: OracleChangeStatus,
}
impl OracleChangeProposal {
    /// Returns the current active stage (pending or failed) if present.
    #[must_use]
    pub fn current_stage(&self) -> Option<&OracleChangeStageRecord> {
        self.stages
            .iter()
            .find(|stage| stage.is_pending() || stage.failure.is_some())
    }
    /// Returns the mutable current active stage (pending or failed) if present.
    pub fn current_stage_mut(&mut self) -> Option<&mut OracleChangeStageRecord> {
        self.stages
            .iter_mut()
            .find(|stage| stage.is_pending() || stage.failure.is_some())
    }
}
/// Deterministic aggregation rule used to combine observations into a report.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(tag = "aggregation_rule", content = "value")]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::oracle::AggregationRule")]
pub enum AggregationRule {
    /// Median with a k-MAD (scaled by 100 for integer math) outlier threshold.
    MedianMad(u16),
    /// Percentile aggregation (basis points: `10_000` = 100%).
    Percentile(u16),
}
impl Default for AggregationRule {
    fn default() -> Self {
        Self::MedianMad(300)
    }
}
/// Outlier detection policy applied to observations before aggregation.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[allow(variant_size_differences)]
#[norito(tag = "outlier_policy", content = "value")]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::oracle::OutlierPolicy")]
pub enum OutlierPolicy {
    /// k-MAD outlier detection (scaled by 100 for integer math).
    Mad(u16),
    /// Absolute deviation measured against the median (scaled fixed-point value).
    Absolute(AbsoluteOutlier),
}
/// Absolute delta bound used by outlier detection.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::oracle::AbsoluteOutlier")]
pub struct AbsoluteOutlier {
    /// Maximum absolute deviation allowed (mantissa aligned with feed value scale).
    #[norito(
        with = "crate::json_helpers::i128_string",
        bounded_with = "crate::json_helpers::i128_string::serialize_bounded"
    )]
    pub max_delta: i128,
}
impl Default for OutlierPolicy {
    fn default() -> Self {
        Self::Mad(350)
    }
}
/// Feed configuration registered on-chain.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::oracle::FeedConfig")]
pub struct FeedConfig {
    /// Unique feed identifier.
    pub feed_id: FeedId,
    /// Monotonic configuration version for this feed.
    pub feed_config_version: FeedConfigVersion,
    /// Oracle providers eligible for committee draws.
    pub providers: Vec<OracleId>,
    /// Connector identifier used by fetchers (off-chain, versioned).
    pub connector_id: String,
    /// Connector version number pinned for this feed.
    pub connector_version: u32,
    /// Slot cadence; feed is active when `slot % cadence_slots == 0`.
    pub cadence_slots: NonZeroU64,
    /// Aggregation rule applied to observations.
    pub aggregation: AggregationRule,
    /// Outlier policy enforced before aggregation.
    pub outlier_policy: OutlierPolicy,
    /// Minimum signatures required on a report (must exceed byzantine bound).
    pub min_signers: u16,
    /// Committee size for the feed.
    pub committee_size: u16,
    /// Risk classification (drives governance/dispute policy).
    pub risk_class: RiskClass,
    /// Maximum observations accepted per slot.
    pub max_observers: u16,
    /// Maximum encoded value length accepted (bytes).
    pub max_value_len: u16,
    /// Maximum tolerated error rate (basis points) before slashing.
    pub max_error_rate_bps: u16,
    /// Dispute window length expressed in slots.
    pub dispute_window_slots: NonZeroU64,
    /// Replay window length expressed in slots.
    pub replay_window_slots: NonZeroU64,
}
impl FeedConfig {
    /// Returns `true` when the feed is active for the given slot (`slot % cadence == 0`).
    #[must_use]
    pub fn is_active_slot(&self, slot: FeedSlot) -> bool {
        slot.is_multiple_of(self.cadence_slots.get())
    }
    /// Enforce the cadence guard, returning an error when the slot is inactive.
    ///
    /// # Errors
    /// Returns [`OracleModelError::InactiveSlot`] when the slot does not align with the feed cadence.
    pub fn ensure_active_slot(&self, slot: FeedSlot) -> Result<(), OracleModelError> {
        if self.is_active_slot(slot) {
            Ok(())
        } else {
            Err(OracleModelError::InactiveSlot {
                slot,
                cadence: self.cadence_slots.get(),
            })
        }
    }
    /// Validate that an observation references the pinned connector id/version.
    ///
    /// # Errors
    /// Returns [`OracleModelError::ConnectorMismatch`] when the connector id or version differs from the feed config.
    pub fn validate_connector_pin(
        &self,
        observation: &ObservationBody,
    ) -> Result<(), OracleModelError> {
        if observation.connector_id != self.connector_id
            || observation.connector_version != self.connector_version
        {
            return Err(OracleModelError::ConnectorMismatch {
                expected_id: self.connector_id.clone(),
                expected_version: self.connector_version,
                provided_id: observation.connector_id.clone(),
                provided_version: observation.connector_version,
            });
        }
        Ok(())
    }
    /// Validate feed id/version, cadence, and connector pinning for an observation.
    ///
    /// # Errors
    /// Returns a [`OracleModelError`] when feed identifiers, versions, cadence, or connector pins do not match.
    pub fn validate_observation_meta(
        &self,
        observation: &ObservationBody,
    ) -> Result<(), OracleModelError> {
        if observation.feed_id != self.feed_id {
            return Err(OracleModelError::FeedMismatch {
                expected: self.feed_id.clone(),
                provided: observation.feed_id.clone(),
            });
        }
        if observation.feed_config_version != self.feed_config_version {
            return Err(OracleModelError::FeedVersionMismatch {
                expected: self.feed_config_version,
                provided: observation.feed_config_version,
            });
        }
        self.ensure_active_slot(observation.slot)?;
        self.validate_connector_pin(observation)
    }
}
/// HTTP-style method used by connector requests.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    Default,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(tag = "method", content = "value")]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::oracle::ConnectorRequestMethod")]
pub enum ConnectorRequestMethod {
    /// HTTP GET (no request body).
    #[default]
    Get,
    /// HTTP POST (request body present).
    Post,
    /// HTTP PUT (request body present).
    Put,
    /// HTTP DELETE.
    Delete,
}
/// Redacted header value; secrets are hashed to keep them off-chain.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(tag = "kind", content = "value")]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::oracle::RedactedHeaderValue")]
pub enum RedactedHeaderValue {
    /// Plain header value (safe to expose).
    Plain(String),
    /// Hashed header value (secret redacted).
    Hashed(Hash),
}
impl RedactedHeaderValue {
    /// Create a hashed header value from a sensitive secret without exposing it.
    #[must_use]
    pub fn from_secret(secret: impl AsRef<[u8]>) -> Self {
        Self::Hashed(Hash::new(secret))
    }
}
/// Canonical connector request; hashed to derive `request_hash`.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::oracle::ConnectorRequest")]
pub struct ConnectorRequest {
    /// Target feed identifier.
    pub feed_id: FeedId,
    /// Configuration version bound to this request.
    pub feed_config_version: FeedConfigVersion,
    /// Slot index for the request.
    pub slot: FeedSlot,
    /// Connector identifier.
    pub connector_id: String,
    /// Connector version.
    pub connector_version: u32,
    /// HTTP-like method.
    #[norito(default)]
    pub method: ConnectorRequestMethod,
    /// Endpoint path used by the connector (e.g., `/price`).
    pub endpoint: String,
    /// Sorted query parameters (deterministic hashing).
    #[norito(default)]
    pub query: BTreeMap<String, String>,
    /// Redacted headers (sensitive values should be hashed).
    #[norito(default)]
    pub headers: BTreeMap<String, RedactedHeaderValue>,
    /// Hash of the request body (keeps secrets off-chain).
    pub body_hash: Hash,
}
impl ConnectorRequest {
    /// Compute the canonical hash for this connector request.
    #[must_use]
    pub fn hash(&self) -> HashOf<Self> {
        HashOf::new(self)
    }
    /// Convenience helper that returns the untyped request hash.
    #[must_use]
    pub fn request_hash(&self) -> Hash {
        self.hash().into()
    }
    /// Validate that sensitive headers have been redacted (hashed).
    ///
    /// # Errors
    /// Returns [`OracleModelError::UnredactedSensitiveHeader`] if a sensitive header value remains plaintext.
    pub fn validate_redaction(&self) -> Result<(), OracleModelError> {
        for (name, value) in &self.headers {
            let lower = name.to_ascii_lowercase();
            if is_sensitive_header(&lower) && matches!(value, RedactedHeaderValue::Plain(_)) {
                return Err(OracleModelError::UnredactedSensitiveHeader {
                    header: name.clone(),
                });
            }
        }
        Ok(())
    }
}
fn is_sensitive_header(name: &str) -> bool {
    const SENSITIVE_PREFIXES: &[&str] = &["authorization", "proxy-authorization", "x-api", "api-"];
    const SENSITIVE_EXACT: &[&str] = &[
        "cookie",
        "set-cookie",
        "x-auth-token",
        "x-access-token",
        "bearer",
        "token",
        "secret",
    ];
    SENSITIVE_EXACT.contains(&name)
        || SENSITIVE_PREFIXES
            .iter()
            .any(|prefix| name.starts_with(prefix))
}
/// Connector response envelope with payload hash for audit.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::oracle::ConnectorResponse")]
pub struct ConnectorResponse {
    /// HTTP-style status code returned by the connector.
    pub status: u16,
    /// Hash of the payload (body) returned by the connector.
    pub payload_hash: Hash,
    /// Optional connector error classification.
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<ObservationErrorCode>,
}
impl ConnectorResponse {
    /// Canonical hash of the connector response.
    #[must_use]
    pub fn hash(&self) -> HashOf<Self> {
        HashOf::new(self)
    }
}
/// Keyed hash/HMAC used for PII-safe identifiers (e.g., social IDs).
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
pub struct KeyedHash {
    /// Identifier for the pepper/secret used to compute the hash.
    pub pepper_id: String,
    /// Hashed identifier (HMAC-like).
    pub digest: Hash,
}
impl KeyedHash {
    /// Compute a keyed hash using the provided pepper and payload.
    #[must_use]
    pub fn new(
        pepper_id: impl Into<String>,
        pepper: impl AsRef<[u8]>,
        payload: impl AsRef<[u8]>,
    ) -> Self {
        let mut data = Vec::with_capacity(pepper.as_ref().len() + payload.as_ref().len());
        data.extend_from_slice(pepper.as_ref());
        data.extend_from_slice(payload.as_ref());
        Self {
            pepper_id: pepper_id.into(),
            digest: Hash::new(data),
        }
    }
    /// Verify that `candidate` matches this keyed hash under the supplied pepper.
    #[must_use]
    pub fn verify(&self, pepper: impl AsRef<[u8]>, candidate: impl AsRef<[u8]>) -> bool {
        let expected = Self::new(self.pepper_id.clone(), pepper, candidate);
        expected.digest == self.digest
    }
}
/// Identifier of the canonical Twitter follow binding feed.
pub const TWITTER_FOLLOW_FEED_ID: &str = "twitter_follow_binding";
/// Status recorded for a Twitter follow binding attestation.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(tag = "status", content = "value")]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::oracle::TwitterBindingStatus")]
pub enum TwitterBindingStatus {
    /// Connector verified a follow for the target handle.
    Following,
    /// Connector could not verify the challenge tweet or follow.
    ChallengeMissing,
    /// Connector explicitly denied or rejected the follow binding.
    Denied,
}
/// Attestation produced by the twitter follow oracle feed.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::oracle::TwitterBindingAttestation")]
pub struct TwitterBindingAttestation {
    /// Pseudonymous keyed hash derived from the `twitter_user_id` and pepper.
    pub binding_hash: KeyedHash,
    /// UAID bound to the twitter user.
    pub uaid: UniversalAccountId,
    /// Reported follow status for the attestation.
    pub status: TwitterBindingStatus,
    /// Optional tweet identifier used for the follow challenge.
    #[norito(skip_serializing_if = "Option::is_none")]
    pub tweet_id: Option<String>,
    /// Hash of the challenge payload (optional).
    #[norito(skip_serializing_if = "Option::is_none")]
    pub challenge_hash: Option<Hash>,
    /// Absolute expiry timestamp in milliseconds since Unix epoch.
    pub expires_at_ms: u64,
    /// Timestamp (milliseconds) when the connector observed the follow state.
    pub observed_at_ms: u64,
    /// Canonical connector request hash for the attestation.
    pub request_hash: Hash,
    /// Slot the attestation corresponds to.
    pub slot: FeedSlot,
    /// Feed configuration version used by the committee.
    pub feed_config_version: FeedConfigVersion,
}
impl TwitterBindingAttestation {
    /// Observation value derived from the keyed hash (used to match aggregated feed outputs).
    #[must_use]
    pub fn observation_value(&self) -> ObservationValue {
        ObservationValue::from_keyed_hash(&self.binding_hash)
    }
    /// Whether the attestation has expired at the given timestamp.
    #[must_use]
    pub fn is_expired(&self, now_ms: u64) -> bool {
        now_ms >= self.expires_at_ms
    }
}
/// Persisted record for a twitter follow binding attestation.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::oracle::TwitterBindingRecord")]
pub struct TwitterBindingRecord {
    /// Feed identifier that produced the attestation.
    pub feed_id: FeedId,
    /// Oracle provider that submitted the attestation.
    pub provider: OracleId,
    /// Signed attestation payload.
    pub attestation: TwitterBindingAttestation,
    /// Timestamp (milliseconds) when the record was persisted.
    pub recorded_at_ms: u64,
}
impl TwitterBindingRecord {
    /// Digest used as the binding map key.
    #[must_use]
    pub fn binding_digest(&self) -> Hash {
        self.attestation.binding_hash.digest
    }
}
/// Signed observation outcome.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(tag = "kind", content = "value")]
#[allow(variant_size_differences)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::oracle::ObservationOutcome")]
pub enum ObservationOutcome {
    /// Successful value (fixed-point).
    Value(ObservationValue),
    /// Error reported by the connector.
    Error(ObservationErrorCode),
}
impl ObservationOutcome {
    /// Returns `true` when this outcome represents a successful value.
    #[must_use]
    pub fn is_value(&self) -> bool {
        matches!(self, Self::Value(_))
    }
}
/// Fixed-point observation value (mantissa + scale).
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    Default,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::oracle::ObservationValue")]
pub struct ObservationValue {
    /// Signed mantissa.
    #[norito(
        with = "crate::json_helpers::i128_string",
        bounded_with = "crate::json_helpers::i128_string::serialize_bounded"
    )]
    pub mantissa: i128,
    /// Decimal scale (number of fractional digits).
    pub scale: u32,
}
impl ObservationValue {
    /// Construct a new fixed-point observation value.
    #[must_use]
    pub fn new(mantissa: i128, scale: u32) -> Self {
        Self { mantissa, scale }
    }
    /// Derive a deterministic fixed-point value from a hash digest (scale = 0).
    ///
    /// This helper is intended for hashed identifiers such as UAIDs or keyed social IDs so oracle
    /// feeds can agree on an encoded value without leaking the underlying PII. The top bit is
    /// cleared to keep the mantissa non-negative.
    #[must_use]
    pub fn from_hash(hash: &Hash) -> Self {
        let mut mantissa_bytes = [0_u8; 16];
        mantissa_bytes.copy_from_slice(&hash.as_ref()[..16]);
        mantissa_bytes[15] &= 0x7F;
        Self::new(i128::from_le_bytes(mantissa_bytes), 0)
    }
    /// Derive a deterministic fixed-point value from a keyed hash digest.
    #[must_use]
    pub fn from_keyed_hash(keyed_hash: &KeyedHash) -> Self {
        Self::from_hash(&keyed_hash.digest)
    }
    /// Derive a deterministic fixed-point value from a UAID hash.
    #[must_use]
    pub fn from_uaid(uaid: &UniversalAccountId) -> Self {
        Self::from_hash(uaid.as_hash())
    }
}
/// Connector error codes surfaced by observations.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(tag = "error_code", content = "value")]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::oracle::ObservationErrorCode")]
pub enum ObservationErrorCode {
    /// The upstream resource could not be fetched.
    ResourceUnavailable,
    /// Authentication or credentials failed.
    AuthFailed,
    /// Request exceeded the allowed time budget.
    Timeout,
    /// Connector returned no payload or could not parse one.
    Missing,
    /// Custom error code (allows vendor-specific mapping).
    Other(u16),
}
/// Classification of connector errors for slashing/reward semantics.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(tag = "fault_class", content = "value")]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::oracle::ObservationErrorClass")]
pub enum ObservationErrorClass {
    /// Honest or transient failures (network, timeout).
    Honest,
    /// Misconfiguration or invalid credentials.
    Misconfigured,
    /// Connector returned no data.
    Missing,
}
impl ObservationErrorCode {
    /// Map error codes into fault classes for slashing/reward policy.
    #[must_use]
    pub fn classification(&self) -> ObservationErrorClass {
        match self {
            Self::ResourceUnavailable | Self::Timeout | Self::Other(_) => {
                ObservationErrorClass::Honest
            }
            Self::AuthFailed => ObservationErrorClass::Misconfigured,
            Self::Missing => ObservationErrorClass::Missing,
        }
    }
}
/// Observation payload signed by an oracle.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::oracle::ObservationBody")]
pub struct ObservationBody {
    /// Target feed identifier.
    pub feed_id: FeedId,
    /// Configuration version expected by the submitter.
    pub feed_config_version: FeedConfigVersion,
    /// Slot index for the observation.
    pub slot: FeedSlot,
    /// Oracle identifier (provider signing key).
    pub provider_id: OracleId,
    /// Connector identifier used to fetch this observation.
    pub connector_id: String,
    /// Connector version used to fetch this observation.
    pub connector_version: u32,
    /// Canonical hash of the upstream request.
    pub request_hash: Hash,
    /// Reported outcome.
    pub outcome: ObservationOutcome,
    /// Optional timestamp (audit-only; not used in aggregation).
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub timestamp_ms: Option<u64>,
}
impl ObservationBody {
    /// Compute the canonical digest of this observation body.
    #[must_use]
    pub fn hash(&self) -> HashOf<Self> {
        HashOf::new(self)
    }
}
/// Signed observation wrapper.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::oracle::Observation")]
pub struct Observation {
    /// Observation payload.
    pub body: ObservationBody,
    /// Oracle signature over the payload.
    pub signature: SignatureOf<ObservationBody>,
    /// The provider's key, carried after the signature and outside the signed
    /// bytes (`specs/account_id_commitment.md` section 6.2). Private: it is
    /// read only through [`Self::provider_key`], which binds it to
    /// `body.provider_id`.
    provider_key: PublicKey,
}
impl Observation {
    /// Assemble an observation from its parts, for a signature produced
    /// elsewhere. Nothing is checked here: [`Self::provider_key`] binds the key
    /// and a verifier checks the signature, as for a decoded observation.
    #[must_use]
    pub fn new(
        body: ObservationBody,
        signature: SignatureOf<ObservationBody>,
        provider_key: PublicKey,
    ) -> Self {
        Self {
            body,
            signature,
            provider_key,
        }
    }
    /// Sign `body` with the provider's private key and carry its public key.
    /// The signature covers `body` alone, as before the key was carried.
    ///
    /// # Errors
    ///
    /// Returns [`iroha_crypto::Error::Other`] when the key does not bind
    /// `body.provider_id` (a multisig or protocol provider, or another
    /// account's key), or a signing error when the cryptographic backend
    /// rejects the private key.
    pub fn try_sign(
        body: ObservationBody,
        private_key: &iroha_crypto::PrivateKey,
    ) -> Result<Self, iroha_crypto::Error> {
        let provider_key = PublicKey::from(private_key.clone());
        if body.provider_id.bind_signer_key(&provider_key).is_err() {
            return Err(iroha_crypto::Error::Other(
                "oracle observation provider_id does not match signing private key".to_owned(),
            ));
        }
        let signature = SignatureOf::try_new(private_key, &body)?;
        Ok(Self::new(body, signature, provider_key))
    }
    /// Typed digest of the observation payload.
    #[must_use]
    pub fn hash(&self) -> HashOf<ObservationBody> {
        self.body.hash()
    }
    /// The carried provider key, once it binds `body.provider_id` as
    /// `AccountId::new(provider_key) == body.provider_id`
    /// (`specs/account_id_commitment.md` section 6.2). The class is checked
    /// first; the key's encoding was checked when it decoded.
    ///
    /// A verifier maps the error before it verifies the signature and never
    /// slashes for it: Core's oracle signature error, with "oracle provider key
    /// does not match the provider" for a mismatch, and the fee-evidence
    /// verifiers' "reference provider key does not match the provider".
    ///
    /// # Errors
    ///
    /// [`SignerKeyError::NotSingleKey`] for a multisig or protocol provider,
    /// and [`SignerKeyError::KeyMismatch`] for a key that is not the
    /// provider's.
    pub fn provider_key(&self) -> Result<&PublicKey, SignerKeyError> {
        self.body.provider_id.bind_signer_key(&self.provider_key)
    }
    /// Gossip key scoped to `(feed_id, feed_config_version, slot)`.
    #[must_use]
    pub fn gossip_key(&self) -> GossipKey {
        GossipKey::new(
            self.body.feed_id.clone(),
            self.body.feed_config_version,
            self.body.slot,
        )
    }
    /// Replay key scoped to `(feed_id, feed_config_version, slot, request_hash)`.
    #[must_use]
    pub fn replay_key(&self) -> ReplayKey {
        ReplayKey::new(
            self.body.feed_id.clone(),
            self.body.feed_config_version,
            self.body.slot,
            self.body.request_hash,
        )
    }
}
/// Aggregated entry inside a report.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::oracle::ReportEntry")]
pub struct ReportEntry {
    /// Oracle identifier (committee member).
    pub oracle_id: OracleId,
    /// Digest of the signed observation payload.
    pub observation_hash: HashOf<ObservationBody>,
    /// Value used for aggregation (fixed-point).
    pub value: ObservationValue,
    /// Whether the observation was classified as an outlier.
    pub outlier: bool,
}
/// Report payload signed by the submitter.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::oracle::ReportBody")]
pub struct ReportBody {
    /// Target feed identifier.
    pub feed_id: FeedId,
    /// Configuration version used for aggregation.
    pub feed_config_version: FeedConfigVersion,
    /// Slot index covered by this report.
    pub slot: FeedSlot,
    /// Canonical request hash shared across the committee.
    pub request_hash: Hash,
    /// Sorted aggregated entries (by `oracle_id`).
    pub entries: Vec<ReportEntry>,
    /// Submitter (committee member) that built the report.
    pub submitter: OracleId,
}
impl ReportBody {
    /// Compute the canonical digest of this report body.
    #[must_use]
    pub fn hash(&self) -> HashOf<Self> {
        HashOf::new(self)
    }
}
/// Signed oracle report.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::oracle::Report")]
pub struct Report {
    /// Report payload.
    pub body: ReportBody,
    /// Signature over the report payload by the submitter.
    pub signature: SignatureOf<ReportBody>,
}
impl Report {
    /// Typed digest of the report payload.
    #[must_use]
    pub fn hash(&self) -> HashOf<ReportBody> {
        self.body.hash()
    }
    /// Gossip key scoped to `(feed_id, feed_config_version, slot)`.
    #[must_use]
    pub fn gossip_key(&self) -> GossipKey {
        GossipKey::new(
            self.body.feed_id.clone(),
            self.body.feed_config_version,
            self.body.slot,
        )
    }
    /// Replay key scoped to `(feed_id, feed_config_version, slot, request_hash)`.
    #[must_use]
    pub fn replay_key(&self) -> ReplayKey {
        ReplayKey::new(
            self.body.feed_id.clone(),
            self.body.feed_config_version,
            self.body.slot,
            self.body.request_hash,
        )
    }
}
/// Aggregation success payload.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::oracle::FeedSuccess")]
pub struct FeedSuccess {
    /// Aggregated value.
    pub value: ObservationValue,
    /// Entries that contributed to the final value.
    pub entries: Vec<ReportEntry>,
}
/// Aggregation error payload.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::oracle::FeedError")]
pub struct FeedError {
    /// Error code shared by observations.
    pub code: ObservationErrorCode,
}
/// Outcome persisted in the ledger after aggregation.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(tag = "result", content = "detail")]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::oracle::FeedEventOutcome")]
pub enum FeedEventOutcome {
    /// Aggregation succeeded and produced a consensus value.
    Success(FeedSuccess),
    /// All observations failed with the same error code.
    Error(FeedError),
    /// No valid observations were received within the slot window.
    Missing,
}
/// Event emitted after processing a feed slot.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::oracle::FeedEvent")]
pub struct FeedEvent {
    /// Feed identifier.
    pub feed_id: FeedId,
    /// Configuration version used for the event.
    pub feed_config_version: FeedConfigVersion,
    /// Slot index.
    pub slot: FeedSlot,
    /// Canonical request hash for the processed window.
    pub request_hash: Hash,
    /// Aggregation outcome.
    pub outcome: FeedEventOutcome,
}
/// Classification for oracle penalties.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(tag = "kind", content = "detail")]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::oracle::OraclePenaltyKind")]
pub enum OraclePenaltyKind {
    /// Observation was marked as an outlier during aggregation.
    Outlier,
    /// Observation reported an explicit error outcome.
    Error,
    /// Provider failed to submit an observation for the slot.
    NoShow,
    /// Observation failed admission (e.g., signature/format errors).
    BadSignature,
    /// Penalty applied as part of a dispute resolution.
    Dispute,
}
/// Penalty record emitted when a provider is slashed.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::oracle::OraclePenalty")]
pub struct OraclePenalty {
    /// Feed identifier.
    pub feed_id: FeedId,
    /// Configuration version used for the event.
    pub feed_config_version: FeedConfigVersion,
    /// Slot index.
    pub slot: FeedSlot,
    /// Canonical request hash for the slot.
    pub request_hash: Hash,
    /// Provider that incurred the penalty.
    pub oracle_id: OracleId,
    /// Kind of penalty that was applied.
    pub kind: OraclePenaltyKind,
    /// Amount slashed from the provider.
    pub amount: Quantity,
}
/// Reward record emitted when a provider is paid for an inlier observation.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::oracle::OracleReward")]
pub struct OracleReward {
    /// Feed identifier.
    pub feed_id: FeedId,
    /// Configuration version used for the event.
    pub feed_config_version: FeedConfigVersion,
    /// Slot index.
    pub slot: FeedSlot,
    /// Canonical request hash for the slot.
    pub request_hash: Hash,
    /// Provider that earned the reward.
    pub oracle_id: OracleId,
    /// Amount paid to the provider.
    pub amount: Quantity,
}
/// Key identifying per-provider aggregation statistics for a feed.
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::oracle::OracleProviderKey")]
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
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
pub struct OracleProviderKey {
    /// Feed identifier.
    pub feed_id: FeedId,
    /// Provider account identifier.
    pub provider_id: AccountId,
}
impl OracleProviderKey {
    /// Construct a new provider key.
    #[must_use]
    pub fn new(feed_id: FeedId, provider_id: AccountId) -> Self {
        Self {
            feed_id,
            provider_id,
        }
    }
}
/// Aggregate counters for a provider across feed slots.
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::oracle::OracleProviderStats")]
pub struct OracleProviderStats {
    /// Number of inlier observations.
    pub inliers: u64,
    /// Number of outlier observations.
    pub outliers: u64,
    /// Number of error observations.
    pub errors: u64,
    /// Number of missed submissions.
    pub no_shows: u64,
    /// Number of rewards applied.
    pub rewards: u64,
    /// Number of slashes applied.
    pub slashes: u64,
}
impl OracleProviderStats {
    /// Maximum reputation score in basis points.
    pub const MAX_REPUTATION_SCORE_BPS: u16 = 10_000;
    /// Increment the reward counter.
    pub fn record_reward(&mut self) {
        self.rewards = self.rewards.saturating_add(1);
    }
    /// Increment the slash counter.
    pub fn record_slash(&mut self) {
        self.slashes = self.slashes.saturating_add(1);
    }
    /// Total provider outcomes observed by aggregation economics.
    #[must_use]
    pub fn total_outcomes(&self) -> u64 {
        u64::try_from(self.total_outcomes_u128()).unwrap_or(u64::MAX)
    }
    /// Deterministic inlier-share reputation score in basis points.
    ///
    /// Providers with no observed outcomes keep a neutral full score; callers
    /// that require eligibility should query feed membership separately.
    #[must_use]
    pub fn reputation_score_bps(&self) -> u16 {
        let total = self.total_outcomes_u128();
        if total == 0 {
            return Self::MAX_REPUTATION_SCORE_BPS;
        }
        let score = u128::from(self.inliers)
            .saturating_mul(u128::from(Self::MAX_REPUTATION_SCORE_BPS))
            / total;
        u16::try_from(score).expect("inlier-share score is capped at 10_000 bps")
    }
    /// Reputation score after a signed governance adjustment, clamped to `0..=10000`.
    #[must_use]
    pub fn adjusted_reputation_score_bps(&self, adjustment_bps: i16) -> u16 {
        let adjusted =
            i32::from(self.reputation_score_bps()).saturating_add(i32::from(adjustment_bps));
        u16::try_from(adjusted.clamp(0, i32::from(Self::MAX_REPUTATION_SCORE_BPS)))
            .expect("adjusted reputation score is clamped to u16")
    }
    fn total_outcomes_u128(&self) -> u128 {
        u128::from(self.inliers)
            + u128::from(self.outliers)
            + u128::from(self.errors)
            + u128::from(self.no_shows)
    }
}
/// Query record carrying a provider key together with its aggregate counters.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::oracle::OracleProviderStatsRecord")]
pub struct OracleProviderStatsRecord {
    /// Feed/provider key identifying the counters.
    pub key: OracleProviderKey,
    /// Aggregate counters for the provider.
    pub stats: OracleProviderStats,
}
/// Identifier for an oracle dispute.
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::oracle::OracleDisputeId")]
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Encode,
    Decode,
    IntoSchema,
    Default,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
pub struct OracleDisputeId(pub u64);
/// Resolution status for a dispute.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(tag = "outcome", content = "detail")]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::oracle::OracleDisputeOutcome")]
pub enum OracleDisputeOutcome {
    /// Dispute upheld; full penalty applied.
    Upheld,
    /// Dispute partially upheld; reduced penalty applied.
    Reduced,
    /// Dispute deemed frivolous; challenger is penalised.
    Frivolous,
}
/// Persisted record for a dispute.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::oracle::OracleDispute")]
pub struct OracleDispute {
    /// Unique dispute identifier.
    pub id: OracleDisputeId,
    /// Feed identifier.
    pub feed_id: FeedId,
    /// Slot index.
    pub slot: FeedSlot,
    /// Canonical request hash for the slot.
    pub request_hash: Hash,
    /// Account that opened the dispute.
    pub challenger: AccountId,
    /// Provider being challenged.
    pub target: OracleId,
    /// Bond amount staked by the challenger.
    pub bond: Quantity,
    /// Evidence hashes supplied by the challenger.
    #[norito(default)]
    pub evidence: Vec<Hash>,
    /// Optional human-readable reason.
    pub reason: String,
    /// Current outcome for the dispute.
    pub status: OracleDisputeStatus,
}
/// Lifecycle status for an oracle dispute.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(tag = "status", content = "detail")]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::oracle::OracleDisputeStatus")]
pub enum OracleDisputeStatus {
    /// Dispute is open and awaiting resolution.
    Open,
    /// Dispute was resolved with an outcome.
    Resolved(OracleDisputeOutcome),
    /// Dispute was dismissed without penalties.
    Dismissed,
}
/// Gossip key identifying observation/report messages for replay protection.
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
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::oracle::GossipKey")]
pub struct GossipKey {
    /// Feed identifier.
    pub feed_id: FeedId,
    /// Configuration version.
    pub feed_config_version: FeedConfigVersion,
    /// Slot index.
    pub slot: FeedSlot,
}
impl GossipKey {
    /// Construct a new gossip key.
    #[must_use]
    pub fn new(feed_id: FeedId, feed_config_version: FeedConfigVersion, slot: FeedSlot) -> Self {
        Self {
            feed_id,
            feed_config_version,
            slot,
        }
    }
}
/// Replay key extending [`GossipKey`] with the canonical request hash.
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
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::oracle::ReplayKey")]
pub struct ReplayKey {
    /// Gossip key components.
    pub gossip: GossipKey,
    /// Canonical request hash.
    pub request_hash: Hash,
}
impl ReplayKey {
    /// Build a replay key from its components.
    #[must_use]
    pub fn new(
        feed_id: FeedId,
        feed_config_version: FeedConfigVersion,
        slot: FeedSlot,
        request_hash: Hash,
    ) -> Self {
        Self {
            gossip: GossipKey {
                feed_id,
                feed_config_version,
                slot,
            },
            request_hash,
        }
    }
}
/// Replay outcomes emitted by [`ReplayProtection`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplayStatus {
    /// First time seeing this replay key within the window.
    Fresh,
    /// Replay detected (same key within the window).
    Duplicate,
    /// Replay key is too old for the configured window.
    Expired,
}
/// Sliding-window replay protection keyed by `(feed, version, slot, request_hash)`.
#[derive(Debug)]
pub struct ReplayProtection {
    window_slots: NonZeroU64,
    seen: BTreeMap<ReplayKey, FeedSlot>,
}
impl ReplayProtection {
    /// Create a new replay guard with the given slot window.
    #[must_use]
    pub fn new(window_slots: NonZeroU64) -> Self {
        Self {
            window_slots,
            seen: BTreeMap::new(),
        }
    }
    /// Record a replay key and return whether it is new, duplicate, or expired.
    #[must_use]
    pub fn record(&mut self, key: ReplayKey, current_slot: FeedSlot) -> ReplayStatus {
        let earliest_slot = current_slot.saturating_sub(self.window_slots.get());
        if key.gossip.slot < earliest_slot {
            return ReplayStatus::Expired;
        }
        self.seen.retain(|_, slot| *slot >= earliest_slot);
        if let Some(last_seen) = self.seen.get(&key)
            && *last_seen >= earliest_slot
        {
            return ReplayStatus::Duplicate;
        }
        self.seen.insert(key, current_slot);
        ReplayStatus::Fresh
    }
}
/// Deterministic committee draw for a feed and epoch.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::oracle::CommitteeDraw")]
pub struct CommitteeDraw {
    /// Seed used to derive ordering and leader selection.
    pub seed: Hash,
    /// Selected committee members in deterministic order.
    pub members: Vec<OracleId>,
}
impl CommitteeDraw {
    /// Deterministically select the slot leader from the committee.
    #[must_use]
    pub fn leader_for_slot(&self, slot: FeedSlot) -> Option<OracleId> {
        if self.members.is_empty() {
            return None;
        }
        let mut seed_bytes = Vec::with_capacity(Hash::LENGTH + std::mem::size_of::<FeedSlot>());
        seed_bytes.extend_from_slice(self.seed.as_ref());
        seed_bytes.extend_from_slice(&slot.to_le_bytes());
        let leader_hash = Hash::new(seed_bytes);
        let leader_seed = u64::from_le_bytes(
            leader_hash.as_ref()[..8]
                .try_into()
                .expect("8 bytes available"),
        );
        let len_u64 = u64::try_from(self.members.len()).unwrap_or(u64::MAX);
        let idx = usize::try_from(leader_seed % len_u64).unwrap_or(0);
        self.members.get(idx).cloned()
    }
}
/// Compute the deterministic committee draw for a feed/epoch using the validator set root.
#[must_use]
pub fn derive_committee(
    feed_id: &FeedId,
    feed_config_version: FeedConfigVersion,
    epoch: u64,
    validator_set_root: &Hash,
    providers: &[OracleId],
    committee_size: NonZeroUsize,
) -> CommitteeDraw {
    let mut seed_bytes = Vec::with_capacity(Hash::LENGTH + 24);
    seed_bytes.extend_from_slice(validator_set_root.as_ref());
    seed_bytes.extend_from_slice(&feed_id.encode());
    seed_bytes.extend_from_slice(&feed_config_version.encode());
    seed_bytes.extend_from_slice(&epoch.to_le_bytes());
    let seed = Hash::new(seed_bytes);
    let mut scored: Vec<(OracleId, [u8; Hash::LENGTH])> = providers
        .iter()
        .cloned()
        .map(|oracle_id| {
            let mut bytes = Vec::with_capacity(Hash::LENGTH + 32);
            bytes.extend_from_slice(seed.as_ref());
            bytes.extend_from_slice(&oracle_id.encode());
            let digest = Hash::new(bytes);
            (oracle_id, *digest.as_ref())
        })
        .collect();
    // Deduplicate providers while preserving the lowest hash score.
    scored.sort_by(|left, right| match left.0.cmp(&right.0) {
        Ordering::Equal => left.1.cmp(&right.1),
        other => other,
    });
    scored.dedup_by(|left, right| left.0 == right.0);
    // Re-sort by score to pick the top committee_size providers.
    scored.sort_by_key(|left| left.1);
    let members: Vec<OracleId> = scored
        .into_iter()
        .map(|(oracle_id, _)| oracle_id)
        .take(committee_size.get())
        .collect();
    CommitteeDraw { seed, members }
}
/// Oracle ABI manifest used to pin the schema for on-chain validation.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::oracle::OracleAbiManifest")]
pub struct OracleAbiManifest {
    /// ABI version identifier.
    pub version: u32,
    /// Type name for the feed configuration.
    pub feed_config: String,
    /// Type name for observations.
    pub observation: String,
    /// Type name for reports.
    pub report: String,
    /// Type name for feed events.
    pub feed_event: String,
    /// Gossip key type name.
    pub gossip_key: String,
    /// Replay key type name.
    pub replay_key: String,
}
impl OracleAbiManifest {
    /// Current ABI version for the oracle schema.
    pub const VERSION: u32 = 1;
    /// Build the canonical manifest for the current version.
    #[must_use]
    pub fn v1() -> Self {
        Self {
            version: Self::VERSION,
            feed_config: FeedConfig::type_name(),
            observation: Observation::type_name(),
            report: Report::type_name(),
            feed_event: FeedEvent::type_name(),
            gossip_key: GossipKey::type_name(),
            replay_key: ReplayKey::type_name(),
        }
    }
}
/// Canonical ABI hash for the oracle message schema (blake2b-256 over the manifest).
#[must_use]
pub fn oracle_abi_hash() -> HashOf<OracleAbiManifest> {
    HashOf::new(&OracleAbiManifest::v1())
}
/// Backoff policy used by connectors to retry within the active slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FetchDiscipline {
    /// Maximum number of attempts (including the initial fetch at `slot`).
    pub max_attempts: NonZeroUsize,
    /// Base backoff expressed in slots between attempts.
    pub base_backoff_slots: NonZeroU64,
    /// Maximum jitter applied to each retry (0 = no jitter).
    pub jitter_max_slots: u64,
}
impl Default for FetchDiscipline {
    fn default() -> Self {
        Self {
            max_attempts: NonZeroUsize::new(2).expect("non-zero attempts"),
            base_backoff_slots: NonZeroU64::new(1).expect("non-zero backoff"),
            jitter_max_slots: 0,
        }
    }
}
/// Deterministic fetch schedule for a provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FetchPlan {
    /// Whether the provider is allowed to fetch (must be in committee).
    pub allowed: bool,
    /// Slots when the provider should attempt fetches (sorted, unique).
    pub attempts: Vec<FeedSlot>,
}
impl FetchPlan {
    /// Returns `true` when fetches are allowed for this plan.
    #[must_use]
    pub fn is_allowed(&self) -> bool {
        self.allowed
    }
}
/// Build a deterministic fetch plan for a provider using the committee draw.
#[must_use]
pub fn plan_committee_fetches(
    committee: &CommitteeDraw,
    provider_id: &OracleId,
    slot: FeedSlot,
    policy: FetchDiscipline,
    request_hash: &Hash,
) -> FetchPlan {
    if !committee.members.contains(provider_id) {
        return FetchPlan {
            allowed: false,
            attempts: Vec::new(),
        };
    }
    let mut attempts = Vec::with_capacity(policy.max_attempts.get());
    attempts.push(slot);
    for attempt_idx in 1..policy.max_attempts.get() {
        let jitter = if policy.jitter_max_slots == 0 {
            0
        } else {
            let mut seed_bytes = Vec::with_capacity(Hash::LENGTH + 16);
            seed_bytes.extend_from_slice(provider_id.encode().as_ref());
            seed_bytes.extend_from_slice(request_hash.as_ref());
            seed_bytes.extend_from_slice(&(attempt_idx as u64).to_le_bytes());
            let jitter_hash = Hash::new(seed_bytes);
            u64::from_le_bytes(
                jitter_hash.as_ref()[..8]
                    .try_into()
                    .expect("8 bytes available for jitter"),
            ) % (policy.jitter_max_slots + 1)
        };
        let next = slot
            .saturating_add(policy.base_backoff_slots.get() * attempt_idx as u64)
            .saturating_add(jitter);
        attempts.push(next);
    }
    attempts.sort_unstable();
    attempts.dedup();
    FetchPlan {
        allowed: true,
        attempts,
    }
}
/// Aggregated report and outcome for a feed slot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AggregationOutput {
    /// Built report body (entries include outlier flags).
    pub report: ReportBody,
    /// Aggregation outcome persisted on-chain.
    pub outcome: FeedEventOutcome,
}
impl AggregationOutput {
    /// Convert aggregation output into a feed event.
    #[must_use]
    pub fn into_feed_event(self) -> FeedEvent {
        FeedEvent {
            feed_id: self.report.feed_id.clone(),
            feed_config_version: self.report.feed_config_version,
            slot: self.report.slot,
            request_hash: self.report.request_hash,
            outcome: self.outcome,
        }
    }
}
/// Errors surfaced while aggregating observations into a report.
#[derive(thiserror::Error, Debug, PartialEq, Eq)]
pub enum OracleAggregationError {
    /// Generic model validation failure (feed/config/connector/cadence).
    #[error(transparent)]
    Model(#[from] OracleModelError),
    /// Observation was recorded for a different slot than expected.
    #[error("observation slot mismatch: expected {expected}, got {provided}")]
    SlotMismatch {
        /// Slot expected by the caller.
        expected: FeedSlot,
        /// Slot provided by the observation.
        provided: FeedSlot,
    },
    /// Observation used a different request hash than the aggregation window.
    #[error("request hash mismatch: expected {expected}, got {provided}")]
    RequestHashMismatch {
        /// Expected request hash.
        expected: Hash,
        /// Provided request hash.
        provided: Hash,
    },
    /// Observation came from an oracle not present in the feed provider list.
    #[error("observation from unknown provider {oracle_id}")]
    UnknownProvider {
        /// Oracle identifier that is not part of the feed.
        oracle_id: OracleId,
    },
    /// Duplicate observation detected for the same provider within the slot.
    #[error("duplicate observation from {oracle_id}")]
    DuplicateObservation {
        /// Oracle identifier that sent multiple observations.
        oracle_id: OracleId,
    },
    /// Observation count exceeds the feed cap.
    #[error("too many observations: provided {provided}, max {max}")]
    TooManyObservations {
        /// Number of observations provided.
        provided: usize,
        /// Maximum allowed observations.
        max: u16,
    },
    /// Observation values use mismatched decimal scales.
    #[error("mismatched scales: expected {expected}, got {provided}")]
    MismatchedScale {
        /// Expected scale (from the first observation).
        expected: u32,
        /// Provided scale that differed.
        provided: u32,
    },
    /// Observation value encoding exceeds the feed cap.
    #[error("observation value too long: encoded {len} > max {max}")]
    ValueTooLong {
        /// Encoded value length in bytes.
        len: usize,
        /// Maximum allowed length.
        max: u16,
    },
    /// Outlier filtering rejected all values.
    #[error("no inlier values after outlier filtering")]
    NoInliers,
    /// Not enough observations reached quorum for the requested outcome.
    #[error("insufficient oracle quorum: required {required}, provided {provided}")]
    InsufficientQuorum {
        /// Required observations for quorum.
        required: u16,
        /// Observations available for the attempted outcome.
        provided: usize,
    },
    /// The feed/version/slot/request window was already processed.
    #[error(
        "oracle window already processed: feed `{feed_id}` version {} slot {slot} request {request_hash}",
        feed_config_version.0
    )]
    ProcessedWindow {
        /// Feed identifier.
        feed_id: FeedId,
        /// Feed configuration version.
        feed_config_version: FeedConfigVersion,
        /// Slot index.
        slot: FeedSlot,
        /// Request hash.
        request_hash: Hash,
    },
    /// The requested window is older than the feed replay window.
    #[error(
        "stale oracle window: feed `{feed_id}` version {} slot {slot} request {request_hash}, latest slot {latest_slot}, replay window {replay_window_slots}",
        feed_config_version.0
    )]
    StaleWindow {
        /// Feed identifier.
        feed_id: FeedId,
        /// Feed configuration version.
        feed_config_version: FeedConfigVersion,
        /// Slot index.
        slot: FeedSlot,
        /// Request hash.
        request_hash: Hash,
        /// Latest retained processed slot for this feed.
        latest_slot: FeedSlot,
        /// Replay window length in slots.
        replay_window_slots: u64,
    },
    /// Error observations exceeded the feed error-rate budget.
    #[error(
        "oracle error rate exceeded: errors {errors}, observations {observations}, max {max_error_rate_bps} bps"
    )]
    ErrorRateExceeded {
        /// Error observations in the window.
        errors: usize,
        /// Total observations in the window.
        observations: usize,
        /// Maximum tolerated error rate in basis points.
        max_error_rate_bps: u16,
    },
}
/// Stable rejection codes for oracle aggregation failures.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OracleRejectionCode {
    /// Report contained more entries than the feed permits.
    ModelTooManyEntries,
    /// Duplicate oracle identifier detected in a report.
    ModelDuplicateOracle,
    /// Slot is inactive for the given cadence.
    ModelInactiveSlot,
    /// Feed identifier did not match the expected configuration.
    ModelFeedMismatch,
    /// Feed configuration version mismatch.
    ModelFeedVersionMismatch,
    /// Observation referenced a different connector id/version from the feed.
    ModelConnectorMismatch,
    /// Sensitive headers must be redacted (hashed) before being stored.
    ModelUnredactedSensitiveHeader,
    /// Observation was recorded for a different slot than expected.
    AggregationSlotMismatch,
    /// Observation used a different request hash than the aggregation window.
    AggregationRequestHashMismatch,
    /// Observation came from an oracle not present in the feed provider list.
    AggregationUnknownProvider,
    /// Duplicate observation detected for the same provider within the slot.
    AggregationDuplicateObservation,
    /// Observation count exceeds the feed cap.
    AggregationTooManyObservations,
    /// Observation values use mismatched decimal scales.
    AggregationMismatchedScale,
    /// Observation value encoding exceeds the feed cap.
    AggregationValueTooLong,
    /// Outlier filtering rejected all values.
    AggregationNoInliers,
    /// Not enough observations reached quorum.
    AggregationInsufficientQuorum,
    /// Window was already processed.
    AggregationProcessedWindow,
    /// Window is older than the configured replay window.
    AggregationStaleWindow,
    /// Error observations exceeded the configured error-rate budget.
    AggregationErrorRateExceeded,
}
impl OracleRejectionCode {
    /// Stable string identifier for the rejection code.
    #[must_use]
    pub const fn as_code(self) -> &'static str {
        match self {
            Self::ModelTooManyEntries => "oracle_model_too_many_entries",
            Self::ModelDuplicateOracle => "oracle_model_duplicate_oracle",
            Self::ModelInactiveSlot => "oracle_model_inactive_slot",
            Self::ModelFeedMismatch => "oracle_model_feed_mismatch",
            Self::ModelFeedVersionMismatch => "oracle_model_feed_version_mismatch",
            Self::ModelConnectorMismatch => "oracle_model_connector_mismatch",
            Self::ModelUnredactedSensitiveHeader => "oracle_model_unredacted_sensitive_header",
            Self::AggregationSlotMismatch => "oracle_agg_slot_mismatch",
            Self::AggregationRequestHashMismatch => "oracle_agg_request_hash_mismatch",
            Self::AggregationUnknownProvider => "oracle_agg_unknown_provider",
            Self::AggregationDuplicateObservation => "oracle_agg_duplicate_observation",
            Self::AggregationTooManyObservations => "oracle_agg_too_many_observations",
            Self::AggregationMismatchedScale => "oracle_agg_mismatched_scale",
            Self::AggregationValueTooLong => "oracle_agg_value_too_long",
            Self::AggregationNoInliers => "oracle_agg_no_inliers",
            Self::AggregationInsufficientQuorum => "oracle_agg_insufficient_quorum",
            Self::AggregationProcessedWindow => "oracle_agg_processed_window",
            Self::AggregationStaleWindow => "oracle_agg_stale_window",
            Self::AggregationErrorRateExceeded => "oracle_agg_error_rate_exceeded",
        }
    }
    /// Human-readable description of the rejection.
    #[must_use]
    pub const fn description(self) -> &'static str {
        match self {
            Self::ModelTooManyEntries => {
                "report contained more entries than the feed configuration allows"
            }
            Self::ModelDuplicateOracle => "duplicate oracle entry detected in the report",
            Self::ModelInactiveSlot => "observation slot is not active for the configured cadence",
            Self::ModelFeedMismatch => "feed identifier differs from the registered feed",
            Self::ModelFeedVersionMismatch => {
                "feed configuration version differs from the active version"
            }
            Self::ModelConnectorMismatch => {
                "connector id/version does not match the feed configuration"
            }
            Self::ModelUnredactedSensitiveHeader => {
                "sensitive connector header must be hashed before submission"
            }
            Self::AggregationSlotMismatch => "observation slot differs from the aggregation window",
            Self::AggregationRequestHashMismatch => {
                "observation request hash differs from the aggregation window"
            }
            Self::AggregationUnknownProvider => {
                "observation provider is not part of the configured feed committee"
            }
            Self::AggregationDuplicateObservation => {
                "duplicate observation received for the same provider and slot"
            }
            Self::AggregationTooManyObservations => {
                "observation count exceeds the feed configuration cap"
            }
            Self::AggregationMismatchedScale => {
                "observation values use mixed decimal scales within the slot"
            }
            Self::AggregationValueTooLong => "observation value encoding exceeds configured length",
            Self::AggregationNoInliers => {
                "outlier filtering rejected all observations for the slot"
            }
            Self::AggregationInsufficientQuorum => {
                "not enough matching oracle observations reached quorum"
            }
            Self::AggregationProcessedWindow => {
                "the feed/version/slot/request window was already processed"
            }
            Self::AggregationStaleWindow => {
                "the feed/version/slot/request window is outside the replay window"
            }
            Self::AggregationErrorRateExceeded => {
                "connector error observations exceeded the configured error-rate budget"
            }
        }
    }
    /// Category of the rejection (model vs aggregation).
    #[must_use]
    pub const fn category(self) -> &'static str {
        match self {
            Self::ModelTooManyEntries
            | Self::ModelDuplicateOracle
            | Self::ModelInactiveSlot
            | Self::ModelFeedMismatch
            | Self::ModelFeedVersionMismatch
            | Self::ModelConnectorMismatch
            | Self::ModelUnredactedSensitiveHeader => "model",
            Self::AggregationSlotMismatch
            | Self::AggregationRequestHashMismatch
            | Self::AggregationUnknownProvider
            | Self::AggregationDuplicateObservation
            | Self::AggregationTooManyObservations
            | Self::AggregationMismatchedScale
            | Self::AggregationValueTooLong
            | Self::AggregationNoInliers
            | Self::AggregationInsufficientQuorum
            | Self::AggregationProcessedWindow
            | Self::AggregationStaleWindow
            | Self::AggregationErrorRateExceeded => "aggregation",
        }
    }
    /// Ordered list of all rejection codes.
    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[
            Self::ModelTooManyEntries,
            Self::ModelDuplicateOracle,
            Self::ModelInactiveSlot,
            Self::ModelFeedMismatch,
            Self::ModelFeedVersionMismatch,
            Self::ModelConnectorMismatch,
            Self::ModelUnredactedSensitiveHeader,
            Self::AggregationSlotMismatch,
            Self::AggregationRequestHashMismatch,
            Self::AggregationUnknownProvider,
            Self::AggregationDuplicateObservation,
            Self::AggregationTooManyObservations,
            Self::AggregationMismatchedScale,
            Self::AggregationValueTooLong,
            Self::AggregationNoInliers,
            Self::AggregationInsufficientQuorum,
            Self::AggregationProcessedWindow,
            Self::AggregationStaleWindow,
            Self::AggregationErrorRateExceeded,
        ]
    }
}
impl From<&OracleAggregationError> for OracleRejectionCode {
    fn from(err: &OracleAggregationError) -> Self {
        match err {
            OracleAggregationError::Model(model) => model.into(),
            OracleAggregationError::SlotMismatch { .. } => Self::AggregationSlotMismatch,
            OracleAggregationError::RequestHashMismatch { .. } => {
                Self::AggregationRequestHashMismatch
            }
            OracleAggregationError::UnknownProvider { .. } => Self::AggregationUnknownProvider,
            OracleAggregationError::DuplicateObservation { .. } => {
                Self::AggregationDuplicateObservation
            }
            OracleAggregationError::TooManyObservations { .. } => {
                Self::AggregationTooManyObservations
            }
            OracleAggregationError::MismatchedScale { .. } => Self::AggregationMismatchedScale,
            OracleAggregationError::ValueTooLong { .. } => Self::AggregationValueTooLong,
            OracleAggregationError::NoInliers => Self::AggregationNoInliers,
            OracleAggregationError::InsufficientQuorum { .. } => {
                Self::AggregationInsufficientQuorum
            }
            OracleAggregationError::ProcessedWindow { .. } => Self::AggregationProcessedWindow,
            OracleAggregationError::StaleWindow { .. } => Self::AggregationStaleWindow,
            OracleAggregationError::ErrorRateExceeded { .. } => Self::AggregationErrorRateExceeded,
        }
    }
}
impl From<&OracleModelError> for OracleRejectionCode {
    fn from(err: &OracleModelError) -> Self {
        match err {
            OracleModelError::TooManyEntries { .. } => Self::ModelTooManyEntries,
            OracleModelError::DuplicateOracle { .. } => Self::ModelDuplicateOracle,
            OracleModelError::InactiveSlot { .. } => Self::ModelInactiveSlot,
            OracleModelError::FeedMismatch { .. } => Self::ModelFeedMismatch,
            OracleModelError::FeedVersionMismatch { .. } => Self::ModelFeedVersionMismatch,
            OracleModelError::ConnectorMismatch { .. } => Self::ModelConnectorMismatch,
            OracleModelError::UnredactedSensitiveHeader { .. } => {
                Self::ModelUnredactedSensitiveHeader
            }
        }
    }
}
fn abs_i128(value: i128) -> i128 {
    if value >= 0 {
        value
    } else {
        // SAFETY: two's complement i128::MIN.abs() would overflow; saturate.
        value.saturating_mul(-1)
    }
}
fn median(sorted: &[i128]) -> i128 {
    let mid = sorted.len() / 2;
    if sorted.len().is_multiple_of(2) {
        sorted[mid - 1]
            .saturating_add(sorted[mid])
            .checked_div(2)
            .unwrap_or(sorted[mid - 1])
    } else {
        sorted[mid]
    }
}
fn percentile(sorted: &[i128], percentile_bps: u16) -> i128 {
    if sorted.is_empty() {
        return 0;
    }
    let idx = ((sorted.len() as u128 - 1) * u128::from(percentile_bps)) / 10_000;
    let idx = usize::try_from(idx).unwrap_or_else(|_| sorted.len().saturating_sub(1));
    sorted[idx]
}
/// Aggregate observations into a report and feed event outcome.
///
/// # Errors
/// Propagates [`OracleAggregationError`] when validation fails or aggregation cannot be computed.
#[allow(clippy::too_many_lines)]
pub fn aggregate_observations(
    config: &FeedConfig,
    slot: FeedSlot,
    request_hash: Hash,
    submitter: OracleId,
    observations: &[Observation],
) -> Result<AggregationOutput, OracleAggregationError> {
    config.ensure_active_slot(slot)?;
    if observations.len() > usize::from(config.max_observers) {
        return Err(OracleAggregationError::TooManyObservations {
            provided: observations.len(),
            max: config.max_observers,
        });
    }
    let provider_set: BTreeSet<_> = config.providers.iter().cloned().collect();
    let mut seen = BTreeSet::new();
    let mut values = Vec::new();
    let mut errors = Vec::new();
    for obs in observations {
        config.validate_observation_meta(&obs.body)?;
        if obs.body.slot != slot {
            return Err(OracleAggregationError::SlotMismatch {
                expected: slot,
                provided: obs.body.slot,
            });
        }
        if obs.body.request_hash != request_hash {
            return Err(OracleAggregationError::RequestHashMismatch {
                expected: request_hash,
                provided: obs.body.request_hash,
            });
        }
        if !provider_set.contains(&obs.body.provider_id) {
            return Err(OracleAggregationError::UnknownProvider {
                oracle_id: obs.body.provider_id.clone(),
            });
        }
        if !seen.insert(obs.body.provider_id.clone()) {
            return Err(OracleAggregationError::DuplicateObservation {
                oracle_id: obs.body.provider_id.clone(),
            });
        }
        match obs.body.outcome {
            ObservationOutcome::Value(value) => {
                let len = value.encode().len();
                if len > usize::from(config.max_value_len) {
                    return Err(OracleAggregationError::ValueTooLong {
                        len,
                        max: config.max_value_len,
                    });
                }
                values.push((obs.body.provider_id.clone(), value, obs.body.hash()));
            }
            ObservationOutcome::Error(code) => errors.push(code),
        }
    }
    let observation_count = values.len().saturating_add(errors.len());
    if observation_count > 0
        && u128::from(errors.len() as u64) * 10_000
            > u128::from(observation_count as u64) * u128::from(config.max_error_rate_bps)
    {
        return Err(OracleAggregationError::ErrorRateExceeded {
            errors: errors.len(),
            observations: observation_count,
            max_error_rate_bps: config.max_error_rate_bps,
        });
    }
    if values.len() < usize::from(config.min_signers) {
        if let Some(code) = errors.first().copied()
            && errors.len() >= usize::from(config.min_signers)
            && errors.iter().all(|candidate| *candidate == code)
        {
            let empty_report = ReportBody {
                feed_id: config.feed_id.clone(),
                feed_config_version: config.feed_config_version,
                slot,
                request_hash,
                entries: Vec::new(),
                submitter,
            };
            return Ok(AggregationOutput {
                report: empty_report,
                outcome: FeedEventOutcome::Error(FeedError { code }),
            });
        }
        let provided = values.len().max(errors.len());
        return Err(OracleAggregationError::InsufficientQuorum {
            required: config.min_signers,
            provided,
        });
    }
    let expected_scale = values[0].1.scale;
    let mut numeric: Vec<(OracleId, i128, HashOf<ObservationBody>)> = Vec::new();
    for (oracle_id, value, observation_hash) in &values {
        if value.scale != expected_scale {
            return Err(OracleAggregationError::MismatchedScale {
                expected: expected_scale,
                provided: value.scale,
            });
        }
        numeric.push((oracle_id.clone(), value.mantissa, *observation_hash));
    }
    let mut sorted_mantissas: Vec<i128> = numeric.iter().map(|(_, value, _)| *value).collect();
    sorted_mantissas.sort_unstable();
    let median_value = median(&sorted_mantissas);
    let inlier_mask: Vec<bool> = match config.outlier_policy {
        OutlierPolicy::Mad(k_times_1e2) => {
            let mut deviations: Vec<i128> = sorted_mantissas
                .iter()
                .map(|value| abs_i128(*value - median_value))
                .collect();
            deviations.sort_unstable();
            let mad = median(&deviations);
            let threshold = mad.saturating_mul(i128::from(k_times_1e2)) / 100;
            numeric
                .iter()
                .map(|(_, value, _)| abs_i128(*value - median_value) > threshold)
                .map(|is_outlier| !is_outlier)
                .collect()
        }
        OutlierPolicy::Absolute(policy) => numeric
            .iter()
            .map(|(_, value, _)| abs_i128(*value - median_value) <= policy.max_delta)
            .collect(),
    };
    let mut entries: Vec<ReportEntry> = numeric
        .iter()
        .zip(inlier_mask.iter())
        .map(
            |((oracle_id, mantissa, observation_hash), inlier)| ReportEntry {
                oracle_id: oracle_id.clone(),
                observation_hash: *observation_hash,
                value: ObservationValue::new(*mantissa, expected_scale),
                outlier: !inlier,
            },
        )
        .collect();
    let mut inlier_values: Vec<i128> = numeric
        .iter()
        .zip(inlier_mask.iter())
        .filter_map(|((_, mantissa, _), inlier)| inlier.then_some(*mantissa))
        .collect();
    if inlier_values.len() < usize::from(config.min_signers) {
        return Err(OracleAggregationError::InsufficientQuorum {
            required: config.min_signers,
            provided: inlier_values.len(),
        });
    }
    inlier_values.sort_unstable();
    let aggregated_mantissa = match config.aggregation {
        AggregationRule::MedianMad(_) => median(&inlier_values),
        AggregationRule::Percentile(percentile_bps) => percentile(&inlier_values, percentile_bps),
    };
    entries.sort_by(|left, right| left.oracle_id.cmp(&right.oracle_id));
    let report = ReportBody {
        feed_id: config.feed_id.clone(),
        feed_config_version: config.feed_config_version,
        slot,
        request_hash,
        entries,
        submitter,
    };
    validate_report_caps(config, &report)?;
    Ok(AggregationOutput {
        report: report.clone(),
        outcome: FeedEventOutcome::Success(FeedSuccess {
            value: ObservationValue::new(aggregated_mantissa, expected_scale),
            entries: report.entries,
        }),
    })
}
/// Validate that a report respects the feed configuration caps.
///
/// # Errors
/// Returns [`OracleModelError`] when entry counts exceed caps, entries are duplicated, or namespaces mismatch.
pub fn validate_report_caps(
    config: &FeedConfig,
    report: &ReportBody,
) -> Result<(), OracleModelError> {
    if report.entries.len() > usize::from(config.max_observers) {
        return Err(OracleModelError::TooManyEntries {
            provided: report.entries.len(),
            max: config.max_observers,
        });
    }
    let mut seen = BTreeSet::new();
    for entry in &report.entries {
        if !seen.insert(&entry.oracle_id) {
            return Err(OracleModelError::DuplicateOracle {
                oracle_id: entry.oracle_id.clone(),
            });
        }
    }
    Ok(())
}
/// Validation errors for oracle model helpers.
#[derive(thiserror::Error, Debug, PartialEq, Eq)]
pub enum OracleModelError {
    /// Report contained more entries than the feed permits.
    #[error("too many report entries: provided {provided}, max {max}")]
    TooManyEntries {
        /// Number of entries observed.
        provided: usize,
        /// Maximum allowed entries.
        max: u16,
    },
    /// Duplicate oracle identifier detected in a report.
    #[error("duplicate oracle entry for {oracle_id}")]
    DuplicateOracle {
        /// Duplicate oracle identifier.
        oracle_id: OracleId,
    },
    /// Slot is inactive for the given cadence.
    #[error("slot {slot} is not active for cadence {cadence}")]
    InactiveSlot {
        /// Slot index that was rejected.
        slot: FeedSlot,
        /// Cadence (slots) required for activation.
        cadence: u64,
    },
    /// Feed identifier did not match the expected configuration.
    #[error("feed mismatch: expected {expected:?}, got {provided:?}")]
    FeedMismatch {
        /// Expected feed identifier.
        expected: FeedId,
        /// Provided feed identifier.
        provided: FeedId,
    },
    /// Feed configuration version mismatch.
    #[error("feed config version mismatch: expected {expected:?}, got {provided:?}")]
    FeedVersionMismatch {
        /// Expected version.
        expected: FeedConfigVersion,
        /// Provided version.
        provided: FeedConfigVersion,
    },
    /// Observation referenced a different connector id/version from the feed.
    #[error(
        "connector mismatch: expected {expected_id}@{expected_version}, got {provided_id}@{provided_version}"
    )]
    ConnectorMismatch {
        /// Expected connector identifier.
        expected_id: String,
        /// Expected connector version.
        expected_version: u32,
        /// Provided connector identifier.
        provided_id: String,
        /// Provided connector version.
        provided_version: u32,
    },
    /// Sensitive headers must be redacted (hashed) before being stored.
    #[error("header `{header}` must be hashed before sending")]
    UnredactedSensitiveHeader {
        /// Header name that was rejected.
        header: String,
    },
}
/// Reference oracle kits used by SDK/CLI examples and fixtures.
pub mod kits {
    use super::*;
    use norito::json;
    /// Bundled reference assets for an oracle feed.
    #[derive(
        Clone, Debug, PartialEq, Eq, crate :: DeriveJsonSerialize, crate :: DeriveJsonDeserialize,
    )]
    pub struct OracleKit {
        /// Canonical feed configuration.
        pub feed_config: FeedConfig,
        /// Canonical connector request.
        pub connector_request: ConnectorRequest,
        /// Sample observations used to seed reports/events.
        pub observations: Vec<Observation>,
        /// Sample report produced from the observations.
        pub report: Report,
        /// Sample feed event outcome.
        pub feed_event: FeedEvent,
    }
    /// Canonical XOR/USD price feed kit (Median + MAD).
    #[must_use]
    pub fn price_xor_usd() -> OracleKit {
        let feed_config = price_feed_config();
        let connector_request = price_connector_request();
        let observations = price_observations();
        let report = price_report();
        let feed_event = price_feed_event();
        OracleKit {
            feed_config,
            connector_request,
            observations,
            report,
            feed_event,
        }
    }
    /// Canonical twitter follow binding feed kit (`twitter_user_id` → UAID).
    #[must_use]
    pub fn twitter_follow_binding() -> OracleKit {
        let feed_config = social_feed_config();
        let connector_request = social_connector_request();
        let observations = social_observations();
        let report = social_report();
        let feed_event = social_feed_event();
        OracleKit {
            feed_config,
            connector_request,
            observations,
            report,
            feed_event,
        }
    }
    /// Hash used to derive the reference social UAID.
    pub const SOCIAL_UAID_HASH_HEX: &str =
        "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
    fn price_feed_config() -> FeedConfig {
        json::from_str(include_str!(
            "../../../../fixtures/oracle/feed_config_price_xor_usd.json"
        ))
        .expect("price feed config fixture")
    }
    fn social_feed_config() -> FeedConfig {
        json::from_str(include_str!(
            "../../../../fixtures/oracle/feed_config_social_follow.json"
        ))
        .expect("social feed config fixture")
    }
    fn price_connector_request() -> ConnectorRequest {
        json::from_str(include_str!(
            "../../../../fixtures/oracle/connector_request_price_xor_usd.json"
        ))
        .expect("price connector request fixture")
    }
    fn social_connector_request() -> ConnectorRequest {
        json::from_str(include_str!(
            "../../../../fixtures/oracle/connector_request_social_follow.json"
        ))
        .expect("social connector request fixture")
    }
    fn price_observation() -> Observation {
        json::from_str(include_str!(
            "../../../../fixtures/oracle/observation_price_xor_usd.json"
        ))
        .expect("price observation fixture")
    }
    fn social_observation() -> Observation {
        json::from_str(include_str!(
            "../../../../fixtures/oracle/observation_social_follow.json"
        ))
        .expect("social observation fixture")
    }
    fn price_observations() -> Vec<Observation> {
        vec![price_observation()]
    }
    fn social_observations() -> Vec<Observation> {
        vec![social_observation()]
    }
    fn price_report() -> Report {
        json::from_str(include_str!(
            "../../../../fixtures/oracle/report_price_xor_usd.json"
        ))
        .expect("price report fixture")
    }
    fn social_report() -> Report {
        json::from_str(include_str!(
            "../../../../fixtures/oracle/report_social_follow.json"
        ))
        .expect("social report fixture")
    }
    fn price_feed_event() -> FeedEvent {
        json::from_str(include_str!(
            "../../../../fixtures/oracle/feed_event_price_xor_usd.json"
        ))
        .expect("price feed event fixture")
    }
    fn social_feed_event() -> FeedEvent {
        json::from_str(include_str!(
            "../../../../fixtures/oracle/feed_event_social_follow.json"
        ))
        .expect("social feed event fixture")
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, KeyPair, Signature};
    use iroha_model_base::domain::DomainId;
    use norito::json;
    use std::str::FromStr;
    fn feed_id(name: &str) -> FeedId {
        FeedId(Name::from_str(name).expect("feed name"))
    }
    fn oracle_keypair(name: &str, domain: &str) -> KeyPair {
        let _domain_id = DomainId::try_new(domain, "universal").expect("domain id");
        let seed = format!("{name}:{domain}");
        KeyPair::try_from_seed(seed.into_bytes(), Algorithm::Ed25519)
            .expect("derive checked oracle fixture keypair")
    }
    fn oracle(name: &str, domain: &str) -> OracleId {
        AccountId::new(oracle_keypair(name, domain).public_key().clone())
    }
    fn observation_value(mantissa: i128, scale: u32) -> ObservationValue {
        ObservationValue::new(mantissa, scale)
    }
    fn sample_social_uaid() -> UniversalAccountId {
        let uaid_hash = Hash::from_str(kits::SOCIAL_UAID_HASH_HEX).expect("uaid hash");
        UniversalAccountId::from_hash(uaid_hash)
    }
    fn observation_with_value(provider: &OracleId, mantissa: i128, scale: u32) -> Observation {
        let mut obs = sample_observation();
        obs.body.provider_id = provider.clone();
        obs.body.outcome = ObservationOutcome::Value(observation_value(mantissa, scale));
        obs
    }
    fn observation_with_error(provider: &OracleId, code: ObservationErrorCode) -> Observation {
        let mut obs = sample_observation();
        obs.body.provider_id = provider.clone();
        obs.body.outcome = ObservationOutcome::Error(code);
        obs
    }

    fn pretty_json<T: json::JsonSerialize>(value: &T) -> String {
        let value = json::to_value(value).expect("serialize to JSON value");
        json::to_string_pretty(&value).expect("render JSON")
    }
    fn sample_connector_request() -> ConnectorRequest {
        kits::price_xor_usd().connector_request
    }
    fn sample_social_connector_request() -> ConnectorRequest {
        kits::twitter_follow_binding().connector_request
    }
    fn sample_providers() -> Vec<OracleId> {
        kits::price_xor_usd().feed_config.providers.clone()
    }
    fn sample_request_hash() -> Hash {
        sample_connector_request().request_hash()
    }
    fn sample_social_request_hash() -> Hash {
        sample_social_connector_request().request_hash()
    }
    fn sample_feed_config() -> FeedConfig {
        kits::price_xor_usd().feed_config
    }
    fn sample_social_feed_config() -> FeedConfig {
        kits::twitter_follow_binding().feed_config
    }
    fn sample_observation() -> Observation {
        kits::price_xor_usd()
            .observations
            .first()
            .expect("at least one observation")
            .clone()
    }
    fn sample_social_observation() -> Observation {
        kits::twitter_follow_binding()
            .observations
            .first()
            .expect("at least one observation")
            .clone()
    }
    fn sample_report() -> Report {
        kits::price_xor_usd().report
    }
    fn sample_social_report() -> Report {
        kits::twitter_follow_binding().report
    }
    fn sample_feed_event() -> FeedEvent {
        kits::price_xor_usd().feed_event
    }
    fn sample_social_feed_event() -> FeedEvent {
        kits::twitter_follow_binding().feed_event
    }
    #[test]
    fn committee_draw_is_deterministic_and_stable() {
        let feed_id = feed_id("price_xor_usd");
        let providers = vec![
            oracle("alice", "validators"),
            oracle("bob", "validators"),
            oracle("charlie", "validators"),
            oracle("diana", "validators"),
        ];
        let validator_root = Hash::new(b"validator-set-root");
        let draw_one = derive_committee(
            &feed_id,
            FeedConfigVersion(1),
            7,
            &validator_root,
            &providers,
            NonZeroUsize::new(3).unwrap(),
        );
        // Shuffling providers should not affect membership ordering.
        let mut reversed = providers.clone();
        reversed.reverse();
        let draw_two = derive_committee(
            &feed_id,
            FeedConfigVersion(1),
            7,
            &validator_root,
            &reversed,
            NonZeroUsize::new(3).unwrap(),
        );
        assert_eq!(draw_one.seed, draw_two.seed);
        assert_eq!(draw_one.members, draw_two.members);
        assert_eq!(draw_one.members.len(), 3);
    }
    #[test]
    fn leader_changes_per_slot() {
        let feed_id = feed_id("price_xor_usd");
        let providers = vec![
            oracle("alice", "validators"),
            oracle("bob", "validators"),
            oracle("charlie", "validators"),
        ];
        let validator_root = Hash::new(b"validator-set-root");
        let draw = derive_committee(
            &feed_id,
            FeedConfigVersion(2),
            9,
            &validator_root,
            &providers,
            NonZeroUsize::new(3).unwrap(),
        );
        let leader_slot_10 = draw.leader_for_slot(10).expect("leader");
        let leader_slot_11 = draw.leader_for_slot(11).expect("leader");
        // Leaders should be deterministic but not constant across slots.
        assert_ne!(leader_slot_10, leader_slot_11);
        assert!(providers.contains(&leader_slot_10));
        assert!(providers.contains(&leader_slot_11));
    }
    #[test]
    fn replay_guard_detects_duplicates_and_expires() {
        let mut guard = ReplayProtection::new(NonZeroU64::new(3).unwrap());
        let key = ReplayKey::new(
            feed_id("price_xor_usd"),
            FeedConfigVersion(1),
            10,
            Hash::new(b"request"),
        );
        assert_eq!(ReplayStatus::Fresh, guard.record(key.clone(), 10));
        assert_eq!(ReplayStatus::Duplicate, guard.record(key.clone(), 11));
        // Once outside the replay window, stale keys are rejected.
        assert_eq!(ReplayStatus::Expired, guard.record(key, 15));
    }
    #[test]
    fn report_caps_enforce_entry_limits_and_duplicates() {
        let config = FeedConfig {
            feed_id: feed_id("price_xor_usd"),
            feed_config_version: FeedConfigVersion(1),
            providers: vec![oracle("alice", "validators"), oracle("bob", "validators")],
            connector_id: "conn".to_string(),
            connector_version: 1,
            cadence_slots: NonZeroU64::new(5).unwrap(),
            aggregation: AggregationRule::default(),
            outlier_policy: OutlierPolicy::default(),
            min_signers: 1,
            committee_size: 2,
            risk_class: RiskClass::Low,
            max_observers: 2,
            max_value_len: 64,
            max_error_rate_bps: 250,
            dispute_window_slots: NonZeroU64::new(10).unwrap(),
            replay_window_slots: NonZeroU64::new(4).unwrap(),
        };
        let observation_hash = ObservationBody {
            feed_id: config.feed_id.clone(),
            feed_config_version: config.feed_config_version,
            slot: 10,
            provider_id: oracle("alice", "validators"),
            connector_id: "conn".to_string(),
            connector_version: 1,
            request_hash: Hash::new(b"req"),
            outcome: ObservationOutcome::Value(observation_value(100, 2)),
            timestamp_ms: None,
        }
        .hash();
        let ok_report = ReportBody {
            feed_id: config.feed_id.clone(),
            feed_config_version: config.feed_config_version,
            slot: 10,
            request_hash: Hash::new(b"req"),
            entries: vec![ReportEntry {
                oracle_id: oracle("alice", "validators"),
                observation_hash,
                value: observation_value(100, 2),
                outlier: false,
            }],
            submitter: oracle("alice", "validators"),
        };
        assert_eq!(Ok(()), validate_report_caps(&config, &ok_report));
        let too_many_entries = ReportBody {
            entries: vec![
                ok_report.entries[0].clone(),
                ReportEntry {
                    oracle_id: oracle("bob", "validators"),
                    observation_hash,
                    value: observation_value(101, 2),
                    outlier: false,
                },
                ReportEntry {
                    oracle_id: oracle("charlie", "validators"),
                    observation_hash,
                    value: observation_value(102, 2),
                    outlier: false,
                },
            ],
            ..ok_report.clone()
        };
        assert!(matches!(
            validate_report_caps(&config, &too_many_entries),
            Err(OracleModelError::TooManyEntries { .. })
        ));
        let duplicate = ReportBody {
            entries: vec![
                ok_report.entries[0].clone(),
                ReportEntry {
                    oracle_id: ok_report.entries[0].oracle_id.clone(),
                    observation_hash,
                    value: observation_value(101, 2),
                    outlier: false,
                },
            ],
            ..ok_report
        };
        assert!(matches!(
            validate_report_caps(&config, &duplicate),
            Err(OracleModelError::DuplicateOracle { .. })
        ));
    }
    #[test]
    fn observation_fixture_decodes() {
        let expected = sample_observation();
        let observation: Observation = json::from_str(include_str!(
            "../../../../fixtures/oracle/observation_price_xor_usd.json"
        ))
        .expect("decode observation");
        assert_eq!(expected, observation);
    }
    #[test]
    fn report_fixture_decodes_and_validates() {
        let expected = sample_report();
        let report: Report = json::from_str(include_str!(
            "../../../../fixtures/oracle/report_price_xor_usd.json"
        ))
        .expect("decode report");
        let feed = sample_feed_config();
        assert_eq!(expected, report);
        assert_eq!(Ok(()), validate_report_caps(&feed, &report.body));
    }
    #[test]
    fn feed_event_fixture_decodes() {
        let expected = sample_feed_event();
        let event: FeedEvent = json::from_str(include_str!(
            "../../../../fixtures/oracle/feed_event_price_xor_usd.json"
        ))
        .expect("decode feed event");
        assert_eq!(expected, event);
    }
    #[test]
    fn feed_config_activity_matches_cadence() {
        let config = FeedConfig {
            feed_id: feed_id("cadenced"),
            feed_config_version: FeedConfigVersion(1),
            providers: vec![oracle("alice", "validators")],
            connector_id: "conn".to_string(),
            connector_version: 1,
            cadence_slots: NonZeroU64::new(5).unwrap(),
            aggregation: AggregationRule::default(),
            outlier_policy: OutlierPolicy::default(),
            min_signers: 1,
            committee_size: 1,
            risk_class: RiskClass::Medium,
            max_observers: 1,
            max_value_len: 64,
            max_error_rate_bps: 0,
            dispute_window_slots: NonZeroU64::new(5).unwrap(),
            replay_window_slots: NonZeroU64::new(5).unwrap(),
        };
        assert!(config.is_active_slot(10));
        assert!(!config.is_active_slot(12));
    }
    #[test]
    fn gossip_and_replay_keys_match_helpers() {
        let request_hash = Hash::new(b"request");
        let signature = Signature::from_hex("00").expect("signature hex");
        let observation = Observation::new(
            ObservationBody {
                feed_id: feed_id("fx_xor_usd"),
                feed_config_version: FeedConfigVersion(3),
                slot: 12,
                provider_id: oracle("alice", "validators"),
                connector_id: "conn".to_string(),
                connector_version: 2,
                request_hash,
                outcome: ObservationOutcome::Value(observation_value(10, 2)),
                timestamp_ms: Some(42),
            },
            SignatureOf::from_signature(signature.clone()),
            oracle_keypair("alice", "validators").public_key().clone(),
        );
        let report = Report {
            body: ReportBody {
                feed_id: observation.body.feed_id.clone(),
                feed_config_version: observation.body.feed_config_version,
                slot: observation.body.slot,
                request_hash,
                entries: vec![],
                submitter: oracle("bob", "validators"),
            },
            signature: SignatureOf::from_signature(signature),
        };
        let expected_gossip =
            GossipKey::new(observation.body.feed_id.clone(), FeedConfigVersion(3), 12);
        let expected_replay = ReplayKey::new(
            observation.body.feed_id.clone(),
            FeedConfigVersion(3),
            12,
            request_hash,
        );
        assert_eq!(expected_gossip, observation.gossip_key());
        assert_eq!(expected_gossip, report.gossip_key());
        assert_eq!(expected_replay, observation.replay_key());
        assert_eq!(expected_replay, report.replay_key());
        let mut guard = ReplayProtection::new(NonZeroU64::new(4).unwrap());
        assert_eq!(
            ReplayStatus::Fresh,
            guard.record(report.replay_key(), observation.body.slot)
        );
        assert_eq!(
            ReplayStatus::Duplicate,
            guard.record(report.replay_key(), observation.body.slot + 1)
        );
    }
    #[test]
    fn connector_request_fixture_round_trip() {
        let expected = sample_connector_request();
        let request: ConnectorRequest = json::from_str(include_str!(
            "../../../../fixtures/oracle/connector_request_price_xor_usd.json"
        ))
        .expect("decode connector request");
        assert_eq!(expected, request);
        let hash_literal: HashOf<ConnectorRequest> =
            json::from_value(json::to_value(&request.hash()).expect("hash json"))
                .expect("hash literal parses");
        assert_eq!(hash_literal, request.hash());
    }
    #[test]
    #[ignore = "fixture printer for manual inspection"]
    fn print_connector_request_fixture() {
        let request = sample_connector_request();
        let json_value = json::to_value(&request).expect("serialize request");
        let json_string = json::to_string_pretty(&json_value).expect("stringify request");
        println!("{json_string}");
        println!("request_hash_hex={}", request.request_hash());
        let hash_literal = json::to_string(&json::to_value(&request.hash()).expect("hash value"))
            .expect("stringify hash");
        println!("request_hash_literal={hash_literal}");
        let observation_json =
            json::to_string_pretty(&json::to_value(&sample_observation()).expect("obs json"))
                .expect("stringify observation");
        println!("observation_json={observation_json}");
        let report_json =
            json::to_string_pretty(&json::to_value(&sample_report()).expect("report json"))
                .expect("stringify report");
        println!("report_json={report_json}");
        let event_json =
            json::to_string_pretty(&json::to_value(&sample_feed_event()).expect("event json"))
                .expect("stringify event");
        println!("event_json={event_json}");
    }
    #[test]
    fn connector_request_hash_is_stable() {
        let request = sample_connector_request();
        let hash = request.hash();
        assert_eq!(
            hash.to_string(),
            "171c9f2615c9c396a6d61f6b12a87798d44eeb324bd836f10dde6363150a3077",
            "update the connector request fixture if this hash intentionally changes"
        );
    }
    #[test]
    fn feed_config_meta_validation_detects_mismatches() {
        let config = sample_feed_config();
        let mut observation = sample_observation().body;
        // Slot not aligned with cadence.
        observation.slot = 11;
        assert!(matches!(
            config.validate_observation_meta(&observation),
            Err(OracleModelError::InactiveSlot { .. })
        ));
        // Connector mismatch.
        observation.slot = 10;
        observation.connector_id = "other".to_string();
        assert!(matches!(
            config.validate_observation_meta(&observation),
            Err(OracleModelError::ConnectorMismatch { .. })
        ));
        // Feed mismatch.
        observation.connector_id = config.connector_id.clone();
        observation.feed_id = feed_id("other");
        assert!(matches!(
            config.validate_observation_meta(&observation),
            Err(OracleModelError::FeedMismatch { .. })
        ));
        // Version mismatch.
        observation.feed_id = config.feed_id.clone();
        observation.feed_config_version = FeedConfigVersion(99);
        assert!(matches!(
            config.validate_observation_meta(&observation),
            Err(OracleModelError::FeedVersionMismatch { .. })
        ));
        // Happy path.
        observation.feed_config_version = config.feed_config_version;
        observation.connector_id = config.connector_id.clone();
        assert_eq!(Ok(()), config.validate_observation_meta(&observation));
    }
    #[test]
    fn observation_error_codes_classify() {
        assert_eq!(
            ObservationErrorClass::Honest,
            ObservationErrorCode::ResourceUnavailable.classification()
        );
        assert_eq!(
            ObservationErrorClass::Misconfigured,
            ObservationErrorCode::AuthFailed.classification()
        );
        assert_eq!(
            ObservationErrorClass::Missing,
            ObservationErrorCode::Missing.classification()
        );
        assert_eq!(
            ObservationErrorClass::Honest,
            ObservationErrorCode::Other(7).classification()
        );
    }
    #[test]
    fn committee_fetch_plan_respects_membership_and_backoff() {
        let feed_id = feed_id("price_xor_usd");
        let validator_root = Hash::new(b"validator-set-root");
        let providers = vec![
            oracle("alice", "validators"),
            oracle("bob", "validators"),
            oracle("charlie", "validators"),
        ];
        let committee = derive_committee(
            &feed_id,
            FeedConfigVersion(1),
            4,
            &validator_root,
            &providers,
            NonZeroUsize::new(2).unwrap(),
        );
        let request_hash = sample_request_hash();
        let policy = FetchDiscipline {
            max_attempts: NonZeroUsize::new(3).unwrap(),
            base_backoff_slots: NonZeroU64::new(2).unwrap(),
            jitter_max_slots: 1,
        };
        // Member plan has deterministic attempts.
        let member = committee.members.first().expect("committee member");
        let member_plan = plan_committee_fetches(&committee, member, 10, policy, &request_hash);
        assert!(member_plan.is_allowed());
        // The jitter seed includes the committee member’s encoded AccountId.
        assert_eq!(vec![10, 12, 15], member_plan.attempts);
        // Non-member gets a denied plan.
        let dave = oracle("dave", "validators");
        let dave_plan = plan_committee_fetches(&committee, &dave, 10, policy, &request_hash);
        assert!(!dave_plan.is_allowed());
        assert!(dave_plan.attempts.is_empty());
    }
    #[test]
    fn aggregation_produces_success_and_outlier_flags() {
        let config = sample_feed_config();
        let request_hash = sample_request_hash();
        let providers = sample_providers();
        let observations = vec![
            observation_with_value(&providers[0], 1_002_500, 5),
            observation_with_value(&providers[1], 1_001_500, 5),
        ];
        let output = aggregate_observations(
            &config,
            10,
            request_hash,
            providers[1].clone(),
            &observations,
        )
        .expect("aggregation succeeds");
        assert_eq!(config.feed_id, output.report.feed_id);
        assert_eq!(
            FeedEventOutcome::Success(FeedSuccess {
                value: observation_value(1_002_000, 5),
                entries: output.report.entries.clone(),
            }),
            output.outcome
        );
        assert!(output.report.entries.iter().all(|entry| !entry.outlier));
        let event = output.clone().into_feed_event();
        assert_eq!(event.feed_id, config.feed_id);
        assert_eq!(event.slot, 10);
        assert!(matches!(event.outcome, FeedEventOutcome::Success(_)));
    }
    #[test]
    fn aggregation_marks_outliers_and_rejects_when_all_filtered() {
        let mut config = sample_feed_config();
        config.outlier_policy = OutlierPolicy::Mad(350);
        let carol = oracle("carol", "validators");
        config.providers.push(carol.clone());
        let request_hash = sample_request_hash();
        let providers = sample_providers();
        let observations = vec![
            observation_with_value(&providers[0], 1_000_000, 5),
            observation_with_value(&providers[1], 1_000_100, 5),
            observation_with_value(&carol, 1_200_000, 5),
        ];
        let output = aggregate_observations(
            &config,
            10,
            request_hash,
            providers[0].clone(),
            &observations,
        )
        .expect("aggregation succeeds");
        assert!(output.report.entries.iter().any(|entry| entry.outlier));
        let mut strict = config.clone();
        strict.outlier_policy = OutlierPolicy::Absolute(AbsoluteOutlier { max_delta: 0 });
        let all_outliers = aggregate_observations(
            &strict,
            10,
            request_hash,
            providers[0].clone(),
            &[
                observation_with_value(&providers[0], 2_000_000, 5),
                observation_with_value(&providers[1], 2_100_000, 5),
            ],
        );
        assert!(matches!(
            all_outliers,
            Err(OracleAggregationError::InsufficientQuorum { .. })
        ));
    }
    #[test]
    fn aggregation_handles_errors_and_missing() {
        let mut config = sample_feed_config();
        config.max_error_rate_bps = 10_000;
        let request_hash = sample_request_hash();
        let providers = sample_providers();
        let errors_only = aggregate_observations(
            &config,
            10,
            request_hash,
            providers[0].clone(),
            &[
                observation_with_error(&providers[0], ObservationErrorCode::Timeout),
                observation_with_error(&providers[1], ObservationErrorCode::Timeout),
            ],
        )
        .expect("errors aggregate");
        assert_eq!(
            FeedEventOutcome::Error(FeedError {
                code: ObservationErrorCode::Timeout
            }),
            errors_only.outcome
        );
        assert!(errors_only.report.entries.is_empty());
        let missing = aggregate_observations(&config, 10, request_hash, providers[0].clone(), &[])
            .expect_err("empty observations cannot satisfy quorum");
        assert!(matches!(
            missing,
            OracleAggregationError::InsufficientQuorum { .. }
        ));
    }
    #[test]
    fn social_follow_feed_requires_matching_hashed_values() {
        let strict_config = sample_social_feed_config();
        let mut tolerant_config = strict_config.clone();
        tolerant_config.outlier_policy = OutlierPolicy::Absolute(AbsoluteOutlier {
            max_delta: i128::MAX,
        });
        let uaid_value = ObservationValue::from_uaid(&sample_social_uaid());
        let mut first = sample_social_observation();
        first.body.outcome = ObservationOutcome::Value(uaid_value);
        first.body.request_hash = sample_social_request_hash();
        let mut second = first.clone();
        second.body.provider_id = strict_config
            .providers
            .get(1)
            .cloned()
            .expect("config must list a second provider");
        second.body.timestamp_ms = Some(1_700_000_111_001);
        let output = aggregate_observations(
            &tolerant_config,
            15,
            sample_social_request_hash(),
            second.body.provider_id.clone(),
            &[first.clone(), second.clone()],
        )
        .expect("matching UAID hashes aggregate");
        assert_eq!(
            FeedEventOutcome::Success(FeedSuccess {
                value: ObservationValue::from_uaid(&sample_social_uaid()),
                entries: output.report.entries.clone(),
            }),
            output.outcome
        );
        assert!(output.report.entries.iter().all(|entry| !entry.outlier));
        let submitter = second.body.provider_id.clone();
        let mut mismatched = second;
        let alt_uaid = UniversalAccountId::from_hash(Hash::new(b"other-uaid"));
        mismatched.body.outcome = ObservationOutcome::Value(ObservationValue::from_uaid(&alt_uaid));
        let err = aggregate_observations(
            &strict_config,
            15,
            sample_social_request_hash(),
            submitter,
            &[first, mismatched],
        )
        .expect_err("mixed UAID hashes should be rejected");
        assert!(matches!(
            err,
            OracleAggregationError::InsufficientQuorum { .. }
        ));
    }
    #[test]
    fn aggregation_rejects_mismatched_request_hash_and_scale() {
        let config = sample_feed_config();
        let mut observation = sample_observation();
        observation.body.request_hash = Hash::new(b"other");
        let err = aggregate_observations(
            &config,
            10,
            sample_request_hash(),
            observation.body.provider_id.clone(),
            &[observation.clone()],
        )
        .expect_err("hash mismatch");
        assert!(matches!(
            err,
            OracleAggregationError::RequestHashMismatch { .. }
        ));
        observation.body.request_hash = sample_request_hash();
        observation.body.outcome = ObservationOutcome::Value(ObservationValue::new(1_000, 4));
        let second_provider = config
            .providers
            .get(1)
            .cloned()
            .expect("fixture provides at least two providers");
        let second = observation_with_value(&second_provider, 1_000, 5);
        let err = aggregate_observations(
            &config,
            10,
            sample_request_hash(),
            observation.body.provider_id.clone(),
            &[observation, second],
        )
        .expect_err("scale mismatch");
        assert!(matches!(
            err,
            OracleAggregationError::MismatchedScale { .. }
        ));
    }
    #[test]
    fn aggregation_rejects_value_length_overflow() {
        let mut config = sample_feed_config();
        config.max_value_len = 4;
        let provider = sample_providers()[0].clone();
        let observation = observation_with_value(&provider, i128::MAX, 5);
        let err =
            aggregate_observations(&config, 10, sample_request_hash(), provider, &[observation])
                .expect_err("value too long");
        assert!(matches!(err, OracleAggregationError::ValueTooLong { .. }));
    }
    #[test]
    fn provider_stats_reputation_score_is_deterministic_and_clamped() {
        let empty = OracleProviderStats::default();
        assert_eq!(0, empty.total_outcomes());
        assert_eq!(10_000, empty.reputation_score_bps());
        assert_eq!(10_000, empty.adjusted_reputation_score_bps(1));
        let stats = OracleProviderStats {
            inliers: 7,
            outliers: 1,
            errors: 1,
            no_shows: 1,
            rewards: u64::MAX,
            slashes: u64::MAX,
        };
        assert_eq!(10, stats.total_outcomes());
        assert_eq!(7_000, stats.reputation_score_bps());
        assert_eq!(9_500, stats.adjusted_reputation_score_bps(2_500));
        assert_eq!(0, stats.adjusted_reputation_score_bps(-8_000));
        let adversarial = OracleProviderStats {
            inliers: u64::MAX,
            outliers: u64::MAX,
            errors: u64::MAX,
            no_shows: u64::MAX,
            rewards: 0,
            slashes: 0,
        };
        assert_eq!(u64::MAX, adversarial.total_outcomes());
        assert_eq!(2_500, adversarial.reputation_score_bps());
        assert_eq!(10_000, adversarial.adjusted_reputation_score_bps(10_000));
        assert_eq!(0, adversarial.adjusted_reputation_score_bps(-10_000));
    }
    #[test]
    fn connector_request_rejects_unredacted_sensitive_headers() {
        let mut request = sample_connector_request();
        request.headers.insert(
            "Authorization".to_string(),
            RedactedHeaderValue::Plain("Bearer abc".to_string()),
        );
        assert!(matches!(
            request.validate_redaction(),
            Err(OracleModelError::UnredactedSensitiveHeader { .. })
        ));
        request.headers.insert(
            "Authorization".to_string(),
            RedactedHeaderValue::Hashed(Hash::new(b"Bearer abc")),
        );
        assert_eq!(Ok(()), request.validate_redaction());
    }
    #[test]
    fn keyed_hash_verifies_payloads() {
        let keyed = KeyedHash::new("pepper-1", b"pepper", b"twitter_user_123");
        assert!(keyed.verify(b"pepper", b"twitter_user_123"));
        assert!(!keyed.verify(b"pepper", b"other"));
        assert!(!keyed.verify(b"wrong-pepper", b"twitter_user_123"));
    }
    #[test]
    fn hashed_identifiers_map_to_stable_values() {
        let uaid_value = ObservationValue::from_uaid(&sample_social_uaid());
        assert_eq!(uaid_value.scale, 0);
        assert_eq!(
            uaid_value.mantissa,
            170_052_220_750_163_104_028_821_061_988_450_963_712_i128
        );
        let keyed = KeyedHash::new("pepper-1", b"pepper", b"twitter_user_123");
        let keyed_value = ObservationValue::from_keyed_hash(&keyed);
        assert_eq!(keyed_value.scale, 0);
        assert!(keyed_value.mantissa >= 0);
    }
    #[test]
    #[allow(clippy::too_many_lines)]
    fn oracle_fixtures_round_trip() {
        let expected_feed_config = sample_feed_config();
        let expected_social_feed_config = sample_social_feed_config();
        let expected_connector_request = sample_connector_request();
        let expected_social_connector_request = sample_social_connector_request();
        let expected_observation = sample_observation();
        let expected_social_observation = sample_social_observation();
        let expected_report = sample_report();
        let expected_social_report = sample_social_report();
        let expected_event = sample_feed_event();
        let expected_social_event = sample_social_feed_event();
        let feed_config: FeedConfig = json::from_str(include_str!(
            "../../../../fixtures/oracle/feed_config_price_xor_usd.json"
        ))
        .expect("feed config fixture");
        let social_feed_config: FeedConfig = json::from_str(include_str!(
            "../../../../fixtures/oracle/feed_config_social_follow.json"
        ))
        .expect("social feed config fixture");
        let connector_request: ConnectorRequest = json::from_str(include_str!(
            "../../../../fixtures/oracle/connector_request_price_xor_usd.json"
        ))
        .expect("connector request fixture");
        let social_connector_request: ConnectorRequest = json::from_str(include_str!(
            "../../../../fixtures/oracle/connector_request_social_follow.json"
        ))
        .expect("social connector request fixture");
        let observation: Observation = json::from_str(include_str!(
            "../../../../fixtures/oracle/observation_price_xor_usd.json"
        ))
        .expect("observation fixture");
        let social_observation: Observation = json::from_str(include_str!(
            "../../../../fixtures/oracle/observation_social_follow.json"
        ))
        .expect("social observation fixture");
        let report: Report = json::from_str(include_str!(
            "../../../../fixtures/oracle/report_price_xor_usd.json"
        ))
        .expect("report fixture");
        let social_report: Report = json::from_str(include_str!(
            "../../../../fixtures/oracle/report_social_follow.json"
        ))
        .expect("social report fixture");
        let event: FeedEvent = json::from_str(include_str!(
            "../../../../fixtures/oracle/feed_event_price_xor_usd.json"
        ))
        .expect("feed event fixture");
        let social_event: FeedEvent = json::from_str(include_str!(
            "../../../../fixtures/oracle/feed_event_social_follow.json"
        ))
        .expect("social feed event fixture");
        if std::env::var_os("PRINT_SORACLES_FIXTURES").is_some() {
            println!("price_feed_config={}", pretty_json(&expected_feed_config));
            println!(
                "price_connector_request={}",
                pretty_json(&expected_connector_request)
            );
            println!("price_observation={}", pretty_json(&expected_observation));
            println!("price_report={}", pretty_json(&expected_report));
            println!("price_event={}", pretty_json(&expected_event));
            println!(
                "social_feed_config={}",
                pretty_json(&expected_social_feed_config)
            );
            println!(
                "social_connector_request={}",
                pretty_json(&expected_social_connector_request)
            );
            println!(
                "social_observation={}",
                pretty_json(&expected_social_observation)
            );
            println!("social_report={}", pretty_json(&expected_social_report));
            println!("social_event={}", pretty_json(&expected_social_event));
        }
        assert_eq!(expected_feed_config, feed_config);
        assert_eq!(expected_social_feed_config, social_feed_config);
        assert_eq!(expected_connector_request, connector_request);
        assert_eq!(expected_social_connector_request, social_connector_request);
        assert_eq!(expected_observation, observation);
        assert_eq!(expected_social_observation, social_observation);
        assert_eq!(expected_report, report);
        assert_eq!(expected_social_report, social_report);
        assert_eq!(expected_event, event);
        assert_eq!(expected_social_event, social_event);
        let encoded_feed_config =
            json::to_value(&feed_config).expect("feed config encodes to JSON");
        let decoded_feed_config: FeedConfig =
            json::from_value(encoded_feed_config.clone()).expect("feed config decodes from JSON");
        assert_eq!(decoded_feed_config, feed_config);
        let encoded_observation =
            json::to_value(&observation).expect("observation encodes to JSON");
        let decoded_observation: Observation =
            json::from_value(encoded_observation.clone()).expect("observation decodes from JSON");
        assert_eq!(decoded_observation, observation);
        let encoded_report = json::to_value(&report).expect("report encodes to JSON");
        let decoded_report: Report =
            json::from_value(encoded_report.clone()).expect("report decodes from JSON");
        assert_eq!(decoded_report, report);
        let encoded_event = json::to_value(&event).expect("event encodes to JSON");
        let decoded_event: FeedEvent =
            json::from_value(encoded_event.clone()).expect("event decodes from JSON");
        assert_eq!(decoded_event, event);
        let encoded_social_feed_config =
            json::to_value(&social_feed_config).expect("social feed config encodes to JSON");
        let decoded_social_feed_config: FeedConfig =
            json::from_value(encoded_social_feed_config.clone())
                .expect("social feed config decodes from JSON");
        assert_eq!(decoded_social_feed_config, social_feed_config);
        let encoded_social_observation =
            json::to_value(&social_observation).expect("social observation encodes to JSON");
        let decoded_social_observation: Observation =
            json::from_value(encoded_social_observation.clone())
                .expect("social observation decodes from JSON");
        assert_eq!(decoded_social_observation, social_observation);
        let encoded_social_report =
            json::to_value(&social_report).expect("social report encodes to JSON");
        let decoded_social_report: Report =
            json::from_value(encoded_social_report.clone()).expect("social report decodes");
        assert_eq!(decoded_social_report, social_report);
        let encoded_social_event =
            json::to_value(&social_event).expect("social event encodes to JSON");
        let decoded_social_event: FeedEvent =
            json::from_value(encoded_social_event.clone()).expect("social event decodes");
        assert_eq!(decoded_social_event, social_event);
        let encoded_social_connector =
            json::to_value(&social_connector_request).expect("social connector encodes to JSON");
        let decoded_social_connector: ConnectorRequest =
            json::from_value(encoded_social_connector.clone())
                .expect("social connector decodes from JSON");
        assert_eq!(decoded_social_connector, social_connector_request);
    }
    #[test]

    fn social_oracle_fixtures_preserve_observation_links() {
        let observation = sample_social_observation();
        let report = sample_social_report();
        let event = sample_social_feed_event();
        let observation_hash = observation.hash();
        let report_entry = report
            .body
            .entries
            .iter()
            .find(|entry| entry.oracle_id == observation.body.provider_id)
            .expect("social report must reference the fixture observation provider");
        assert_eq!(report_entry.observation_hash, observation_hash);
        let FeedEventOutcome::Success(success) = &event.outcome else {
            panic!("social feed event must contain a successful aggregation");
        };
        let event_entry = success
            .entries
            .iter()
            .find(|entry| entry.oracle_id == observation.body.provider_id)
            .expect("social feed event must reference the fixture observation provider");
        assert_eq!(event_entry, report_entry);
    }
    #[test]
    fn rejection_code_catalog_is_unique_and_descriptive() {
        use std::collections::BTreeSet;
        let mut seen = BTreeSet::new();
        for code in OracleRejectionCode::all() {
            assert!(
                seen.insert(code.as_code()),
                "duplicate rejection code {}",
                code.as_code()
            );
            assert!(
                matches!(code.category(), "model" | "aggregation"),
                "unexpected category for {}",
                code.as_code()
            );
            assert!(
                !code.description().is_empty(),
                "missing description for {}",
                code.as_code()
            );
        }
        let model_err = OracleModelError::FeedVersionMismatch {
            expected: FeedConfigVersion(1),
            provided: FeedConfigVersion(2),
        };
        let agg_err = OracleAggregationError::SlotMismatch {
            expected: 10,
            provided: 11,
        };
        assert_eq!(
            OracleRejectionCode::from(&model_err).as_code(),
            "oracle_model_feed_version_mismatch"
        );
        assert_eq!(
            OracleRejectionCode::from(&agg_err).as_code(),
            "oracle_agg_slot_mismatch"
        );
    }
    #[test]
    fn oracle_abi_hash_is_stable() {
        // The hash guards schema changes for the oracle message surface.
        let digest = oracle_abi_hash();
        assert_eq!(
            digest.to_string(),
            "112e16c9ee590aff78c6a75d8ef383af33ec5b6f24c2293ec4939363c1348e55",
            "update the golden value if the schema intentionally changes"
        );
    }
    #[test]
    fn oracle_change_stage_order_and_next_are_stable() {
        let stages = [
            OracleChangeStage::Intake,
            OracleChangeStage::RulesCommittee,
            OracleChangeStage::CopReview,
            OracleChangeStage::TechnicalAudit,
            OracleChangeStage::PolicyJury,
            OracleChangeStage::Enactment,
        ];
        let orders: Vec<_> = stages.iter().map(|stage| stage.order()).collect();
        assert_eq!(orders, vec![0, 1, 2, 3, 4, 5]);
        assert_eq!(
            OracleChangeStage::Intake.next(),
            Some(OracleChangeStage::RulesCommittee)
        );
        assert_eq!(
            OracleChangeStage::RulesCommittee.next(),
            Some(OracleChangeStage::CopReview)
        );
        assert!(OracleChangeStage::Enactment.next().is_none());
    }
    #[test]
    fn oracle_change_required_votes_follow_class() {
        use iroha_primitives::nonzero;
        let low = nonzero!(1_usize);
        let medium = nonzero!(2_usize);
        let high = nonzero!(3_usize);
        assert_eq!(
            OracleChangeClass::Low.required_votes(low, medium, high),
            low
        );
        assert_eq!(
            OracleChangeClass::Medium.required_votes(low, medium, high),
            medium
        );
        assert_eq!(
            OracleChangeClass::High.required_votes(low, medium, high),
            high
        );
    }
    #[test]
    fn oracle_change_current_stage_tracks_progression() {
        let mut proposal = OracleChangeProposal {
            id: OracleChangeId(Hash::new(b"proposal")),
            feed: sample_feed_config(),
            class: OracleChangeClass::Medium,
            payload_hash: Hash::new(b"payload"),
            proposer: oracle("alice", "validators"),
            created_at: 5,
            evidence: Vec::new(),
            stages: vec![
                OracleChangeStageRecord {
                    stage: OracleChangeStage::Intake,
                    approvals: BTreeSet::new(),
                    rejections: BTreeSet::new(),
                    evidence: Vec::new(),
                    started_at: Some(5),
                    deadline: Some(7),
                    completed_at: None,
                    failure: None,
                },
                OracleChangeStageRecord {
                    stage: OracleChangeStage::RulesCommittee,
                    approvals: BTreeSet::new(),
                    rejections: BTreeSet::new(),
                    evidence: Vec::new(),
                    started_at: None,
                    deadline: None,
                    completed_at: None,
                    failure: None,
                },
            ],
            status: OracleChangeStatus::Pending,
        };
        assert_eq!(
            proposal.current_stage().map(|stage| stage.stage),
            Some(OracleChangeStage::Intake)
        );
        proposal.stages[0].completed_at = Some(6);
        proposal.stages[1].started_at = Some(6);
        proposal.stages[1].deadline = Some(9);
        assert_eq!(
            proposal.current_stage().map(|stage| stage.stage),
            Some(OracleChangeStage::RulesCommittee)
        );
        proposal.stages[1].failure = Some(OracleChangeStageFailure::Rejected);
        assert_eq!(
            proposal.current_stage().map(|stage| stage.stage),
            Some(OracleChangeStage::RulesCommittee)
        );
    }
    fn provider_keypair(seed: u8) -> KeyPair {
        KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
    }
    fn body_for(provider_id: AccountId) -> ObservationBody {
        let mut body = sample_observation().body;
        body.provider_id = provider_id;
        body
    }
    fn signed_observation(seed: u8) -> Observation {
        let keypair = provider_keypair(seed);
        Observation::try_sign(
            body_for(AccountId::new(keypair.public_key().clone())),
            keypair.private_key(),
        )
        .expect("a provider's own key signs its observation")
    }
    fn two_key_provider(a: &KeyPair, b: &KeyPair) -> AccountId {
        AccountId::new_multisig(
            crate::account::MultisigPolicy::new(
                1,
                vec![
                    crate::account::MultisigMember::new(a.public_key().clone(), 1).unwrap(),
                    crate::account::MultisigMember::new(b.public_key().clone(), 1).unwrap(),
                ],
            )
            .unwrap(),
        )
    }
    #[test]
    fn observation_carries_the_provider_key_third_after_the_signature() {
        #[derive(Encode)]
        struct ExpectedLayout {
            body: ObservationBody,
            signature: SignatureOf<ObservationBody>,
            provider_key: PublicKey,
        }
        let observation = signed_observation(0x0B);
        let expected = ExpectedLayout {
            body: observation.body.clone(),
            signature: observation.signature.clone(),
            provider_key: provider_keypair(0x0B).public_key().clone(),
        };
        assert_eq!(observation.encode(), expected.encode());
        let text = json::to_json(&observation).expect("observation JSON");
        let at = |member: &str| {
            text.find(&format!("\"{member}\""))
                .unwrap_or_else(|| panic!("observation JSON lacks `{member}`"))
        };
        assert!(at("body") < at("signature") && at("signature") < at("provider_key"));
    }
    #[test]
    fn try_sign_signs_the_body_alone_and_carries_the_bound_key() {
        let keypair = provider_keypair(0x0B);
        let observation = signed_observation(0x0B);
        // The signed bytes are the body's, as before the key was carried.
        assert_eq!(
            observation.signature,
            SignatureOf::new(keypair.private_key(), &observation.body)
        );
        observation
            .signature
            .verify(keypair.public_key(), &observation.body)
            .expect("the signature verifies over the body");
        assert_eq!(observation.provider_key(), Ok(keypair.public_key()));
        // `HashOf<ObservationBody>` is unchanged by the carried key.
        assert_eq!(observation.hash(), observation.body.hash());

        let other = provider_keypair(0x0C);
        for (label, provider_id) in [
            (
                "another account",
                AccountId::new(keypair.public_key().clone()),
            ),
            ("a multisig provider", two_key_provider(&keypair, &other)),
        ] {
            let refusal = Observation::try_sign(body_for(provider_id), other.private_key())
                .expect_err("a key that does not bind the provider never signs");
            assert!(
                matches!(
                    refusal,
                    iroha_crypto::Error::Other(ref message)
                        if message == "oracle observation provider_id does not match signing private key"
                ),
                "{label}: {refusal:?}"
            );
        }
    }
    #[test]
    fn provider_key_binds_the_carried_key_to_the_provider() {
        let provider = provider_keypair(0x0B);
        let forger = provider_keypair(0x0C);
        let body = body_for(AccountId::new(provider.public_key().clone()));
        assert_eq!(
            Observation::new(
                body.clone(),
                SignatureOf::new(provider.private_key(), &body),
                provider.public_key().clone(),
            )
            .provider_key(),
            Ok(provider.public_key())
        );
        // The forgery: the observation names the provider but carries and is
        // signed by another key. The signature verifies under the carried key,
        // so only the binding refuses it.
        let forged = Observation::new(
            body.clone(),
            SignatureOf::new(forger.private_key(), &body),
            forger.public_key().clone(),
        );
        forged
            .signature
            .verify(forger.public_key(), &forged.body)
            .expect("the forger's signature is valid under the forger's key");
        assert_eq!(forged.provider_key(), Err(SignerKeyError::KeyMismatch));
        // A multisig provider is refused by its class, whatever the key.
        let multisig = Observation::new(
            body_for(two_key_provider(&provider, &forger)),
            SignatureOf::new(provider.private_key(), &body),
            provider.public_key().clone(),
        );
        assert_eq!(
            multisig.provider_key(),
            Err(SignerKeyError::NotSingleKey(
                crate::account::AccountClass::Multisig
            ))
        );
    }
    #[test]
    fn observation_decoders_and_encoders_agree_and_require_the_provider_key() {
        let observation = signed_observation(0x0B);
        let bare = norito::codec::encode_adaptive(&observation);
        assert_eq!(
            norito::codec::decode_adaptive::<Observation>(&bare).unwrap(),
            observation
        );
        // The key is the last field, so one prefix is exactly the observation
        // without it.
        for cut in 0..bare.len() {
            assert!(
                norito::codec::decode_adaptive::<Observation>(&bare[..cut]).is_err(),
                "a frame cut at byte {cut} decodes"
            );
        }
        let framed = norito::encode_canonical(&observation).expect("encode observation");
        assert_eq!(
            norito::decode_canonical::<Observation>(&framed).unwrap(),
            observation
        );
        for cut in 0..framed.len() {
            assert!(
                norito::decode_canonical::<Observation>(&framed[..cut]).is_err(),
                "a canonical frame cut at byte {cut} decodes"
            );
        }
        let value = json::to_value(&observation).expect("observation JSON");
        assert_eq!(
            json::from_value::<Observation>(value.clone()).unwrap(),
            observation
        );
        let mut missing = value;
        missing
            .as_object_mut()
            .expect("observation JSON object")
            .remove("provider_key");
        assert!(
            json::from_value::<Observation>(missing).is_err(),
            "a missing witness is an error, never a lookup"
        );
    }
    #[test]
    fn observation_with_a_noncanonical_provider_key_does_not_decode() {
        use iroha_primitives::const_vec::ConstVec;
        use norito::core::DecodeFromSlice as _;
        const NONCANONICAL_ED25519: [u8; 32] = [
            0xee, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
            0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
            0xff, 0xff, 0xff, 0x7f,
        ];
        let observation = signed_observation(0x0B);
        let mut bytes = observation.encode();
        // The carried key's encoding ends the observation's. A key encodes as
        // the `ConstVec<u8>` of its algorithm tag and payload, so the forgery
        // is that sequence with the payload replaced, encoded the same way.
        let key = provider_keypair(0x0B).public_key().clone();
        let image = key.encode();
        assert!(bytes.ends_with(&image));
        let (tagged, used) = ConstVec::<u8>::decode_from_slice(&image)
            .expect("a key encodes as the sequence of its tag and payload");
        assert_eq!(used, image.len());
        let mut tagged = tagged.to_vec();
        assert_eq!(&tagged[1..], key.to_bytes().1);
        tagged[1..].copy_from_slice(&NONCANONICAL_ED25519);
        let forged = ConstVec::from(tagged).encode();
        assert_eq!(forged.len(), image.len());
        let tail = bytes.len() - image.len();
        bytes[tail..].copy_from_slice(&forged);
        assert!(Observation::decode(&mut bytes.as_slice()).is_err());
    }
}

#[cfg(test)]
mod captured_oracle_schema_tests;

#[cfg(test)]
mod transcript_and_query_frame_tests {
    use super::*;
    use iroha_crypto::{Algorithm, KeyPair, Signature};
    fn assert_frame<T>(value: &T, owner: &str) -> Vec<u8>
    where
        T: norito::NoritoSerialize
            + for<'de> norito::NoritoDeserialize<'de>
            + PartialEq
            + std::fmt::Debug,
    {
        assert_eq!(T::nominal_name(), owner);
        let frame = norito::encode_canonical(value).expect("canonical owner frame");
        assert_eq!(&frame[6..22], &norito::schema::identity::frame_hash::<T>());
        assert_eq!(norito::decode_canonical::<T>(&frame).unwrap(), *value);
        let mut wrong_owner = frame.clone();
        wrong_owner[6..22].copy_from_slice(&norito::schema::identity::frame_hash::<u8>());
        assert!(matches!(
            norito::decode_canonical::<T>(&wrong_owner),
            Err(norito::Error::SchemaMismatch)
        ));
        assert!(norito::decode_canonical::<T>(&frame[..frame.len() - 1]).is_err());
        let mut trailing = frame.clone();
        trailing.push(0);
        assert!(norito::decode_canonical::<T>(&trailing).is_err());
        frame
    }

    #[test]
    fn oracle_movement_identifiers_keep_exact_owners() {
        assert_frame(
            &FeedId("price_xor_usd".parse().unwrap()),
            "iroha_data_model::oracle::FeedId",
        );
        assert_frame(
            &FeedConfigVersion(7),
            "iroha_data_model::oracle::FeedConfigVersion",
        );
        let dispute = OracleDisputeId(7);
        let frame = assert_frame(&dispute, "iroha_data_model::oracle::OracleDisputeId");
        // A numeric value is not the dispute frame owner.
        assert!(matches!(
            norito::decode_canonical::<u64>(&frame),
            Err(norito::Error::SchemaMismatch)
        ));
        assert_ne!(
            frame,
            norito::encode_canonical(&OracleDisputeId(8)).unwrap()
        );
    }

    #[test]
    fn defi_query_frame_preserves_signed_payload_and_rejects_wrong_owner() {
        let keypair = KeyPair::try_from_seed(vec![0xA7; 32], Algorithm::Ed25519).unwrap();
        let payload = br#"{"domain":1,"market_id":42,"mark_price_bps":10000,"index_price_bps":10000,"confidence_bps":5,"oracle_slot":11,"status_flags":0,"attestation_hash":17}"#.to_vec();
        let signature = Signature::try_new(keypair.private_key(), &payload).unwrap();
        let value = DefiOracleAttestation {
            key: DefiOracleAttestationKey::new(DEFI_ORACLE_DOMAIN_PERPS_MARKET, 42),
            provider: AccountId::new(keypair.public_key().clone()),
            oracle_slot: 11,
            status_flags: 0,
            attestation_hash: 17,
            oracle_payload: payload,
            oracle_signature: signature.payload().to_vec(),
            signer_public_key: keypair.public_key().to_bytes().1.to_vec(),
            oracle_scheme: 1,
            source_events: Vec::new(),
        };
        let frame = assert_frame(&value, "iroha_data_model::oracle::DefiOracleAttestation");
        let decoded: DefiOracleAttestation = norito::decode_canonical(&frame).unwrap();
        Signature::from_bytes(&decoded.oracle_signature)
            .verify(keypair.public_key(), &decoded.oracle_payload)
            .expect("query framing preserves the exact signed bytes");
        assert_eq!(decoded.oracle_payload, value.oracle_payload);
    }
}
