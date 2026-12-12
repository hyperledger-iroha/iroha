//! SoraNet client helpers for guard selection, pinning, and persistence.
//!
//! The guard selection engine keeps entry relays sticky for a configurable retention window,
//! updates metadata from the latest directory consensus, and persists selections using Norito so
//! CLI tooling and SDKs can reuse guard caches across sessions. This underpins SNNet-5 by providing
//! deterministic guard pinning ahead of the circuit manager and transport integration.
#![allow(unexpected_cfgs)]
use crate::{AnonymityPolicy, SORANET_BANDWIDTH_UNIT_BYTES};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
use blake3::Hasher as Blake3Hasher;
use ed25519_dalek::VerifyingKey as Ed25519VerifyingKey;
use iroha_crypto::soranet::{
    certificate::{CertificateError, RelayCertificateBundleV2, SRC_V2_MAX_BUNDLE_BYTES},
    directory::{GuardDirectoryIssuerV1, GuardDirectorySnapshotV2, compute_issuer_fingerprint},
    handshake::HandshakeSuite,
};
use iroha_data_model::soranet::prelude::{RelayBondLedgerEntryV1, RelayBondPolicyV1, RelayId};
use norito::{
    DecodeLimits, NoritoDeserialize, NoritoSerialize, decode_from_bytes_with_limits, to_bytes,
};
use rand::{rand_core::TryCryptoRng, rngs::SysRng};
use std::{
    cmp::{Ordering, Reverse},
    collections::{BTreeMap, HashMap, HashSet},
    convert::TryFrom,
    fmt,
    num::{NonZeroU64, NonZeroUsize},
    time::Duration,
};
use thiserror::Error;
use tracing::info;
const GUARD_SET_VERSION: u8 = 8;
/// Maximum encoded size of one first-release authenticated guard cache.
pub const GUARD_CACHE_MAX_BYTES_V1: usize = 2 * 1024 * 1024;
/// Maximum number of sticky guards retained by a first-release cache.
pub const GUARD_CACHE_MAX_GUARDS_V1: usize = 16;
const GUARD_CACHE_MAX_ENDPOINT_BYTES_V1: usize = 4 * 1024;
const GUARD_CACHE_MAX_ENDPOINT_TAGS_V1: usize = 16;
const GUARD_CACHE_MAX_ENDPOINT_TAG_BYTES_V1: usize = 64;
const GUARD_CACHE_MAX_REGION_BYTES_V1: usize = 256;
const GUARD_CACHE_OUTER_DECODE_LIMITS_V1: DecodeLimits = DecodeLimits::new(
    GUARD_CACHE_MAX_BYTES_V1,
    GUARD_CACHE_MAX_BYTES_V1,
    GUARD_CACHE_MAX_BYTES_V1,
    2 * GUARD_CACHE_MAX_BYTES_V1,
    16,
);
const GUARD_CACHE_INNER_DECODE_LIMITS_V1: DecodeLimits = DecodeLimits::new(
    GUARD_CACHE_MAX_GUARDS_V1,
    GUARD_CACHE_MAX_BYTES_V1,
    GUARD_CACHE_MAX_GUARDS_V1 * (GUARD_CACHE_MAX_ENDPOINT_TAGS_V1 + 1),
    2 * GUARD_CACHE_MAX_BYTES_V1,
    16,
);
const DEFAULT_RETENTION_SECS: u64 = 30 * 24 * 60 * 60;
const CACHE_TAG_LABEL: &[u8] = b"soranet.guard_cache.tag.v1";
const CACHE_NONCE_LEN: usize = 16;
const CACHE_TAG_LEN: usize = 32;
const GUARD_CAPABILITY_PQ_SHIFT: u32 = 96;
const GUARD_CAPABILITY_GUARD_SHIFT: u32 = 64;
const GUARD_CAPABILITY_BANDWIDTH_SHIFT: u32 = 32;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GuardCapabilityComponents {
    pq_rank: u8,
    pq_flag: bool,
    guard_weight: u32,
    bandwidth_units: u32,
    reputation_weight: u32,
}
impl GuardCapabilityComponents {
    pub(crate) fn from_descriptor(
        descriptor: &RelayDescriptor,
        policy: AnonymityPolicy,
        pq_capable: bool,
    ) -> Self {
        Self::from_inputs(
            guard_pq_rank(policy, pq_capable),
            pq_capable,
            descriptor.guard_weight,
            descriptor.bandwidth_bytes_per_sec,
            descriptor.reputation_weight,
        )
    }
    pub(crate) fn from_inputs(
        pq_rank: u8,
        pq_flag: bool,
        guard_weight: u32,
        bandwidth_bytes_per_sec: u64,
        reputation_weight: u32,
    ) -> Self {
        let bandwidth_units = if bandwidth_bytes_per_sec == 0 {
            0
        } else {
            bandwidth_bytes_per_sec
                .div_ceil(SORANET_BANDWIDTH_UNIT_BYTES)
                .min(u64::from(u32::MAX)) as u32
        };
        Self {
            pq_rank,
            pq_flag,
            guard_weight,
            bandwidth_units,
            reputation_weight,
        }
    }
    pub(crate) fn score(&self) -> u128 {
        let pq_bits = ((u128::from(self.pq_rank) << 1) | u128::from(self.pq_flag as u8))
            << GUARD_CAPABILITY_PQ_SHIFT;
        let guard_bits = u128::from(self.guard_weight) << GUARD_CAPABILITY_GUARD_SHIFT;
        let bandwidth_bits = u128::from(self.bandwidth_units) << GUARD_CAPABILITY_BANDWIDTH_SHIFT;
        let reputation_bits = u128::from(self.reputation_weight);
        pq_bits | guard_bits | bandwidth_bits | reputation_bits
    }
    pub(crate) fn cmp(&self, other: &Self) -> Ordering {
        other
            .pq_rank
            .cmp(&self.pq_rank)
            .then_with(|| (other.pq_flag as u8).cmp(&(self.pq_flag as u8)))
            .then_with(|| other.guard_weight.cmp(&self.guard_weight))
            .then_with(|| other.bandwidth_units.cmp(&self.bandwidth_units))
            .then_with(|| other.reputation_weight.cmp(&self.reputation_weight))
    }
    pub(crate) fn pq_rank(&self) -> u8 {
        self.pq_rank
    }
    pub(crate) fn has_pq_handshake(&self) -> bool {
        self.pq_flag
    }
    pub(crate) fn guard_weight(&self) -> u32 {
        self.guard_weight
    }
    pub(crate) fn bandwidth_units(&self) -> u32 {
        self.bandwidth_units
    }
    pub(crate) fn reputation_weight(&self) -> u32 {
        self.reputation_weight
    }
}
/// Generic endpoint descriptor used for both relay metadata and persisted guard entries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    /// Scheme-qualified endpoint URL (e.g. `soranet://relay1.example:443`).
    pub url: String,
    /// Lower values indicate higher priority. Ties fall back to lexical URL order.
    pub priority: u8,
    /// Stream tags advertised by this endpoint.
    pub tags: Vec<EndpointTag>,
}
impl Endpoint {
    /// Creates a new endpoint descriptor.
    #[must_use]
    pub fn new(url: impl Into<String>, priority: u8) -> Self {
        Self {
            url: url.into(),
            priority,
            tags: Vec::new(),
        }
    }
    /// Creates a new endpoint descriptor with explicit tags.
    #[must_use]
    pub fn with_tags(
        url: impl Into<String>,
        priority: u8,
        tags: impl Into<Vec<EndpointTag>>,
    ) -> Self {
        Self {
            url: url.into(),
            priority,
            tags: tags.into(),
        }
    }
    fn ordering_key(&self) -> (u8, &str) {
        (self.priority, self.url.as_str())
    }
    /// Returns the stream tags attached to this endpoint.
    #[must_use]
    pub fn tags(&self) -> &[EndpointTag] {
        &self.tags
    }
    /// Returns `true` when the endpoint advertises the provided tag.
    #[must_use]
    pub fn has_tag(&self, tag: EndpointTag) -> bool {
        self.tags.contains(&tag)
    }
}
/// Tags advertised by relay endpoints describing supported streaming overlays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndpointTag {
    /// Endpoint accepts Norito streaming over SoraNet.
    NoritoStream,
}
impl EndpointTag {
    const NORITO_STREAM_LABEL: &'static str = "norito-stream";
    /// Convert a textual label into an endpoint tag.
    pub fn from_label(label: &str) -> Result<Self, EndpointTagError> {
        match label.trim().to_ascii_lowercase().as_str() {
            Self::NORITO_STREAM_LABEL => Ok(Self::NoritoStream),
            other => Err(EndpointTagError::UnknownTag(other.to_string())),
        }
    }
    /// Returns the canonical label for this tag.
    #[must_use]
    pub const fn as_label(&self) -> &'static str {
        match self {
            Self::NoritoStream => Self::NORITO_STREAM_LABEL,
        }
    }
}
impl fmt::Display for EndpointTag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_label())
    }
}
/// Errors produced while parsing endpoint tags.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum EndpointTagError {
    /// Tag label was not recognised.
    #[error("unknown endpoint tag `{0}`")]
    UnknownTag(String),
}
/// Relay roles advertised in the SoraNet directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RelayRoles {
    /// Relay may act as an entry (guard) hop.
    pub entry: bool,
    /// Relay may act as a middle hop.
    pub middle: bool,
    /// Relay may act as an exit hop.
    pub exit: bool,
}
impl RelayRoles {
    /// Construct a new role descriptor.
    #[must_use]
    pub const fn new(entry: bool, middle: bool, exit: bool) -> Self {
        Self {
            entry,
            middle,
            exit,
        }
    }
    /// Returns `true` when the descriptor currently advertises exit capability.
    #[must_use]
    pub const fn exit(&self) -> bool {
        self.exit
    }
    /// Clear the exit capability flag.
    pub fn disable_exit(&mut self) {
        self.exit = false;
    }
}
/// Metadata describing a relay extracted from the directory consensus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayDescriptor {
    /// Stable relay identifier (descriptor hash or relay fingerprint).
    pub relay_id: [u8; 32],
    /// Weight used when scheduling guards; higher values are preferred.
    pub guard_weight: u32,
    /// Sustained bandwidth advertised by the relay in bytes per second.
    pub bandwidth_bytes_per_sec: u64,
    /// Reputation or staking weight advertised by the directory.
    pub reputation_weight: u32,
    /// Roles advertised by the relay.
    pub roles: RelayRoles,
    /// Transport endpoints suitable for establishing circuits.
    pub endpoints: Vec<Endpoint>,
    /// Relay certificate bundle (SRCv2) if supplied by the directory.
    pub certificate: Option<RelayCertificateBundleV2>,
    /// Optional topology metadata used to bias path selection.
    pub path_metadata: PathMetadata,
}
/// Topology metadata used when choosing relays and enforcing diversity.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PathMetadata {
    /// Approximate round-trip latency in milliseconds.
    pub avg_rtt_ms: Option<u32>,
    /// Region label (e.g., `us-west`, `eu-central`).
    pub region: Option<String>,
    /// Autonomous System Number advertised by the operator, if known.
    pub asn: Option<u32>,
    /// Whether the relay belongs to a validator-class fast lane.
    pub validator_lane: bool,
}
/// Outcome when applying a collection of path hints to a guard directory.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PathHintReport {
    /// Number of hints that matched descriptors.
    pub applied: usize,
    /// Relay identifiers (hex) that did not match any descriptor.
    pub missing: Vec<String>,
}
impl PathMetadata {
    /// Apply a hint to override metadata fields.
    fn apply_hint(&mut self, hint: &RelayPathHint) {
        if let Some(asn) = hint.asn {
            self.asn = Some(asn);
        }
        if let Some(rtt) = hint.avg_rtt_ms {
            self.avg_rtt_ms = Some(rtt);
        }
        if let Some(region) = hint.region.clone() {
            let trimmed = region.trim();
            if !trimmed.is_empty() {
                self.region = Some(trimmed.to_string());
            }
        }
        if hint.validator_lane {
            self.validator_lane = true;
        }
    }
}
/// Hint describing supplemental relay metadata not present in the directory snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayPathHint {
    /// Relay identifier targeted by the hint.
    pub relay_id: [u8; 32],
    /// Optional latency/region/ASN metadata to apply.
    pub avg_rtt_ms: Option<u32>,
    /// Region label (e.g., `us-west`, `eu-central`).
    pub region: Option<String>,
    /// Autonomous System Number advertised by the operator, if known.
    pub asn: Option<u32>,
    /// Whether the relay participates in the validator fast lane.
    pub validator_lane: bool,
}
impl RelayPathHint {
    /// Construct a hint from a hex-encoded relay identifier.
    ///
    /// # Errors
    /// Returns an error when the supplied hex string does not decode to 32 bytes.
    pub fn from_hex(
        relay_id_hex: &str,
        avg_rtt_ms: Option<u32>,
        region: Option<String>,
        asn: Option<u32>,
        validator_lane: bool,
    ) -> Result<Self, String> {
        let trimmed = relay_id_hex.trim();
        if trimmed.len() != 64 {
            return Err(format!(
                "relay_id_hex must be 64 hex characters; got {}",
                trimmed.len()
            ));
        }
        let mut relay_id = [0u8; 32];
        hex::decode_to_slice(trimmed, &mut relay_id)
            .map_err(|_| "relay_id_hex must decode to 32 bytes".to_string())?;
        Ok(Self {
            relay_id,
            avg_rtt_ms,
            region,
            asn,
            validator_lane,
        })
    }
}
impl RelayDescriptor {
    /// Returns true when the relay may serve as an entry guard.
    #[must_use]
    pub fn is_entry_guard(&self) -> bool {
        self.roles.entry
    }
    /// Returns the highest priority endpoint, if any.
    #[must_use]
    pub fn primary_endpoint(&self) -> Option<&Endpoint> {
        self.endpoints
            .iter()
            .min_by(|left, right| left.ordering_key().cmp(&right.ordering_key()))
    }
    /// Returns the endpoint matching the provided tag, falling back to primary if unavailable.
    pub fn preferred_endpoint(&self, preferred_tag: Option<EndpointTag>) -> Option<&Endpoint> {
        let Some(tag) = preferred_tag else {
            return self.primary_endpoint();
        };
        self.endpoints
            .iter()
            .min_by_key(|&endpoint| (!endpoint.has_tag(tag), endpoint.ordering_key()))
    }
    /// Returns true when the descriptor advertises PQ-capable handshakes.
    ///
    /// This method does not validate certificate lifetimes; use
    /// [`RelayDescriptor::is_pq_capable_at`] when time bounds matter.
    #[must_use]
    pub fn is_pq_capable(&self) -> bool {
        self.certificate
            .as_ref()
            .is_some_and(|bundle| bundle.certificate.supports_pq_handshake())
    }
    /// Returns true when the descriptor advertises PQ-capable handshakes and any
    /// embedded certificate is valid at `now_unix`.
    #[must_use]
    pub fn is_pq_capable_at(&self, now_unix: u64) -> bool {
        self.certificate.as_ref().is_some_and(|bundle| {
            is_certificate_valid_at(bundle, now_unix) && bundle.certificate.supports_pq_handshake()
        })
    }
    /// Iterate over endpoints that advertise the provided tag.
    pub fn endpoints_with_tag(&self, tag: EndpointTag) -> impl Iterator<Item = &Endpoint> {
        self.endpoints
            .iter()
            .filter(move |endpoint| endpoint.has_tag(tag))
    }
    /// Returns the relay certificate bundle, if supplied.
    #[must_use]
    pub fn certificate(&self) -> Option<&RelayCertificateBundleV2> {
        self.certificate.as_ref()
    }
    /// Returns certificate metadata distilled for weighting and telemetry.
    #[must_use]
    pub fn certificate_metadata(&self) -> Option<GuardCertificateMetadata> {
        self.certificate
            .as_ref()
            .map(GuardCertificateMetadata::from_bundle)
    }
    /// Returns the certificate validity window when available.
    #[must_use]
    pub fn certificate_validity(&self) -> Option<(i64, i64)> {
        self.certificate.as_ref().map(|bundle| {
            (
                bundle.certificate.valid_after,
                bundle.certificate.valid_until,
            )
        })
    }
}
/// Resolver-friendly view over the directory consensus.
#[derive(Debug, Clone)]
pub struct RelayDirectory {
    entries: Vec<RelayDescriptor>,
    authenticated_snapshot: bool,
    directory_hash: Option<[u8; 32]>,
    published_at_unix: Option<i64>,
    valid_after_unix: Option<i64>,
    valid_until_unix: Option<i64>,
}
/// Errors raised when a relay directory is used outside its advertised validity window.
#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum RelayDirectoryValidityError {
    /// The directory was decoded for diagnostics without an independent trust anchor.
    #[error("relay directory was not authenticated against an independently trusted digest")]
    Unauthenticated,
    /// Only one validity boundary was present.
    #[error(
        "relay directory validity metadata is incomplete (valid_after={valid_after_unix:?}, valid_until={valid_until_unix:?})"
    )]
    Incomplete {
        /// Inclusive validity boundary, when supplied.
        valid_after_unix: Option<i64>,
        /// Exclusive validity boundary, when supplied.
        valid_until_unix: Option<i64>,
    },
    /// The advertised half-open interval was malformed.
    #[error(
        "relay directory validity window is invalid (valid_after={valid_after_unix}, valid_until={valid_until_unix})"
    )]
    InvalidWindow {
        /// Inclusive validity boundary.
        valid_after_unix: i64,
        /// Exclusive validity boundary.
        valid_until_unix: i64,
    },
    /// The directory is not active yet.
    #[error("relay directory is not yet valid at {now_unix} (valid_after={valid_after_unix})")]
    NotYetValid {
        /// Selection time.
        now_unix: u64,
        /// Inclusive validity boundary.
        valid_after_unix: u64,
    },
    /// The directory is no longer active.
    #[error("relay directory expired at {now_unix} (valid_until={valid_until_unix})")]
    Expired {
        /// Selection time.
        now_unix: u64,
        /// Exclusive validity boundary.
        valid_until_unix: u64,
    },
}
/// Reason why an exit role was revoked while enforcing the bond policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitDemotionReason {
    /// No ledger entry was found for the relay.
    MissingBond,
    /// Ledger entry exists but exit capability is currently disabled.
    ExitDisabledInLedger,
    /// Ledger entry uses an unexpected bond asset.
    BondAssetMismatch,
    /// Bond amount fell below the minimum exit requirement.
    BelowMinimum,
}
/// Outcome entry returned when exit capability is revoked for a relay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitDemotion {
    /// Identifier of the relay that was demoted.
    pub relay_id: [u8; 32],
    /// Reason for the demotion.
    pub reason: ExitDemotionReason,
}
/// Errors surfaced while decoding or validating guard directory snapshots.
#[derive(Debug, Error)]
pub enum GuardDirectoryError {
    /// Norito payload failed to decode.
    #[error("failed to decode guard directory: {source}")]
    Decode {
        /// Underlying Norito error.
        #[source]
        source: norito::Error,
    },
    /// Exact snapshot digest or freshness authentication failed.
    #[error("guard directory authentication failed: {source}")]
    SnapshotAuthentication {
        /// Underlying digest, validity, decode, or signature error.
        #[source]
        source: norito::Error,
    },
    /// Snapshot version is not supported by the parser.
    #[error("guard directory version {version} is not supported")]
    UnsupportedVersion {
        /// Unsupported version value.
        version: u8,
    },
    /// Snapshot contained no relay entries.
    #[error("guard directory did not advertise any relays")]
    EmptyDirectory,
    /// Issuer fingerprint could not be recomputed from the provided keys.
    #[error("issuer fingerprint mismatch (expected {expected}, computed {computed})")]
    IssuerFingerprintMismatch {
        /// Fingerprint supplied by the snapshot.
        expected: String,
        /// Fingerprint recomputed locally.
        computed: String,
    },
    /// Issuer fingerprint could not be computed from the provided key material.
    #[error("issuer {fingerprint} fingerprint could not be recomputed: {source}")]
    IssuerFingerprintCompute {
        /// Fingerprint supplied by the snapshot.
        fingerprint: String,
        /// Underlying fingerprint computation error.
        #[source]
        source: norito::Error,
    },
    /// Issuer advertised more than once.
    #[error("guard directory advertised duplicate issuer {fingerprint}")]
    DuplicateIssuer {
        /// Fingerprint that was duplicated.
        fingerprint: String,
    },
    /// Issuer omitted the ML-DSA key required by the first-release policy.
    #[error("issuer {fingerprint} missing required ML-DSA-65 public key")]
    IssuerMissingMlDsa {
        /// Issuer fingerprint.
        fingerprint: String,
    },
    /// Certificate could not be decoded or verified.
    #[error("relay certificate decode or verification failed: {source}")]
    CertificateDecode {
        /// Underlying certificate error.
        #[source]
        source: CertificateError,
    },
    /// Certificate referenced unknown issuer fingerprint.
    #[error("relay certificate references unknown issuer {fingerprint}")]
    CertificateUnknownIssuer {
        /// Fingerprint missing from the issuer set.
        fingerprint: String,
    },
    /// Certificate directory hash did not match the snapshot hash.
    #[error("relay certificate directory hash mismatch (expected {expected}, got {found})")]
    CertificateDirectoryHashMismatch {
        /// Directory hash from the snapshot header.
        expected: String,
        /// Directory hash embedded in the certificate.
        found: String,
    },
    /// Issuer Ed25519 key failed validation.
    #[error("issuer {fingerprint} contains an invalid Ed25519 public key: {source}")]
    InvalidIssuerEd25519Key {
        /// Issuer fingerprint.
        fingerprint: String,
        /// Underlying parse error.
        #[source]
        source: ed25519_dalek::SignatureError,
    },
    /// Issuer Ed25519 key material is structurally invalid.
    #[error("issuer {fingerprint} contains invalid Ed25519 public key material: {reason}")]
    InvalidIssuerEd25519KeyMaterial {
        /// Issuer fingerprint.
        fingerprint: String,
        /// Validation failure reason.
        reason: &'static str,
    },
    /// Certificate endpoint tags contained an unknown label.
    #[error("relay {relay} referenced unknown endpoint tag `{label}` ({reason})")]
    InvalidEndpointTag {
        /// Relay identifier (hex encoded).
        relay: String,
        /// Tag label that failed validation.
        label: String,
        /// Validation failure description.
        reason: String,
    },
}
struct VerifiedGuardDirectoryIssuer {
    issuer: GuardDirectoryIssuerV1,
    ed25519_key: Ed25519VerifyingKey,
}
fn parse_guard_directory_issuer_ed25519_key(
    fingerprint: String,
    public_key: &[u8; 32],
) -> Result<Ed25519VerifyingKey, GuardDirectoryError> {
    if public_key.iter().all(|byte| *byte == 0) {
        return Err(GuardDirectoryError::InvalidIssuerEd25519KeyMaterial {
            fingerprint,
            reason: "public key material must not be all zero",
        });
    }
    let parsed = iroha_crypto::ed25519_parse_public_key(public_key).map_err(|err| {
        let message = err.to_string();
        let reason = if message.contains("non-canonical") {
            "public key is not a canonical Ed25519 point"
        } else if message.contains("small-order") {
            "public key is small-order (weak); rejected"
        } else {
            "public key is malformed or not a canonical Ed25519 point"
        };
        GuardDirectoryError::InvalidIssuerEd25519KeyMaterial {
            fingerprint: fingerprint.clone(),
            reason,
        }
    })?;
    Ed25519VerifyingKey::from_bytes(parsed.as_bytes()).map_err(|source| {
        GuardDirectoryError::InvalidIssuerEd25519Key {
            fingerprint,
            source,
        }
    })
}
impl RelayDirectory {
    /// Build a trusted descriptor directory for crate-local tests.
    #[must_use]
    #[cfg(test)]
    pub(crate) fn new(entries: Vec<RelayDescriptor>) -> Self {
        Self {
            entries,
            authenticated_snapshot: true,
            directory_hash: None,
            published_at_unix: None,
            valid_after_unix: None,
            valid_until_unix: None,
        }
    }
    /// Returns all relay descriptors.
    #[must_use]
    pub fn entries(&self) -> &[RelayDescriptor] {
        &self.entries
    }
    /// Returns the directory hash advertised by the snapshot.
    #[must_use]
    pub fn directory_hash(&self) -> Option<[u8; 32]> {
        self.directory_hash
    }
    /// Returns the published-at timestamp (Unix seconds) if known.
    #[must_use]
    pub fn published_at(&self) -> Option<i64> {
        self.published_at_unix
    }
    /// Returns the validity window start timestamp (Unix seconds) if known.
    #[must_use]
    pub fn valid_after(&self) -> Option<i64> {
        self.valid_after_unix
    }
    /// Returns the validity window end timestamp (Unix seconds) if known.
    #[must_use]
    pub fn valid_until(&self) -> Option<i64> {
        self.valid_until_unix
    }
    /// Validate this directory at `now_unix` and return its exclusive expiry.
    ///
    /// Authenticated snapshot-backed directories always carry both boundaries
    /// and are admitted only for the half-open interval
    /// `valid_after <= now < valid_until`. Structural inspection output is
    /// rejected even when its embedded signatures and validity fields are
    /// self-consistent.
    ///
    /// # Errors
    ///
    /// Returns an error when snapshot validity metadata is incomplete,
    /// malformed, not yet active, or expired.
    pub fn active_valid_until_at(
        &self,
        now_unix: u64,
    ) -> Result<Option<u64>, RelayDirectoryValidityError> {
        if !self.authenticated_snapshot {
            return Err(RelayDirectoryValidityError::Unauthenticated);
        }
        let (valid_after, valid_until) = match (self.valid_after_unix, self.valid_until_unix) {
            (None, None) => return Ok(None),
            (Some(valid_after), Some(valid_until)) => (valid_after, valid_until),
            (valid_after_unix, valid_until_unix) => {
                return Err(RelayDirectoryValidityError::Incomplete {
                    valid_after_unix,
                    valid_until_unix,
                });
            }
        };
        if valid_after < 0 || valid_until < 0 || valid_after >= valid_until {
            return Err(RelayDirectoryValidityError::InvalidWindow {
                valid_after_unix: valid_after,
                valid_until_unix: valid_until,
            });
        }
        let valid_after = u64::try_from(valid_after).expect("non-negative i64 fits u64");
        let valid_until = u64::try_from(valid_until).expect("non-negative i64 fits u64");
        if now_unix < valid_after {
            return Err(RelayDirectoryValidityError::NotYetValid {
                now_unix,
                valid_after_unix: valid_after,
            });
        }
        if now_unix >= valid_until {
            return Err(RelayDirectoryValidityError::Expired {
                now_unix,
                valid_until_unix: valid_until,
            });
        }
        Ok(Some(valid_until))
    }
    /// Apply supplemental path hints to the relay descriptors in the directory.
    ///
    /// Returns the number of hints applied and any unmatched relay identifiers.
    pub fn apply_path_hints(&mut self, hints: &[RelayPathHint]) -> PathHintReport {
        let mut applied = 0usize;
        let mut missing = Vec::new();
        let mut by_id: HashMap<[u8; 32], &RelayPathHint> =
            hints.iter().map(|hint| (hint.relay_id, hint)).collect();
        for descriptor in &mut self.entries {
            if let Some(hint) = by_id.remove(&descriptor.relay_id) {
                descriptor.path_metadata.apply_hint(hint);
                applied += 1;
            }
        }
        for (relay_id, _) in by_id {
            missing.push(hex::encode(relay_id));
        }
        PathHintReport { applied, missing }
    }
    /// Inspect a guard directory snapshot without establishing external trust or freshness.
    ///
    /// This is suitable for local diagnostics only. Runtime callers must use
    /// [`Self::from_guard_directory_bytes_at`].
    ///
    /// # Errors
    ///
    /// Returns an error if the payload cannot be decoded, its embedded
    /// signatures are inconsistent, or issuer metadata is invalid.
    pub fn inspect_guard_directory_bytes(bytes: &[u8]) -> Result<Self, GuardDirectoryError> {
        let snapshot = GuardDirectorySnapshotV2::inspect_bytes(bytes)
            .map_err(|source| GuardDirectoryError::Decode { source })?;
        Self::from_guard_directory_snapshot(snapshot, None)
    }
    /// Authenticate an exact guard directory artifact at an explicit Unix second.
    ///
    /// The expected snapshot digest must be obtained independently of the snapshot bytes. It
    /// commits to the embedded issuer records, unlike the snapshot's `directory_hash`, which binds
    /// certificates to consensus metadata but does not authenticate the snapshot file itself.
    ///
    /// # Errors
    ///
    /// Returns an error when the digest or validity window differs, decoding
    /// fails, certificate verification fails, or issuer metadata is invalid.
    pub fn from_guard_directory_bytes_at(
        bytes: &[u8],
        expected_snapshot_digest: [u8; 32],
        at_unix: i64,
    ) -> Result<Self, GuardDirectoryError> {
        let snapshot = GuardDirectorySnapshotV2::authenticate_bytes_at(
            bytes,
            expected_snapshot_digest,
            at_unix,
        )
        .map_err(|source| GuardDirectoryError::SnapshotAuthentication { source })?;
        Self::from_guard_directory_snapshot(snapshot, Some(at_unix))
    }
    fn from_guard_directory_snapshot(
        snapshot: GuardDirectorySnapshotV2,
        at_unix: Option<i64>,
    ) -> Result<Self, GuardDirectoryError> {
        if snapshot.version != 2 {
            return Err(GuardDirectoryError::UnsupportedVersion {
                version: snapshot.version,
            });
        }
        if snapshot.relays.is_empty() {
            return Err(GuardDirectoryError::EmptyDirectory);
        }
        let mut issuers: HashMap<[u8; 32], VerifiedGuardDirectoryIssuer> =
            HashMap::with_capacity(snapshot.issuers.len());
        for issuer in snapshot.issuers {
            let issuer_fingerprint_hex = hex::encode(issuer.fingerprint);
            let issuer_ed25519 = parse_guard_directory_issuer_ed25519_key(
                issuer_fingerprint_hex.clone(),
                &issuer.ed25519_public,
            )?;
            let computed =
                compute_issuer_fingerprint(&issuer.ed25519_public, &issuer.mldsa65_public)
                    .map_err(|source| GuardDirectoryError::IssuerFingerprintCompute {
                        fingerprint: issuer_fingerprint_hex.clone(),
                        source,
                    })?;
            if computed != issuer.fingerprint {
                return Err(GuardDirectoryError::IssuerFingerprintMismatch {
                    expected: issuer_fingerprint_hex,
                    computed: hex::encode(computed),
                });
            }
            if issuer.mldsa65_public.is_empty() {
                return Err(GuardDirectoryError::IssuerMissingMlDsa {
                    fingerprint: hex::encode(issuer.fingerprint),
                });
            }
            let fingerprint = issuer.fingerprint;
            if issuers
                .insert(
                    fingerprint,
                    VerifiedGuardDirectoryIssuer {
                        issuer,
                        ed25519_key: issuer_ed25519,
                    },
                )
                .is_some()
            {
                return Err(GuardDirectoryError::DuplicateIssuer {
                    fingerprint: hex::encode(fingerprint),
                });
            }
        }
        let mut entries = Vec::with_capacity(snapshot.relays.len());
        for entry in snapshot.relays {
            let bundle = RelayCertificateBundleV2::from_cbor(&entry.certificate)
                .map_err(|source| GuardDirectoryError::CertificateDecode { source })?;
            if bundle.certificate.directory_hash != snapshot.directory_hash {
                return Err(GuardDirectoryError::CertificateDirectoryHashMismatch {
                    expected: hex::encode(snapshot.directory_hash),
                    found: hex::encode(bundle.certificate.directory_hash),
                });
            }
            let issuer_fingerprint = bundle.certificate.issuer_fingerprint;
            let issuer = issuers.get(&issuer_fingerprint).ok_or_else(|| {
                GuardDirectoryError::CertificateUnknownIssuer {
                    fingerprint: hex::encode(issuer_fingerprint),
                }
            })?;
            let verified = if let Some(at_unix) = at_unix {
                bundle.verify_at(&issuer.ed25519_key, &issuer.issuer.mldsa65_public, at_unix)
            } else {
                bundle.verify_signatures(&issuer.ed25519_key, &issuer.issuer.mldsa65_public)
            };
            verified.map_err(|source| GuardDirectoryError::CertificateDecode { source })?;
            let mut endpoints = Vec::with_capacity(bundle.certificate.endpoints.len());
            for endpoint in &bundle.certificate.endpoints {
                let mut tags = Vec::with_capacity(endpoint.tags.len());
                for label in &endpoint.tags {
                    match EndpointTag::from_label(label) {
                        Ok(tag) => tags.push(tag),
                        Err(err) => {
                            return Err(GuardDirectoryError::InvalidEndpointTag {
                                relay: hex::encode(bundle.certificate.relay_id),
                                label: label.clone(),
                                reason: err.to_string(),
                            });
                        }
                    }
                }
                endpoints.push(Endpoint {
                    url: endpoint.quic_multiaddr.clone(),
                    priority: endpoint.priority,
                    tags,
                });
            }
            entries.push(RelayDescriptor {
                relay_id: bundle.certificate.relay_id,
                guard_weight: bundle.certificate.guard_weight,
                bandwidth_bytes_per_sec: bundle.certificate.bandwidth_bytes_per_sec,
                reputation_weight: bundle.certificate.reputation_weight,
                roles: RelayRoles {
                    entry: bundle.certificate.roles.entry,
                    middle: bundle.certificate.roles.middle,
                    exit: bundle.certificate.roles.exit,
                },
                endpoints,
                certificate: Some(bundle),
                path_metadata: PathMetadata::default(),
            });
        }
        Ok(Self {
            entries,
            authenticated_snapshot: at_unix.is_some(),
            directory_hash: Some(snapshot.directory_hash),
            published_at_unix: Some(snapshot.published_at_unix),
            valid_after_unix: Some(snapshot.valid_after_unix),
            valid_until_unix: Some(snapshot.valid_until_unix),
        })
    }
    #[cfg(test)]
    fn push(&mut self, descriptor: RelayDescriptor) {
        self.entries.push(descriptor);
    }
    /// Apply the relay bond policy to the directory, revoking exit roles that no longer satisfy it.
    ///
    /// Relays missing a bond ledger entry, using the wrong bond asset, or falling below the minimum
    /// exit requirement are demoted by clearing their exit flag. The function returns a list of
    /// demotions so callers can persist audit trails or surface telemetry.
    pub fn enforce_exit_bond_policy<'a, I>(
        &mut self,
        policy: &RelayBondPolicyV1,
        bonds: I,
    ) -> Vec<ExitDemotion>
    where
        I: IntoIterator<Item = (&'a RelayId, &'a RelayBondLedgerEntryV1)>,
    {
        let ledger: BTreeMap<[u8; 32], &RelayBondLedgerEntryV1> =
            bonds.into_iter().map(|(id, entry)| (*id, entry)).collect();
        let mut demotions = Vec::new();
        for descriptor in &mut self.entries {
            if !descriptor.roles.exit() {
                continue;
            }
            let Some(entry) = ledger.get(&descriptor.relay_id) else {
                descriptor.roles.disable_exit();
                demotions.push(ExitDemotion {
                    relay_id: descriptor.relay_id,
                    reason: ExitDemotionReason::MissingBond,
                });
                continue;
            };
            if !entry.exit_capable {
                descriptor.roles.disable_exit();
                demotions.push(ExitDemotion {
                    relay_id: descriptor.relay_id,
                    reason: ExitDemotionReason::ExitDisabledInLedger,
                });
                continue;
            }
            if entry.bond_asset_id != policy.bond_asset_id {
                descriptor.roles.disable_exit();
                demotions.push(ExitDemotion {
                    relay_id: descriptor.relay_id,
                    reason: ExitDemotionReason::BondAssetMismatch,
                });
                continue;
            }
            if !entry.meets_exit_minimum(policy) {
                descriptor.roles.disable_exit();
                demotions.push(ExitDemotion {
                    relay_id: descriptor.relay_id,
                    reason: ExitDemotionReason::BelowMinimum,
                });
            }
        }
        demotions
    }
}
/// Guard assignment with the pinned timestamp and endpoint metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuardRecord {
    /// Relay identifier selected as a guard.
    pub relay_id: [u8; 32],
    /// Unix timestamp (seconds) when the guard was first pinned.
    pub pinned_at_unix: u64,
    /// Endpoint used to build circuits through the guard.
    pub endpoint: Endpoint,
    /// Weighted bandwidth/reputation score advertised by the directory.
    pub guard_weight: u32,
    /// Sustained bandwidth advertised for the guard in bytes per second.
    pub bandwidth_bytes_per_sec: u64,
    /// Reputation or staking weight advertised for the guard.
    pub reputation_weight: u32,
    /// Relay certificate bundle if supplied when the guard was pinned.
    pub certificate: Option<RelayCertificateBundleV2>,
    /// Topology metadata used for path selection and diversity.
    pub path_metadata: PathMetadata,
}
/// Metadata distilled from a relay certificate for telemetry and weighting decisions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuardCertificateMetadata {
    /// Publication timestamp included in the certificate payload.
    pub published_at: i64,
    /// Certificate validity window start (inclusive, Unix seconds).
    pub valid_after: i64,
    /// Certificate validity window end (exclusive, Unix seconds).
    pub valid_until: i64,
    /// Advertised handshake suites ordered by preference.
    pub handshake_suites: Vec<HandshakeSuite>,
    /// Whether the authenticated certificate offers an NK2/NK3 PQ handshake suite.
    pub supports_pq_handshake: bool,
}
impl GuardCertificateMetadata {
    fn from_bundle(bundle: &RelayCertificateBundleV2) -> Self {
        Self {
            published_at: bundle.certificate.published_at,
            valid_after: bundle.certificate.valid_after,
            valid_until: bundle.certificate.valid_until,
            handshake_suites: bundle.certificate.handshake_suites.clone(),
            supports_pq_handshake: bundle.certificate.supports_pq_handshake(),
        }
    }
    fn handshake_labels(&self) -> Vec<&'static str> {
        self.handshake_suites
            .iter()
            .map(|suite| suite.label())
            .collect()
    }
}
impl GuardRecord {
    /// Return whether the cached authenticated certificate offers a PQ handshake suite.
    #[must_use]
    pub fn is_pq_capable(&self) -> bool {
        self.certificate
            .as_ref()
            .is_some_and(|bundle| bundle.certificate.supports_pq_handshake())
    }

    /// Returns the certificate bundle if cached for this guard.
    #[must_use]
    pub fn certificate(&self) -> Option<&RelayCertificateBundleV2> {
        self.certificate.as_ref()
    }
    /// Returns metadata distilled from the cached certificate, when available.
    #[must_use]
    pub fn certificate_metadata(&self) -> Option<GuardCertificateMetadata> {
        self.certificate
            .as_ref()
            .map(GuardCertificateMetadata::from_bundle)
    }
}
/// Symmetric key used to authenticate persisted guard caches.
pub struct GuardCacheKey([u8; 32]);
impl GuardCacheKey {
    /// Length of guard cache keys in bytes.
    pub const LENGTH: usize = 32;
    /// Construct a non-zero key from raw bytes.
    ///
    /// # Errors
    ///
    /// Returns an error when the key is all zero.
    pub fn from_bytes(bytes: [u8; 32]) -> Result<Self, GuardCacheKeyError> {
        if bytes.iter().all(|byte| *byte == 0) {
            return Err(GuardCacheKeyError::AllZero);
        }
        Ok(Self(bytes))
    }
    /// Parse a guard cache key from a hex string.
    pub fn from_hex(hex: &str) -> Result<Self, GuardCacheKeyError> {
        if hex.len() != Self::LENGTH * 2 {
            return Err(GuardCacheKeyError::InvalidLength {
                expected: Self::LENGTH * 2,
                actual: hex.len(),
            });
        }
        let mut bytes = [0u8; Self::LENGTH];
        hex::decode_to_slice(hex, &mut bytes).map_err(|_| GuardCacheKeyError::InvalidHex)?;
        if bytes.iter().all(|byte| *byte == 0) {
            return Err(GuardCacheKeyError::AllZero);
        }
        Ok(Self(bytes))
    }
    /// Expose the key bytes to this crate's authentication primitives.
    #[must_use]
    pub(crate) const fn expose_bytes_for_mac(&self) -> &[u8; 32] {
        &self.0
    }
}
impl Clone for GuardCacheKey {
    fn clone(&self) -> Self {
        Self(self.0)
    }
}
impl fmt::Debug for GuardCacheKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("GuardCacheKey(<redacted>)")
    }
}
impl Drop for GuardCacheKey {
    fn drop(&mut self) {
        self.0.fill(0);
        std::hint::black_box(&mut self.0);
    }
}
impl std::str::FromStr for GuardCacheKey {
    type Err = GuardCacheKeyError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::from_hex(value)
    }
}
/// Errors encountered while parsing guard cache keys.
#[derive(Debug, Error)]
pub enum GuardCacheKeyError {
    /// The supplied key did not decode from hex.
    #[error("guard cache key must contain exactly 64 hexadecimal characters")]
    InvalidHex,
    /// The supplied key did not have the expected length.
    #[error("guard cache key must be {expected} characters; got {actual}")]
    InvalidLength {
        /// Expected number of characters.
        expected: usize,
        /// Actual number of characters observed.
        actual: usize,
    },
    /// The supplied key contained no entropy.
    #[error("guard cache key must not be all zero")]
    AllZero,
}
/// Authentication tag persisted alongside guard caches.
#[derive(Debug, Clone, PartialEq, Eq)]
struct GuardCacheTag {
    nonce: [u8; CACHE_NONCE_LEN],
    mac: [u8; CACHE_TAG_LEN],
}
impl GuardCacheTag {
    fn generate(key: &GuardCacheKey, payload: &[u8]) -> Result<Self, GuardSetPersistenceError> {
        let mut rng = SysRng;
        Self::generate_with_rng(key, payload, &mut rng)
    }
    fn generate_with_rng<R: TryCryptoRng>(
        key: &GuardCacheKey,
        payload: &[u8],
        rng: &mut R,
    ) -> Result<Self, GuardSetPersistenceError> {
        let mut nonce = [0u8; CACHE_NONCE_LEN];
        rng.try_fill_bytes(&mut nonce)
            .map_err(|err| GuardSetPersistenceError::RandomBytes {
                operation: "generating guard cache tag nonce",
                message: err.to_string(),
            })?;
        let mut hasher = Blake3Hasher::new_keyed(key.expose_bytes_for_mac());
        hasher.update(CACHE_TAG_LABEL);
        hasher.update(&nonce);
        hasher.update(payload);
        let mac = hasher.finalize();
        let mut mac_bytes = [0u8; CACHE_TAG_LEN];
        mac_bytes.copy_from_slice(mac.as_bytes());
        Ok(Self {
            nonce,
            mac: mac_bytes,
        })
    }
    fn verify(&self, key: &GuardCacheKey, payload: &[u8]) -> bool {
        let mut hasher = Blake3Hasher::new_keyed(key.expose_bytes_for_mac());
        hasher.update(CACHE_TAG_LABEL);
        hasher.update(&self.nonce);
        hasher.update(payload);
        let mac = hasher.finalize();
        // `blake3::Hash` implements constant-time equality for 32-byte arrays.
        mac == self.mac
    }
    fn to_hex(&self) -> String {
        let mut buf = [0u8; CACHE_NONCE_LEN + CACHE_TAG_LEN];
        buf[..CACHE_NONCE_LEN].copy_from_slice(&self.nonce);
        buf[CACHE_NONCE_LEN..].copy_from_slice(&self.mac);
        hex::encode_upper(buf)
    }
    fn from_hex(hex: &str) -> Result<Self, GuardSetPersistenceError> {
        if hex.len() != (CACHE_NONCE_LEN + CACHE_TAG_LEN) * 2 {
            return Err(GuardSetPersistenceError::InvalidCacheTagLength {
                expected: (CACHE_NONCE_LEN + CACHE_TAG_LEN) * 2,
                actual: hex.len(),
            });
        }
        if !hex
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'A'..=b'F').contains(&byte))
        {
            return Err(GuardSetPersistenceError::InvalidCacheTagHex);
        }
        let mut bytes = [0u8; CACHE_NONCE_LEN + CACHE_TAG_LEN];
        hex::decode_to_slice(hex, &mut bytes)
            .map_err(|_| GuardSetPersistenceError::InvalidCacheTagHex)?;
        let mut nonce = [0u8; CACHE_NONCE_LEN];
        let mut mac = [0u8; CACHE_TAG_LEN];
        nonce.copy_from_slice(&bytes[..CACHE_NONCE_LEN]);
        mac.copy_from_slice(&bytes[CACHE_NONCE_LEN..]);
        Ok(Self { nonce, mac })
    }
}
/// Guard set persisted across client sessions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuardSet {
    guards: Vec<GuardRecord>,
}
impl GuardSet {
    /// Creates a new guard set with the supplied records.
    #[must_use]
    pub fn new(guards: Vec<GuardRecord>) -> Self {
        Self { guards }
    }
    /// Returns the guard entries in the set.
    #[must_use]
    pub fn guards(&self) -> &[GuardRecord] {
        &self.guards
    }
    /// Number of guards in the set.
    #[must_use]
    pub fn len(&self) -> usize {
        self.guards.len()
    }
    /// Returns `true` when the guard set is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.guards.is_empty()
    }
    /// Iterate over guard records.
    pub fn iter(&self) -> impl Iterator<Item = &GuardRecord> {
        self.guards.iter()
    }
    /// Serialise the guard set into a mandatory authenticated V8 envelope.
    ///
    /// # Errors
    ///
    /// Returns an error when the guard set exceeds first-release bounds,
    /// contains an invalid persisted field, cannot be encoded, or entropy for
    /// the authentication nonce is unavailable.
    pub fn encode_authenticated(
        &self,
        key: &GuardCacheKey,
    ) -> Result<Vec<u8>, GuardSetPersistenceError> {
        validate_guard_count(self.guards.len())?;
        let records: Vec<_> = self
            .guards
            .iter()
            .map(GuardRecordPersist::try_from)
            .collect::<Result<_, _>>()?;
        let mut relay_ids = HashSet::with_capacity(records.len());
        for record in records.iter().cloned() {
            let guard = GuardRecord::try_from(record)?;
            if !relay_ids.insert(guard.relay_id) {
                return Err(GuardSetPersistenceError::DuplicateRelay {
                    relay_id_hex: hex::encode(guard.relay_id),
                });
            }
        }
        let payload = GuardSetPayloadV8 { guards: records };
        let payload_bytes = to_bytes(&payload).map_err(GuardSetPersistenceError::Encode)?;
        if payload_bytes.len() > GUARD_CACHE_MAX_BYTES_V1 {
            return Err(GuardSetPersistenceError::Oversized {
                actual: payload_bytes.len(),
                maximum: GUARD_CACHE_MAX_BYTES_V1,
            });
        }
        let tag = GuardCacheTag::generate(key, &payload_bytes)?;
        let envelope = GuardSetEnvelopeV8 {
            version: GUARD_SET_VERSION,
            payload: payload_bytes,
            cache_tag_hex: tag.to_hex(),
        };
        let encoded = to_bytes(&envelope).map_err(GuardSetPersistenceError::Encode)?;
        if encoded.len() > GUARD_CACHE_MAX_BYTES_V1 {
            return Err(GuardSetPersistenceError::Oversized {
                actual: encoded.len(),
                maximum: GUARD_CACHE_MAX_BYTES_V1,
            });
        }
        Ok(encoded)
    }
    /// Authenticate and decode an exact V8 guard-cache envelope.
    ///
    /// The outer envelope is resource-bounded and canonicalised first. Its MAC
    /// is then verified in constant time before the inner guard vector is
    /// decoded or allocated.
    ///
    /// # Errors
    ///
    /// Returns an error for an oversized, non-canonical, unauthenticated, or
    /// malformed guard cache.
    pub fn decode_authenticated(
        bytes: &[u8],
        key: &GuardCacheKey,
    ) -> Result<Self, GuardSetPersistenceError> {
        if bytes.len() > GUARD_CACHE_MAX_BYTES_V1 {
            return Err(GuardSetPersistenceError::Oversized {
                actual: bytes.len(),
                maximum: GUARD_CACHE_MAX_BYTES_V1,
            });
        }
        let envelope: GuardSetEnvelopeV8 =
            decode_from_bytes_with_limits(bytes, GUARD_CACHE_OUTER_DECODE_LIMITS_V1)
                .map_err(GuardSetPersistenceError::Decode)?;
        if envelope.version != GUARD_SET_VERSION {
            return Err(GuardSetPersistenceError::UnsupportedVersion {
                version: envelope.version,
            });
        }
        let canonical = to_bytes(&envelope).map_err(GuardSetPersistenceError::Encode)?;
        if canonical != bytes {
            return Err(GuardSetPersistenceError::NonCanonical);
        }
        if envelope.payload.len() > GUARD_CACHE_MAX_BYTES_V1 {
            return Err(GuardSetPersistenceError::Oversized {
                actual: envelope.payload.len(),
                maximum: GUARD_CACHE_MAX_BYTES_V1,
            });
        }
        let tag = GuardCacheTag::from_hex(&envelope.cache_tag_hex)?;
        if !tag.verify(key, &envelope.payload) {
            return Err(GuardSetPersistenceError::InvalidCacheTag);
        }
        let payload: GuardSetPayloadV8 =
            decode_from_bytes_with_limits(&envelope.payload, GUARD_CACHE_INNER_DECODE_LIMITS_V1)
                .map_err(GuardSetPersistenceError::Decode)?;
        let canonical_payload = to_bytes(&payload).map_err(GuardSetPersistenceError::Encode)?;
        if canonical_payload != envelope.payload {
            return Err(GuardSetPersistenceError::NonCanonical);
        }
        validate_guard_count(payload.guards.len())?;
        let mut guards = Vec::with_capacity(payload.guards.len());
        let mut relay_ids = HashSet::with_capacity(payload.guards.len());
        for record in payload.guards {
            let guard = GuardRecord::try_from(record)?;
            if !relay_ids.insert(guard.relay_id) {
                return Err(GuardSetPersistenceError::DuplicateRelay {
                    relay_id_hex: hex::encode(guard.relay_id),
                });
            }
            guards.push(guard);
        }
        Ok(Self { guards })
    }
}
/// Controls how long guard assignments remain sticky.
#[derive(Debug, Clone, Copy)]
pub struct GuardRetention {
    retention_secs: NonZeroU64,
}
impl GuardRetention {
    /// Creates a new retention policy.
    #[must_use]
    pub const fn new(retention_secs: NonZeroU64) -> Self {
        Self { retention_secs }
    }
    /// Returns the retention window in seconds.
    #[must_use]
    pub fn as_secs(self) -> u64 {
        self.retention_secs.get()
    }
}
impl Default for GuardRetention {
    fn default() -> Self {
        Self {
            retention_secs: NonZeroU64::new(DEFAULT_RETENTION_SECS)
                .expect("default retention must be non-zero"),
        }
    }
}
fn guard_capability_score(
    descriptor: &RelayDescriptor,
    policy: AnonymityPolicy,
    pq_capable: bool,
) -> u128 {
    GuardCapabilityComponents::from_descriptor(descriptor, policy, pq_capable).score()
}
fn guard_pq_rank(policy: AnonymityPolicy, pq_capable: bool) -> u8 {
    if !pq_capable {
        return 0;
    }
    match policy {
        AnonymityPolicy::StrictPq => 3,
        AnonymityPolicy::MajorityPq => 2,
        AnonymityPolicy::GuardPq => 1,
    }
}
/// Deterministic guard selector that honours existing pins and retention policy.
#[derive(Debug, Clone)]
pub struct GuardSelector {
    desired_count: NonZeroUsize,
    retention: GuardRetention,
}
impl GuardSelector {
    /// Creates a selector targeting `desired_count` entry guards.
    #[must_use]
    pub fn new(desired_count: NonZeroUsize) -> Self {
        Self {
            desired_count,
            retention: GuardRetention::default(),
        }
    }
    /// Overrides the retention policy applied to guards.
    #[must_use]
    pub fn with_retention(mut self, retention: GuardRetention) -> Self {
        self.retention = retention;
        self
    }
    /// Returns the configured retention policy.
    #[must_use]
    pub fn retention(&self) -> GuardRetention {
        self.retention
    }
    /// Returns the desired guard count.
    #[must_use]
    pub fn desired_count(&self) -> NonZeroUsize {
        self.desired_count
    }
    /// Selects guards from an active directory, preserving existing pins when possible.
    ///
    /// # Errors
    ///
    /// Returns an error when a snapshot-backed directory is outside its
    /// advertised validity window.
    pub fn select(
        &self,
        directory: &RelayDirectory,
        existing: Option<&GuardSet>,
        now_unix: u64,
        policy: AnonymityPolicy,
    ) -> Result<GuardSet, RelayDirectoryValidityError> {
        directory.active_valid_until_at(now_unix)?;
        let mut selected = Vec::new();
        let mut selected_ids = Vec::<[u8; 32]>::new();
        let retention_secs = self.retention.as_secs();
        let max_count = self.desired_count.get();
        let pq_available = directory
            .entries()
            .iter()
            .filter(|descriptor| {
                descriptor.is_entry_guard() && descriptor.is_pq_capable_at(now_unix)
            })
            .count();
        let max_classical = allowed_classical(policy, max_count, pq_available);
        let mut selected_classical = 0usize;
        let mut used_asn: HashSet<u32> = HashSet::new();
        let mut used_regions: HashSet<String> = HashSet::new();
        if let Some(previous) = existing {
            let directory_map: BTreeMap<_, _> = directory
                .entries()
                .iter()
                .map(|descriptor| (descriptor.relay_id, descriptor))
                .collect();
            for record in previous.iter() {
                if selected.len() >= max_count {
                    break;
                }
                if record.pinned_at_unix > now_unix {
                    continue;
                }
                let age = now_unix.saturating_sub(record.pinned_at_unix);
                if age > retention_secs {
                    continue;
                }
                let descriptor = match directory_map.get(&record.relay_id) {
                    Some(descriptor) => *descriptor,
                    None => continue,
                };
                if !descriptor.is_entry_guard() {
                    continue;
                }
                if !descriptor_certificate_is_active(descriptor, now_unix) {
                    continue;
                }
                let endpoint = match descriptor.primary_endpoint() {
                    Some(endpoint) => endpoint,
                    None => continue,
                };
                if selected_ids.contains(&record.relay_id) {
                    continue;
                }
                let is_pq = descriptor.is_pq_capable_at(now_unix);
                if !is_pq && selected_classical >= max_classical {
                    continue;
                }
                if policy == AnonymityPolicy::StrictPq && !is_pq {
                    continue;
                }
                selected_ids.push(record.relay_id);
                let path_metadata = reconcile_path_metadata(descriptor, Some(record));
                record_path_usage(&path_metadata, &mut used_asn, &mut used_regions);
                selected.push(GuardRecord {
                    relay_id: record.relay_id,
                    pinned_at_unix: record.pinned_at_unix,
                    endpoint: endpoint.clone(),
                    guard_weight: descriptor.guard_weight,
                    bandwidth_bytes_per_sec: descriptor.bandwidth_bytes_per_sec,
                    reputation_weight: descriptor.reputation_weight,
                    certificate: descriptor.certificate().cloned(),
                    path_metadata,
                });
                if !is_pq {
                    selected_classical += 1;
                }
            }
        }
        if selected.len() >= max_count {
            emit_guard_selection_telemetry(&selected);
            return Ok(GuardSet::new(selected));
        }
        let mut candidates: Vec<_> = directory
            .entries()
            .iter()
            .filter(|descriptor| descriptor.is_entry_guard())
            .filter(|descriptor| !descriptor.endpoints.is_empty())
            .filter(|descriptor| descriptor_certificate_is_active(descriptor, now_unix))
            .map(|descriptor| {
                let pq_capable = descriptor.is_pq_capable_at(now_unix);
                GuardCandidate {
                    descriptor,
                    score: guard_capability_score(descriptor, policy, pq_capable),
                    pq_capable,
                }
            })
            .collect();
        candidates.sort_by(|left, right| {
            let left_path = &left.descriptor.path_metadata;
            let right_path = &right.descriptor.path_metadata;
            right_path
                .validator_lane
                .cmp(&left_path.validator_lane)
                .then_with(|| compare_rtt(left_path.avg_rtt_ms, right_path.avg_rtt_ms))
                .then_with(|| right.score.cmp(&left.score))
                .then_with(|| left.descriptor.relay_id.cmp(&right.descriptor.relay_id))
        });
        let mut diversity_end = candidates.len();
        for (idx, candidate) in candidates.iter().enumerate() {
            if selected.len() >= max_count {
                break;
            }
            let descriptor = candidate.descriptor;
            if selected_ids.contains(&descriptor.relay_id) {
                continue;
            }
            let allow_classical = selected_classical < max_classical;
            if !candidate.pq_capable && !allow_classical {
                continue;
            }
            let path_metadata = reconcile_path_metadata(descriptor, None);
            let asn_collision = path_metadata.asn.is_some_and(|asn| used_asn.contains(&asn));
            let region_collision = path_metadata
                .region
                .as_ref()
                .is_some_and(|region| used_regions.contains(region));
            if (asn_collision || region_collision)
                && has_diverse_future(
                    &candidates,
                    idx,
                    &mut diversity_end,
                    allow_classical,
                    &used_asn,
                    &used_regions,
                )
            {
                continue;
            }
            selected_ids.push(descriptor.relay_id);
            record_path_usage(&path_metadata, &mut used_asn, &mut used_regions);
            selected.push(GuardRecord {
                relay_id: descriptor.relay_id,
                pinned_at_unix: now_unix,
                endpoint: descriptor
                    .primary_endpoint()
                    .expect("candidate has an endpoint")
                    .clone(),
                guard_weight: descriptor.guard_weight,
                bandwidth_bytes_per_sec: descriptor.bandwidth_bytes_per_sec,
                reputation_weight: descriptor.reputation_weight,
                certificate: descriptor.certificate().cloned(),
                path_metadata,
            });
            if !candidate.pq_capable {
                selected_classical += 1;
            }
        }
        emit_guard_selection_telemetry(&selected);
        Ok(GuardSet::new(selected))
    }
}
fn is_certificate_valid_at(bundle: &RelayCertificateBundleV2, now_unix: u64) -> bool {
    let now_i64 = i64::try_from(now_unix).unwrap_or(i64::MAX);
    bundle.certificate.valid_after >= 0
        && bundle.certificate.valid_after < bundle.certificate.valid_until
        && bundle.certificate.valid_after <= now_i64
        && now_i64 < bundle.certificate.valid_until
}
fn emit_guard_selection_telemetry(guards: &[GuardRecord]) {
    for guard in guards {
        let relay_id_hex = hex::encode(guard.relay_id);
        let path = &guard.path_metadata;
        if let Some(metadata) = guard.certificate_metadata() {
            let handshake_joined = metadata.handshake_labels().join(",");
            info!(
                target: "telemetry::sorafs.guard",
                event = "guard_selected",
                relay_id = relay_id_hex.as_str(),
                certificate = true,
                published_at = metadata.published_at,
                valid_after = metadata.valid_after,
                valid_until = metadata.valid_until,
                supports_pq_handshake = metadata.supports_pq_handshake,
                handshake_suites = handshake_joined.as_str(),
                path_avg_rtt_ms = ?path.avg_rtt_ms,
                path_region = ?path.region,
                path_asn = ?path.asn,
                path_validator_lane = path.validator_lane,
            );
        } else {
            info!(
                target: "telemetry::sorafs.guard",
                event = "guard_selected",
                relay_id = relay_id_hex.as_str(),
                certificate = false,
                path_avg_rtt_ms = ?path.avg_rtt_ms,
                path_region = ?path.region,
                path_asn = ?path.asn,
                path_validator_lane = path.validator_lane,
            );
        }
    }
}
fn emit_circuit_build_telemetry(guard: &GuardRecord) {
    let relay_id_hex = hex::encode(guard.relay_id);
    if let Some(metadata) = guard.certificate_metadata() {
        let handshake_joined = metadata.handshake_labels().join(",");
        info!(
            target: "telemetry::sorafs.circuit",
            event = "circuit_build",
            relay_id = relay_id_hex.as_str(),
            certificate = true,
            published_at = metadata.published_at,
            valid_after = metadata.valid_after,
            valid_until = metadata.valid_until,
            supports_pq_handshake = metadata.supports_pq_handshake,
            handshake_suites = handshake_joined.as_str(),
            path_avg_rtt_ms = ?guard.path_metadata.avg_rtt_ms,
            path_region = ?guard.path_metadata.region,
            path_asn = ?guard.path_metadata.asn,
            path_validator_lane = guard.path_metadata.validator_lane,
        );
    } else {
        info!(
            target: "telemetry::sorafs.circuit",
            event = "circuit_build",
            relay_id = relay_id_hex.as_str(),
            certificate = false,
            path_avg_rtt_ms = ?guard.path_metadata.avg_rtt_ms,
            path_region = ?guard.path_metadata.region,
            path_asn = ?guard.path_metadata.asn,
            path_validator_lane = guard.path_metadata.validator_lane,
        );
    }
}
fn allowed_classical(policy: AnonymityPolicy, target: usize, pq_available: usize) -> usize {
    match policy {
        AnonymityPolicy::GuardPq | AnonymityPolicy::MajorityPq => {
            if pq_available == 0 {
                target
            } else {
                let capped_pq = pq_available.min(target);
                target.saturating_sub(capped_pq)
            }
        }
        AnonymityPolicy::StrictPq => 0,
    }
}
struct GuardCandidate<'a> {
    descriptor: &'a RelayDescriptor,
    score: u128,
    pq_capable: bool,
}
fn compare_rtt(left: Option<u32>, right: Option<u32>) -> Ordering {
    match (left, right) {
        (Some(lhs), Some(rhs)) => lhs.cmp(&rhs),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}
fn avoids_asn(descriptor: &RelayDescriptor, avoid_asn: &HashSet<u32>) -> bool {
    descriptor
        .path_metadata
        .asn
        .map(|asn| !avoid_asn.contains(&asn))
        .unwrap_or(true)
}
fn record_path_usage(
    metadata: &PathMetadata,
    used_asn: &mut HashSet<u32>,
    used_regions: &mut HashSet<String>,
) {
    if let Some(asn) = metadata.asn {
        used_asn.insert(asn);
    }
    if let Some(region) = metadata.region.as_ref()
        && !region.is_empty()
    {
        used_regions.insert(region.clone());
    }
}
fn has_diverse_future(
    candidates: &[GuardCandidate<'_>],
    current_index: usize,
    end: &mut usize,
    allow_classical: bool,
    used_asn: &HashSet<u32>,
    used_regions: &HashSet<String>,
) -> bool {
    // Used ASNs and regions only grow, and the classical budget only shrinks.
    // Once a tail candidate fails, no later query can use it. Keep the last
    // success for rechecking and discard each failed candidate at most once.
    while *end > current_index + 1 {
        let candidate = &candidates[*end - 1];
        let path = &candidate.descriptor.path_metadata;
        if (candidate.pq_capable || allow_classical)
            && (path.asn.is_some_and(|asn| !used_asn.contains(&asn))
                || path
                    .region
                    .as_ref()
                    .is_some_and(|region| !used_regions.contains(region)))
        {
            return true;
        }
        *end -= 1;
    }
    false
}
fn reconcile_path_metadata(
    descriptor: &RelayDescriptor,
    record: Option<&GuardRecord>,
) -> PathMetadata {
    let mut metadata = descriptor.path_metadata.clone();
    if metadata.avg_rtt_ms.is_none() {
        metadata.avg_rtt_ms = record.and_then(|guard| guard.path_metadata.avg_rtt_ms);
    }
    metadata.region = metadata
        .region
        .take()
        .map(|region| region.trim().to_string())
        .filter(|region| !region.is_empty())
        .or_else(|| {
            record
                .and_then(|guard| guard.path_metadata.region.clone())
                .map(|region| region.trim().to_string())
                .filter(|region| !region.is_empty())
        });
    if metadata.asn.is_none() {
        metadata.asn = record.and_then(|guard| guard.path_metadata.asn);
    }
    if !metadata.validator_lane {
        metadata.validator_lane = record
            .map(|guard| guard.path_metadata.validator_lane)
            .unwrap_or(false);
    }
    metadata
}
/// Errors surfaced when persisting guard sets.
#[derive(Debug, Error)]
pub enum GuardSetPersistenceError {
    /// Guard set encoding failed.
    #[error("failed to encode guard set: {0}")]
    Encode(norito::Error),
    /// Guard set decoding failed.
    #[error("failed to decode guard set: {0}")]
    Decode(norito::Error),
    /// Guard set version is unsupported.
    #[error("unsupported guard set version {version}")]
    UnsupportedVersion { version: u8 },
    /// Cache bytes exceeded the first-release resource envelope.
    #[error("guard cache is {actual} bytes; maximum is {maximum}")]
    Oversized {
        /// Observed encoded length.
        actual: usize,
        /// Maximum admitted encoded length.
        maximum: usize,
    },
    /// Cache contained too many sticky guards.
    #[error("guard cache contains {actual} guards; maximum is {maximum}")]
    TooManyGuards {
        /// Observed guard count.
        actual: usize,
        /// Maximum admitted guard count.
        maximum: usize,
    },
    /// Cache contained the same relay more than once.
    #[error("guard cache contains duplicate relay {relay_id_hex}")]
    DuplicateRelay {
        /// Duplicate relay identifier.
        relay_id_hex: String,
    },
    /// One persisted guard field failed strict admission.
    #[error("guard cache relay {relay_id_hex} has invalid {field}: {reason}")]
    InvalidRecord {
        /// Relay identifier for the malformed record.
        relay_id_hex: String,
        /// Field that failed validation.
        field: &'static str,
        /// Stable validation reason.
        reason: String,
    },
    /// Envelope bytes were not the canonical encoding of their decoded value.
    #[error("guard cache envelope is not canonically encoded")]
    NonCanonical,
    /// Guard cache tag validation failed.
    #[error("guard cache tag did not match encoded payload")]
    InvalidCacheTag,
    /// Guard cache tag contained invalid hex.
    #[error("guard cache tag must use canonical uppercase hexadecimal")]
    InvalidCacheTagHex,
    /// Guard cache tag length was unexpected.
    #[error("guard cache tag must be {expected} characters; got {actual}")]
    InvalidCacheTagLength {
        /// Expected number of characters.
        expected: usize,
        /// Actual number of characters received.
        actual: usize,
    },
    /// Random byte generation failed while persisting a guard set.
    #[error("random byte generation failed while {operation}: {message}")]
    RandomBytes {
        /// Operation that requested random bytes.
        operation: &'static str,
        /// Underlying RNG error message.
        message: String,
    },
}
#[derive(Debug, Clone, NoritoSerialize, NoritoDeserialize, norito::NoritoSchema)]
#[norito_schema(name = "sorafs_orchestrator::soranet::GuardSetEnvelopeV8")]
struct GuardSetEnvelopeV8 {
    version: u8,
    payload: Vec<u8>,
    cache_tag_hex: String,
}
#[derive(Debug, Clone, NoritoSerialize, NoritoDeserialize, norito::NoritoSchema)]
#[norito_schema(name = "sorafs_orchestrator::soranet::GuardSetPayloadV8")]
struct GuardSetPayloadV8 {
    guards: Vec<GuardRecordPersist>,
}
#[derive(Debug, Clone, NoritoSerialize, NoritoDeserialize)]
struct GuardRecordPersist {
    relay_id: [u8; 32],
    pinned_at_unix: u64,
    endpoint: GuardEndpointPersistV1,
    #[norito(default)]
    guard_weight: u32,
    #[norito(default)]
    bandwidth_bytes_per_sec: u64,
    #[norito(default)]
    reputation_weight: u32,
    #[norito(default)]
    certificate_base64: Option<String>,
    #[norito(default)]
    path_avg_rtt_ms: Option<u32>,
    #[norito(default)]
    path_region: Option<String>,
    #[norito(default)]
    path_asn: Option<u32>,
    #[norito(default)]
    path_validator_lane: bool,
}
#[derive(Debug, Clone, NoritoSerialize, NoritoDeserialize)]
struct GuardEndpointPersistV1 {
    url: String,
    priority: u8,
    #[norito(default)]
    tags: Vec<String>,
}
impl TryFrom<&GuardRecord> for GuardRecordPersist {
    type Error = GuardSetPersistenceError;

    fn try_from(record: &GuardRecord) -> Result<Self, Self::Error> {
        let certificate_base64 = record
            .certificate()
            .map(|bundle| {
                bundle
                    .try_to_cbor()
                    .map(|bytes| BASE64_STANDARD.encode(bytes))
                    .map_err(|error| GuardSetPersistenceError::InvalidRecord {
                        relay_id_hex: hex::encode(record.relay_id),
                        field: "certificate_base64",
                        reason: error.to_string(),
                    })
            })
            .transpose()?;
        Ok(Self {
            relay_id: record.relay_id,
            pinned_at_unix: record.pinned_at_unix,
            endpoint: GuardEndpointPersistV1 {
                url: record.endpoint.url.clone(),
                priority: record.endpoint.priority,
                tags: record
                    .endpoint
                    .tags
                    .iter()
                    .map(EndpointTag::as_label)
                    .map(str::to_owned)
                    .collect(),
            },
            guard_weight: record.guard_weight,
            bandwidth_bytes_per_sec: record.bandwidth_bytes_per_sec,
            reputation_weight: record.reputation_weight,
            certificate_base64,
            path_avg_rtt_ms: record.path_metadata.avg_rtt_ms,
            path_region: record.path_metadata.region.clone(),
            path_asn: record.path_metadata.asn,
            path_validator_lane: record.path_metadata.validator_lane,
        })
    }
}
impl TryFrom<GuardRecordPersist> for GuardRecord {
    type Error = GuardSetPersistenceError;

    fn try_from(persist: GuardRecordPersist) -> Result<Self, Self::Error> {
        let GuardRecordPersist {
            relay_id,
            pinned_at_unix,
            endpoint,
            guard_weight,
            bandwidth_bytes_per_sec,
            reputation_weight,
            certificate_base64,
            path_avg_rtt_ms,
            path_region,
            path_asn,
            path_validator_lane,
        } = persist;
        let relay_id_hex = hex::encode(relay_id);
        let invalid =
            |field: &'static str, reason: String| GuardSetPersistenceError::InvalidRecord {
                relay_id_hex: relay_id_hex.clone(),
                field,
                reason,
            };
        if relay_id.iter().all(|byte| *byte == 0) {
            return Err(invalid("relay_id", "must not be all zero".to_string()));
        }
        if endpoint.url.is_empty()
            || endpoint.url.len() > GUARD_CACHE_MAX_ENDPOINT_BYTES_V1
            || endpoint.url.trim() != endpoint.url
            || endpoint.url.chars().any(char::is_control)
        {
            return Err(invalid(
                "endpoint.url",
                format!(
                    "must be non-empty, canonical, control-free, and at most {GUARD_CACHE_MAX_ENDPOINT_BYTES_V1} bytes"
                ),
            ));
        }
        if endpoint.tags.len() > GUARD_CACHE_MAX_ENDPOINT_TAGS_V1 {
            return Err(invalid(
                "endpoint.tags",
                format!("must contain at most {GUARD_CACHE_MAX_ENDPOINT_TAGS_V1} entries"),
            ));
        }
        let mut tags = Vec::with_capacity(endpoint.tags.len());
        for label in endpoint.tags {
            if label.is_empty()
                || label.len() > GUARD_CACHE_MAX_ENDPOINT_TAG_BYTES_V1
                || label.trim() != label
            {
                return Err(invalid(
                    "endpoint.tags",
                    "labels must be non-empty, canonical, and within the first-release bound"
                        .to_string(),
                ));
            }
            let tag = EndpointTag::from_label(&label)
                .map_err(|error| invalid("endpoint.tags", error.to_string()))?;
            if tag.as_label() != label {
                return Err(invalid(
                    "endpoint.tags",
                    format!("tag `{label}` is not canonically encoded"),
                ));
            }
            if tags.contains(&tag) {
                return Err(invalid("endpoint.tags", format!("duplicate tag `{label}`")));
            }
            tags.push(tag);
        }
        let certificate = match certificate_base64 {
            Some(encoded) => {
                let maximum_encoded_len = SRC_V2_MAX_BUNDLE_BYTES.div_ceil(3) * 4;
                if encoded.is_empty() || encoded.len() > maximum_encoded_len {
                    return Err(invalid(
                        "certificate_base64",
                        format!(
                            "decoded certificate must not exceed {SRC_V2_MAX_BUNDLE_BYTES} bytes"
                        ),
                    ));
                }
                let bytes = BASE64_STANDARD
                    .decode(encoded.as_bytes())
                    .map_err(|error| invalid("certificate_base64", error.to_string()))?;
                if bytes.len() > SRC_V2_MAX_BUNDLE_BYTES
                    || BASE64_STANDARD.encode(&bytes) != encoded
                {
                    return Err(invalid(
                        "certificate_base64",
                        "must be a canonical bounded base64 bundle".to_string(),
                    ));
                }
                let bundle = RelayCertificateBundleV2::from_cbor(&bytes)
                    .map_err(|error| invalid("certificate_base64", error.to_string()))?;
                if bundle.certificate.relay_id != relay_id {
                    return Err(invalid(
                        "certificate_base64",
                        "certificate relay_id does not match the cache record".to_string(),
                    ));
                }
                if bundle.certificate.valid_after < 0
                    || bundle.certificate.valid_until <= bundle.certificate.valid_after
                {
                    return Err(invalid(
                        "certificate_base64",
                        "certificate validity window is malformed".to_string(),
                    ));
                }
                if !bundle
                    .certificate
                    .endpoints
                    .iter()
                    .any(|candidate| candidate.quic_multiaddr == endpoint.url)
                {
                    return Err(invalid(
                        "endpoint.url",
                        "endpoint is absent from the persisted certificate".to_string(),
                    ));
                }
                Some(bundle)
            }
            None => None,
        };
        let region = match path_region {
            Some(region) => {
                if region.is_empty()
                    || region.len() > GUARD_CACHE_MAX_REGION_BYTES_V1
                    || region.trim() != region
                    || region.chars().any(char::is_control)
                {
                    return Err(invalid(
                        "path_region",
                        "must be non-empty, canonical, control-free, and within the first-release bound"
                            .to_string(),
                    ));
                }
                Some(region)
            }
            None => None,
        };
        Ok(Self {
            relay_id,
            pinned_at_unix,
            endpoint: Endpoint {
                url: endpoint.url,
                priority: endpoint.priority,
                tags,
            },
            guard_weight,
            bandwidth_bytes_per_sec,
            reputation_weight,
            certificate,
            path_metadata: PathMetadata {
                avg_rtt_ms: path_avg_rtt_ms,
                region,
                asn: path_asn,
                validator_lane: path_validator_lane,
            },
        })
    }
}
fn validate_guard_count(count: usize) -> Result<(), GuardSetPersistenceError> {
    if count > GUARD_CACHE_MAX_GUARDS_V1 {
        return Err(GuardSetPersistenceError::TooManyGuards {
            actual: count,
            maximum: GUARD_CACHE_MAX_GUARDS_V1,
        });
    }
    Ok(())
}
/// Stable identifier allocated to each circuit managed by [`CircuitManager`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CircuitId(u64);
impl CircuitId {
    /// Construct a circuit identifier from a raw number.
    #[must_use]
    pub const fn from_raw(value: u64) -> Self {
        Self(value)
    }
    /// Returns the raw numeric identifier.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }
}
/// Relay descriptor retained within a circuit path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CircuitRelay {
    /// Relay identifier (descriptor hash).
    pub relay_id: [u8; 32],
    /// Endpoint preferred when building the hop.
    pub endpoint: Endpoint,
    /// Whether the relay advertises PQ-capable transport.
    pub pq_capable: bool,
}
#[derive(Debug, Clone)]
struct Circuit {
    id: CircuitId,
    guard: GuardRecord,
    entry_descriptor: RelayDescriptor,
    middle_descriptor: RelayDescriptor,
    exit_descriptor: RelayDescriptor,
    entry: CircuitRelay,
    middle: CircuitRelay,
    exit: CircuitRelay,
    policy: AnonymityPolicy,
    built_at_unix: u64,
    expires_at_unix: u64,
    latency: LatencyWindow,
}
impl Circuit {
    fn info(&self) -> CircuitInfo {
        CircuitInfo {
            id: self.id,
            built_at_unix: self.built_at_unix,
            expires_at_unix: self.expires_at_unix,
            entry_pinned_at_unix: self.guard.pinned_at_unix,
            entry: self.entry.clone(),
            middle: self.middle.clone(),
            exit: self.exit.clone(),
        }
    }
}
/// Snapshot of an active circuit exposed to callers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CircuitInfo {
    /// Circuit identifier.
    pub id: CircuitId,
    /// Unix timestamp when the circuit was established.
    pub built_at_unix: u64,
    /// Unix timestamp when the circuit should be renewed.
    pub expires_at_unix: u64,
    /// Unix timestamp when the entry guard was pinned.
    pub entry_pinned_at_unix: u64,
    /// Entry relay metadata.
    pub entry: CircuitRelay,
    /// Middle relay metadata.
    pub middle: CircuitRelay,
    /// Exit relay metadata.
    pub exit: CircuitRelay,
}
/// Reason why a circuit left the active set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CircuitRetirementReason {
    /// Circuit reached its configured TTL.
    Expired,
    /// Guard pin was removed from the guard set.
    EntryRemoved,
    /// Caller requested shutdown.
    ManualTeardown,
    /// Guard metadata changed and a new circuit replaced the previous one.
    MetadataChanged(CircuitRenewalReason),
    /// The authenticated directory no longer authorises every circuit hop.
    DirectoryChanged,
    /// The directory is no longer active at the refresh timestamp.
    DirectoryInvalid,
    /// The caller changed the anonymity policy applied to the circuit.
    PolicyChanged,
}
/// Reason why a circuit was renewed while the guard remained selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CircuitRenewalReason {
    /// Guard pin rotated (fresh retention window).
    GuardRotation,
    /// Guard endpoint changed.
    EndpointUpdated,
}
/// Aggregated latency data collected while the circuit was active.
#[derive(Debug, Clone, PartialEq)]
pub struct CircuitLatencySnapshot {
    /// Number of latency samples recorded.
    pub samples: u64,
    /// Average latency in milliseconds across the samples.
    pub average_ms: f64,
    /// Minimum latency observed in milliseconds.
    pub min_ms: u64,
    /// Maximum latency observed in milliseconds.
    pub max_ms: u64,
}
/// Historical entry describing a retired circuit.
#[derive(Debug, Clone, PartialEq)]
pub struct CircuitRotationRecord {
    /// Circuit metadata captured immediately before retirement.
    pub info: CircuitInfo,
    /// Unix timestamp when the circuit was retired.
    pub retired_at_unix: u64,
    /// Retirement reason.
    pub reason: CircuitRetirementReason,
    /// Latency snapshot gathered while the circuit was active.
    pub latency: Option<CircuitLatencySnapshot>,
}
/// Configuration applied to the circuit lifecycle manager.
#[derive(Debug, Clone)]
pub struct CircuitManagerConfig {
    circuit_ttl: Duration,
}
impl CircuitManagerConfig {
    /// Creates a configuration with the supplied circuit TTL.
    #[must_use]
    pub const fn new(circuit_ttl: Duration) -> Self {
        Self { circuit_ttl }
    }
    /// Returns the configured circuit TTL.
    #[must_use]
    pub const fn circuit_ttl(&self) -> Duration {
        self.circuit_ttl
    }
}
impl Default for CircuitManagerConfig {
    fn default() -> Self {
        Self {
            circuit_ttl: Duration::from_mins(15),
        }
    }
}
#[derive(Debug, Default, Clone)]
struct LatencyWindow {
    samples: u64,
    sum_ms: u128,
    min_ms: Option<u64>,
    max_ms: Option<u64>,
}
impl LatencyWindow {
    fn record(&mut self, latency: Duration) {
        let millis = latency.as_millis();
        self.samples = self.samples.saturating_add(1);
        self.sum_ms = self.sum_ms.saturating_add(millis);
        let millis_u64 = millis as u64;
        self.min_ms = Some(match self.min_ms {
            Some(current) => current.min(millis_u64),
            None => millis_u64,
        });
        self.max_ms = Some(match self.max_ms {
            Some(current) => current.max(millis_u64),
            None => millis_u64,
        });
    }
    fn snapshot(&self) -> Option<CircuitLatencySnapshot> {
        if self.samples == 0 {
            return None;
        }
        let average_ms = (self.sum_ms as f64) / (self.samples as f64);
        Some(CircuitLatencySnapshot {
            samples: self.samples,
            average_ms,
            min_ms: self.min_ms.expect("window min must exist"),
            max_ms: self.max_ms.expect("window max must exist"),
        })
    }
}
/// Errors raised by [`CircuitManager::refresh`].
#[derive(Debug, Error, PartialEq, Eq)]
pub enum CircuitManagerError {
    /// The relay directory is outside its advertised validity window.
    #[error(transparent)]
    DirectoryValidity(#[from] RelayDirectoryValidityError),
    /// Guard set was empty when attempting to refresh circuits.
    #[error("guard set is empty")]
    EmptyGuardSet,
    /// Guard entry did not contain a usable endpoint.
    #[error("guard {guard_id:?} missing endpoint")]
    MissingGuardEndpoint { guard_id: [u8; 32] },
    /// The selected guard is absent from, or inconsistent with, the current directory.
    #[error("guard {guard_id:?} is not authorised by the current relay directory")]
    GuardDirectoryMismatch { guard_id: [u8; 32] },
    /// The selected guard cannot satisfy the current anonymity policy.
    #[error("guard {guard_id:?} cannot satisfy anonymity policy {policy:?}")]
    AnonymityPolicyUnsatisfied {
        /// Guard identifier.
        guard_id: [u8; 32],
        /// Policy that could not be satisfied.
        policy: AnonymityPolicy,
    },
    /// No viable middle relay was found for the provided guard.
    #[error("no viable middle relay found for guard {guard_id:?}")]
    NoMiddleRelay { guard_id: [u8; 32] },
    /// No viable exit relay was found for the provided guard.
    #[error("no viable exit relay found for guard {guard_id:?}")]
    NoExitRelay { guard_id: [u8; 32] },
    /// No unused circuit identifier remains.
    #[error("circuit identifier space exhausted")]
    CircuitIdExhausted,
}
/// Event emitted while refreshing circuits.
#[derive(Debug, Clone, PartialEq)]
pub enum CircuitEvent {
    /// New circuit became active.
    Built { info: CircuitInfo },
    /// Circuit was retired.
    Retired { record: CircuitRotationRecord },
}
/// Lifecycle manager that keeps SoraNet circuits aligned with the guard set.
#[derive(Debug)]
pub struct CircuitManager {
    config: CircuitManagerConfig,
    circuits: Vec<Circuit>,
    rotation_history: Vec<CircuitRotationRecord>,
    next_circuit_id: u64,
}
impl CircuitManager {
    /// Creates a new circuit manager.
    #[must_use]
    pub fn new(config: CircuitManagerConfig) -> Self {
        Self {
            config,
            circuits: Vec::new(),
            rotation_history: Vec::new(),
            next_circuit_id: 1,
        }
    }
    /// Returns the configuration currently in use.
    #[must_use]
    pub const fn config(&self) -> &CircuitManagerConfig {
        &self.config
    }
    /// Returns the active circuits.
    #[must_use]
    pub fn active_circuits(&self) -> Vec<CircuitInfo> {
        let mut infos: Vec<_> = self.circuits.iter().map(Circuit::info).collect();
        infos.sort_by_key(|left| left.entry.relay_id);
        infos
    }
    /// Returns the recorded rotation history.
    #[must_use]
    pub fn rotation_history(&self) -> &[CircuitRotationRecord] {
        &self.rotation_history
    }
    /// Records a latency sample for the specified circuit.
    ///
    /// Returns `true` when the circuit exists and the sample was recorded.
    pub fn record_latency(&mut self, circuit_id: CircuitId, latency: Duration) -> bool {
        if let Some(circuit) = self.circuits.iter_mut().find(|c| c.id == circuit_id) {
            circuit.latency.record(latency);
            return true;
        }
        false
    }
    /// Refreshes the active circuit set so it matches the guard set.
    ///
    /// Expired circuits are rotated out, new guards trigger fresh circuits, and telemetry snapshots
    /// are captured for retired paths. Returns lifecycle events describing the performed actions.
    pub fn refresh(
        &mut self,
        directory: &RelayDirectory,
        guard_set: &GuardSet,
        now_unix: u64,
        policy: AnonymityPolicy,
    ) -> Result<Vec<CircuitEvent>, CircuitManagerError> {
        let directory_valid_until = match directory.active_valid_until_at(now_unix) {
            Ok(valid_until) => valid_until,
            Err(error) => {
                let drained: Vec<_> = std::mem::take(&mut self.circuits);
                for circuit in drained {
                    self.record_retirement(
                        circuit,
                        now_unix,
                        CircuitRetirementReason::DirectoryInvalid,
                    );
                }
                return Err(error.into());
            }
        };
        if guard_set.is_empty() {
            return Err(CircuitManagerError::EmptyGuardSet);
        }
        let mut events = Vec::new();
        let guard_map: HashMap<[u8; 32], &GuardRecord> = guard_set
            .iter()
            .map(|record| (record.relay_id, record))
            .collect();
        let drained: Vec<_> = std::mem::take(&mut self.circuits);
        let mut retained = Vec::with_capacity(drained.len());
        for mut circuit in drained {
            if let Some(valid_until) = directory_valid_until {
                circuit.expires_at_unix = circuit.expires_at_unix.min(valid_until);
            }
            let guard_id = circuit.guard.relay_id;
            let Some(updated_guard) = guard_map.get(&guard_id) else {
                let record = self.record_retirement(
                    circuit,
                    now_unix,
                    CircuitRetirementReason::EntryRemoved,
                );
                events.push(CircuitEvent::Retired { record });
                continue;
            };
            if now_unix >= circuit.expires_at_unix {
                let record =
                    self.record_retirement(circuit, now_unix, CircuitRetirementReason::Expired);
                events.push(CircuitEvent::Retired { record });
                continue;
            }
            if circuit.policy != policy {
                let record = self.record_retirement(
                    circuit,
                    now_unix,
                    CircuitRetirementReason::PolicyChanged,
                );
                events.push(CircuitEvent::Retired { record });
                continue;
            }
            if !circuit_is_authorised_by_directory(&circuit, directory, now_unix)
                || !guard_matches_entry_descriptor(
                    updated_guard,
                    &circuit.entry_descriptor,
                    now_unix,
                )
            {
                let record = self.record_retirement(
                    circuit,
                    now_unix,
                    CircuitRetirementReason::DirectoryChanged,
                );
                events.push(CircuitEvent::Retired { record });
                continue;
            }
            let endpoint_changed = updated_guard.endpoint != circuit.guard.endpoint;
            let pinned_newer = updated_guard.pinned_at_unix > circuit.guard.pinned_at_unix;
            let renewal_reason = if endpoint_changed {
                Some(CircuitRenewalReason::EndpointUpdated)
            } else if pinned_newer {
                Some(CircuitRenewalReason::GuardRotation)
            } else {
                None
            };
            if let Some(reason) = renewal_reason {
                let record = self.record_retirement(
                    circuit,
                    now_unix,
                    CircuitRetirementReason::MetadataChanged(reason),
                );
                events.push(CircuitEvent::Retired { record });
                continue;
            }
            circuit.guard = (*updated_guard).clone();
            circuit.entry.endpoint = circuit.guard.endpoint.clone();
            circuit.entry.pq_capable = circuit.guard.is_pq_capable();
            retained.push(circuit);
        }
        self.circuits = retained;
        for guard in guard_set.iter() {
            if self
                .circuits
                .iter()
                .any(|circuit| circuit.guard.relay_id == guard.relay_id)
            {
                continue;
            }
            let circuit = self.build_circuit(directory, guard, now_unix, policy)?;
            let info = circuit.info();
            events.push(CircuitEvent::Built { info: info.clone() });
            self.circuits.push(circuit);
        }
        self.circuits.sort_by_key(|left| left.entry.relay_id);
        Ok(events)
    }
    /// Tears down every active circuit, returning the recorded rotation results.
    pub fn teardown_all(&mut self, now_unix: u64) -> Vec<CircuitRotationRecord> {
        let drained: Vec<_> = std::mem::take(&mut self.circuits);
        let mut records = Vec::with_capacity(drained.len());
        for circuit in drained {
            let record =
                self.record_retirement(circuit, now_unix, CircuitRetirementReason::ManualTeardown);
            records.push(record);
        }
        records
    }
    fn build_circuit(
        &mut self,
        directory: &RelayDirectory,
        guard: &GuardRecord,
        now_unix: u64,
        policy: AnonymityPolicy,
    ) -> Result<Circuit, CircuitManagerError> {
        let directory_valid_until = directory.active_valid_until_at(now_unix)?;
        let endpoint = guard.endpoint.clone();
        if endpoint.url.is_empty() {
            return Err(CircuitManagerError::MissingGuardEndpoint {
                guard_id: guard.relay_id,
            });
        }
        let entry_descriptor = directory
            .entries()
            .iter()
            .find(|descriptor| descriptor.relay_id == guard.relay_id)
            .filter(|descriptor| descriptor.is_entry_guard())
            .filter(|descriptor| descriptor.primary_endpoint().is_some())
            .filter(|descriptor| descriptor_certificate_is_active(descriptor, now_unix))
            .ok_or(CircuitManagerError::GuardDirectoryMismatch {
                guard_id: guard.relay_id,
            })?;
        if !guard_matches_entry_descriptor(guard, entry_descriptor, now_unix) {
            return Err(CircuitManagerError::GuardDirectoryMismatch {
                guard_id: guard.relay_id,
            });
        }
        if matches!(policy, AnonymityPolicy::StrictPq)
            && !entry_descriptor.is_pq_capable_at(now_unix)
        {
            return Err(CircuitManagerError::AnonymityPolicyUnsatisfied {
                guard_id: guard.relay_id,
                policy,
            });
        }
        let mut avoid_asn: HashSet<u32> = HashSet::new();
        if let Some(asn) = guard.path_metadata.asn {
            avoid_asn.insert(asn);
        }
        let middle_descriptor = select_relay(
            directory,
            |descriptor| descriptor.roles.middle && descriptor.relay_id != guard.relay_id,
            now_unix,
            policy,
            &avoid_asn,
        )
        .ok_or(CircuitManagerError::NoMiddleRelay {
            guard_id: guard.relay_id,
        })?;
        if let Some(asn) = middle_descriptor.path_metadata.asn {
            avoid_asn.insert(asn);
        }
        let exit_descriptor = select_relay(
            directory,
            |descriptor| {
                descriptor.roles.exit()
                    && descriptor.relay_id != guard.relay_id
                    && descriptor.relay_id != middle_descriptor.relay_id
            },
            now_unix,
            policy,
            &avoid_asn,
        )
        .ok_or(CircuitManagerError::NoExitRelay {
            guard_id: guard.relay_id,
        })?;
        let entry = CircuitRelay {
            relay_id: guard.relay_id,
            endpoint,
            pq_capable: guard.is_pq_capable(),
        };
        let middle = descriptor_to_circuit_relay(middle_descriptor, None, now_unix);
        let exit =
            descriptor_to_circuit_relay(exit_descriptor, Some(EndpointTag::NoritoStream), now_unix);
        let next_circuit_id = self
            .next_circuit_id
            .checked_add(1)
            .ok_or(CircuitManagerError::CircuitIdExhausted)?;
        let id = CircuitId(self.next_circuit_id);
        self.next_circuit_id = next_circuit_id;
        let ttl_secs = self.config.circuit_ttl.as_secs();
        let mut expires_at_unix = now_unix.saturating_add(ttl_secs);
        if let Some(valid_until) = directory_valid_until {
            expires_at_unix = expires_at_unix.min(valid_until);
        }
        let circuit = Circuit {
            id,
            guard: guard.clone(),
            entry_descriptor: entry_descriptor.clone(),
            middle_descriptor: middle_descriptor.clone(),
            exit_descriptor: exit_descriptor.clone(),
            entry,
            middle,
            exit,
            policy,
            built_at_unix: now_unix,
            expires_at_unix,
            latency: LatencyWindow::default(),
        };
        emit_circuit_build_telemetry(&circuit.guard);
        Ok(circuit)
    }
    fn record_retirement(
        &mut self,
        circuit: Circuit,
        retired_at_unix: u64,
        reason: CircuitRetirementReason,
    ) -> CircuitRotationRecord {
        let info = circuit.info();
        let latency = circuit.latency.snapshot();
        let record = CircuitRotationRecord {
            info,
            retired_at_unix,
            reason,
            latency,
        };
        self.rotation_history.push(record.clone());
        record
    }
}
fn descriptor_certificate_is_active(descriptor: &RelayDescriptor, now_unix: u64) -> bool {
    descriptor
        .certificate()
        .is_none_or(|bundle| is_certificate_valid_at(bundle, now_unix))
}
fn guard_matches_entry_descriptor(
    guard: &GuardRecord,
    descriptor: &RelayDescriptor,
    now_unix: u64,
) -> bool {
    descriptor.relay_id == guard.relay_id
        && descriptor.is_entry_guard()
        && descriptor_certificate_is_active(descriptor, now_unix)
        && descriptor.primary_endpoint() == Some(&guard.endpoint)
        && descriptor.certificate() == guard.certificate()
}
fn circuit_is_authorised_by_directory(
    circuit: &Circuit,
    directory: &RelayDirectory,
    now_unix: u64,
) -> bool {
    let descriptor = |relay_id| {
        directory
            .entries()
            .iter()
            .find(|descriptor| descriptor.relay_id == relay_id)
    };
    let Some(entry) = descriptor(circuit.entry.relay_id) else {
        return false;
    };
    let Some(middle) = descriptor(circuit.middle.relay_id) else {
        return false;
    };
    let Some(exit) = descriptor(circuit.exit.relay_id) else {
        return false;
    };
    if entry != &circuit.entry_descriptor
        || middle != &circuit.middle_descriptor
        || exit != &circuit.exit_descriptor
        || !entry.is_entry_guard()
        || !middle.roles.middle
        || !exit.roles.exit()
        || !descriptor_certificate_is_active(entry, now_unix)
        || !descriptor_certificate_is_active(middle, now_unix)
        || !descriptor_certificate_is_active(exit, now_unix)
    {
        return false;
    }
    let Some(entry_endpoint) = entry.primary_endpoint() else {
        return false;
    };
    let Some(middle_endpoint) = middle.preferred_endpoint(None) else {
        return false;
    };
    let Some(exit_endpoint) = exit.preferred_endpoint(Some(EndpointTag::NoritoStream)) else {
        return false;
    };
    if entry_endpoint != &circuit.entry.endpoint
        || middle_endpoint != &circuit.middle.endpoint
        || exit_endpoint != &circuit.exit.endpoint
        || entry.is_pq_capable_at(now_unix) != circuit.entry.pq_capable
        || middle.is_pq_capable_at(now_unix) != circuit.middle.pq_capable
        || exit.is_pq_capable_at(now_unix) != circuit.exit.pq_capable
    {
        return false;
    }
    !matches!(circuit.policy, AnonymityPolicy::StrictPq)
        || (circuit.entry.pq_capable && circuit.middle.pq_capable && circuit.exit.pq_capable)
}
fn descriptor_to_circuit_relay(
    descriptor: &RelayDescriptor,
    preferred_tag: Option<EndpointTag>,
    now_unix: u64,
) -> CircuitRelay {
    CircuitRelay {
        relay_id: descriptor.relay_id,
        endpoint: descriptor
            .preferred_endpoint(preferred_tag)
            .cloned()
            .expect("descriptor should expose primary endpoint"),
        pq_capable: descriptor.is_pq_capable_at(now_unix),
    }
}
fn select_relay<'a>(
    directory: &'a RelayDirectory,
    predicate: impl Fn(&'a RelayDescriptor) -> bool,
    now_unix: u64,
    policy: AnonymityPolicy,
    avoid_asn: &HashSet<u32>,
) -> Option<&'a RelayDescriptor> {
    directory.active_valid_until_at(now_unix).ok()?;
    directory
        .entries()
        .iter()
        .filter(|descriptor| predicate(descriptor))
        .filter(|descriptor| !descriptor.endpoints.is_empty())
        .filter(|descriptor| descriptor_certificate_is_active(descriptor, now_unix))
        .filter_map(|descriptor| {
            let pq_capable = descriptor.is_pq_capable();
            if matches!(policy, AnonymityPolicy::StrictPq) && !pq_capable {
                return None;
            }
            let path = &descriptor.path_metadata;
            let rank = (
                !path.validator_lane,
                !avoids_asn(descriptor, avoid_asn),
                // An unknown RTT ranks after every advertised u32 value.
                path.avg_rtt_ms.map_or(u64::MAX, u64::from),
                !pq_capable,
                Reverse(descriptor.guard_weight),
                &descriptor.relay_id,
            );
            Some((rank, descriptor))
        })
        .min_by(|(left, _), (right, _)| left.cmp(right))
        .map(|(_, descriptor)| descriptor)
}
#[cfg(test)]
mod tests {
    mod selection_benchmark;

    use super::*;
    use ed25519_dalek::SigningKey;
    use iroha_crypto::soranet::{
        certificate::{
            CapabilityToggle, RelayCapabilityFlagsV1, RelayCertificateBundleV2,
            RelayCertificateSignaturesV2, RelayCertificateV2, RelayEndpointV2, RelayRolesV2,
        },
        directory::{GuardDirectoryRelayEntryV2, compute_snapshot_digest},
        handshake::HandshakeSuite,
    };
    use iroha_data_model::{
        asset::AssetDefinitionId,
        soranet::prelude::{RelayBondLedgerEntryV1, RelayBondPolicyV1},
    };
    use iroha_model_base::domain::DomainId;
    use iroha_model_base::name::Name;
    use iroha_primitives::numeric::Quantity;
    use rand::rand_core::TryRng;
    use rand::{Rng, SeedableRng, rngs::StdRng};
    use soranet_pq::{MlDsaSuite, generate_mldsa_keypair_from_os as generate_mldsa_keypair};
    use std::{
        collections::{BTreeMap, BTreeSet},
        str::FromStr,
        time::Duration,
    };
    const ED25519_SMALL_ORDER_POINT: [u8; 32] = [
        1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0,
    ];
    const ED25519_NONCANONICAL_IDENTITY: [u8; 32] = [
        0xee, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0x7f,
    ];
    struct FailingTryRng;
    #[derive(Debug)]
    struct FailingTryRngError;
    impl std::error::Error for FailingTryRngError {}
    impl fmt::Display for FailingTryRngError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("failing guard cache RNG")
        }
    }
    impl TryRng for FailingTryRng {
        type Error = FailingTryRngError;
        fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
            Err(FailingTryRngError)
        }
        fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
            Err(FailingTryRngError)
        }
        fn try_fill_bytes(&mut self, _dst: &mut [u8]) -> Result<(), Self::Error> {
            Err(FailingTryRngError)
        }
    }
    impl TryCryptoRng for FailingTryRng {}
    fn build_directory_snapshot(
        directory_hash: [u8; 32],
    ) -> (GuardDirectorySnapshotV2, RelayCertificateBundleV2) {
        let mut rng = StdRng::seed_from_u64(0xC0FFEE);
        let mut ed_seed = [0u8; 32];
        rng.fill_bytes(&mut ed_seed);
        let ed_signing_key = SigningKey::from_bytes(&ed_seed);
        let ed_public = Ed25519VerifyingKey::from(&ed_signing_key).to_bytes();
        let mldsa_keys = generate_mldsa_keypair(MlDsaSuite::MlDsa65)
            .expect("ML-DSA keypair generation should succeed");
        let fingerprint = compute_issuer_fingerprint(&ed_public, mldsa_keys.public_key())
            .expect("sample issuer fingerprint should compute");
        let certificate = RelayCertificateV2 {
            relay_id: ed_public,
            identity_ed25519: ed_public,
            identity_mldsa65: vec![0x44; 1952],
            descriptor_commit: [0x22; 32],
            roles: RelayRolesV2 {
                entry: true,
                middle: true,
                exit: false,
            },
            guard_weight: 180,
            bandwidth_bytes_per_sec: 2_500_000,
            reputation_weight: 90,
            endpoints: vec![RelayEndpointV2 {
                quic_multiaddr: "/dns/relay.v2.example/udp/443/quic".to_string(),
                tls_server_name: "relay.v2.example".to_string(),
                tls_spki_sha256: [0xA5; 32],
                priority: 0,
                tags: vec![EndpointTag::NoritoStream.as_label().to_string()],
            }],
            capability_flags: RelayCapabilityFlagsV1::new(
                CapabilityToggle::Enabled,
                CapabilityToggle::Disabled,
                CapabilityToggle::Enabled,
                CapabilityToggle::Disabled,
            ),
            handshake_suites: vec![
                HandshakeSuite::Nk3PqForwardSecure,
                HandshakeSuite::Nk2Hybrid,
            ],
            published_at: 1_734_000_000,
            valid_after: 1_734_000_000,
            valid_until: 1_734_086_400,
            directory_hash,
            issuer_fingerprint: fingerprint,
        };
        let published_at = certificate.published_at;
        let valid_after = certificate.valid_after;
        let valid_until = certificate.valid_until;
        let bundle = certificate
            .issue(&ed_signing_key, mldsa_keys.secret_key())
            .expect("certificate issuance");
        let snapshot = GuardDirectorySnapshotV2 {
            version: 2,
            directory_hash,
            published_at_unix: published_at,
            valid_after_unix: valid_after,
            valid_until_unix: valid_until,
            issuers: vec![GuardDirectoryIssuerV1 {
                fingerprint,
                ed25519_public: ed_public,
                mldsa65_public: mldsa_keys.public_key().to_vec(),
            }],
            relays: vec![GuardDirectoryRelayEntryV2 {
                certificate: bundle
                    .try_to_cbor()
                    .expect("sample relay bundle should encode"),
            }],
        };
        (snapshot, bundle)
    }
    #[test]
    fn guard_directory_decodes_snapshot_v2() {
        let directory_hash = [0xAB; 32];
        let (snapshot, bundle) = build_directory_snapshot(directory_hash);
        let bytes = to_bytes(&snapshot).expect("encode snapshot");
        let directory =
            RelayDirectory::inspect_guard_directory_bytes(&bytes).expect("decode guard directory");
        assert_eq!(directory.directory_hash(), Some(directory_hash));
        assert_eq!(directory.published_at(), Some(snapshot.published_at_unix));
        assert_eq!(directory.valid_after(), Some(snapshot.valid_after_unix));
        assert_eq!(directory.valid_until(), Some(snapshot.valid_until_unix));
        let descriptor = directory.entries().first().expect("descriptor");
        assert_eq!(descriptor.relay_id, bundle.certificate.relay_id);
        assert_eq!(descriptor.guard_weight, bundle.certificate.guard_weight);
        assert!(descriptor.is_entry_guard());
        assert!(descriptor.is_pq_capable());
        assert_eq!(
            descriptor.certificate_validity(),
            Some((
                bundle.certificate.valid_after,
                bundle.certificate.valid_until
            ))
        );
        assert!(descriptor.certificate().is_some());
        let selector = GuardSelector::new(NonZeroUsize::new(1).expect("non-zero"));
        assert!(matches!(
            selector.select(
                &directory,
                None,
                u64::try_from(snapshot.valid_after_unix).expect("fixture timestamp fits u64"),
                AnonymityPolicy::GuardPq,
            ),
            Err(RelayDirectoryValidityError::Unauthenticated)
        ));
    }
    #[test]
    fn guard_directory_runtime_load_requires_exact_digest_and_current_window() {
        let directory_hash = [0xAB; 32];
        let (snapshot, _) = build_directory_snapshot(directory_hash);
        let bytes = to_bytes(&snapshot).expect("encode snapshot");
        let digest = compute_snapshot_digest(&bytes);
        RelayDirectory::from_guard_directory_bytes_at(&bytes, digest, snapshot.valid_after_unix)
            .expect("pinned active snapshot should load");
        let digest_err = RelayDirectory::from_guard_directory_bytes_at(
            &bytes,
            [0xEE; 32],
            snapshot.valid_after_unix,
        )
        .expect_err("untrusted snapshot digest must fail");
        assert!(digest_err.to_string().contains("digest mismatch"));
        let expired = RelayDirectory::from_guard_directory_bytes_at(
            &bytes,
            digest,
            snapshot.valid_until_unix,
        )
        .expect_err("expired snapshot must fail");
        assert!(expired.to_string().contains("expired"));
    }
    #[test]
    fn guard_directory_detects_hash_mismatch() {
        let (mut snapshot, _) = build_directory_snapshot([0xAA; 32]);
        snapshot.directory_hash = [0xBB; 32];
        let bytes = to_bytes(&snapshot).expect("encode snapshot");
        let err = RelayDirectory::inspect_guard_directory_bytes(&bytes)
            .expect_err("hash mismatch expected");
        match err {
            GuardDirectoryError::CertificateDirectoryHashMismatch { .. } => {}
            GuardDirectoryError::Decode { source } => {
                let message = source.to_string();
                assert!(
                    message.contains("directory_hash"),
                    "unexpected decode error: {message}"
                );
            }
            other => panic!("unexpected guard directory error: {other:?}"),
        }
    }
    #[test]
    fn guard_directory_rejects_all_zero_issuer_ed25519_key_material() {
        let (mut snapshot, _) = build_directory_snapshot([0xAA; 32]);
        snapshot.issuers[0].ed25519_public = [0u8; 32];
        snapshot.issuers[0].fingerprint = [0xEE; 32];
        let err = RelayDirectory::from_guard_directory_snapshot(snapshot, None)
            .expect_err("all-zero issuer Ed25519 key should fail before certificate verification");
        match err {
            GuardDirectoryError::InvalidIssuerEd25519KeyMaterial { reason, .. } => {
                assert!(
                    reason.contains("all zero"),
                    "unexpected invalid key material reason: {reason}"
                );
            }
            other => panic!("unexpected guard directory error: {other:?}"),
        }
    }
    #[test]
    fn guard_directory_rejects_noncanonical_or_small_order_issuer_ed25519_key_material() {
        for (public_key, expected_reason) in [
            (ED25519_SMALL_ORDER_POINT, "small-order"),
            (ED25519_NONCANONICAL_IDENTITY, "canonical"),
        ] {
            let (mut snapshot, _) = build_directory_snapshot([0xAA; 32]);
            snapshot.issuers[0].ed25519_public = public_key;
            snapshot.issuers[0].fingerprint = [0xEE; 32];
            let err = RelayDirectory::from_guard_directory_snapshot(snapshot, None).expect_err(
                "invalid issuer Ed25519 key should fail before certificate verification",
            );
            match err {
                GuardDirectoryError::InvalidIssuerEd25519KeyMaterial { reason, .. } => {
                    assert!(
                        reason.contains(expected_reason),
                        "unexpected invalid key material reason for {expected_reason}: {reason}"
                    );
                }
                other => panic!("unexpected guard directory error: {other:?}"),
            }
        }
    }
    fn relay_id(byte: u8) -> [u8; 32] {
        [byte; 32]
    }
    fn pq_test_bundle(relay_id: [u8; 32]) -> RelayCertificateBundleV2 {
        RelayCertificateBundleV2 {
            certificate: RelayCertificateV2 {
                relay_id,
                identity_ed25519: relay_id,
                identity_mldsa65: vec![0x44; MlDsaSuite::MlDsa65.public_key_len()],
                descriptor_commit: [0x22; 32],
                roles: RelayRolesV2 {
                    entry: true,
                    middle: true,
                    exit: true,
                },
                guard_weight: 100,
                bandwidth_bytes_per_sec: 1_000_000,
                reputation_weight: 100,
                endpoints: vec![RelayEndpointV2 {
                    quic_multiaddr: "/dns/test-relay.example/udp/443/quic".to_owned(),
                    tls_server_name: "test-relay.example".to_owned(),
                    tls_spki_sha256: [0xA5; 32],
                    priority: 0,
                    tags: Vec::new(),
                }],
                capability_flags: RelayCapabilityFlagsV1::default(),
                handshake_suites: vec![HandshakeSuite::Nk3PqForwardSecure],
                published_at: 0,
                valid_after: 0,
                valid_until: i64::MAX,
                directory_hash: [0x55; 32],
                issuer_fingerprint: [0x66; 32],
            },
            signatures: RelayCertificateSignaturesV2 {
                ed25519: [0x77; 64],
                mldsa65: vec![0x88; MlDsaSuite::MlDsa65.signature_len()],
            },
        }
    }
    fn entry_descriptor(id_byte: u8, weight: u32, endpoints: Vec<Endpoint>) -> RelayDescriptor {
        RelayDescriptor {
            relay_id: relay_id(id_byte),
            guard_weight: weight,
            bandwidth_bytes_per_sec: 0,
            reputation_weight: 0,
            roles: RelayRoles::new(true, true, true),
            endpoints,
            certificate: None,
            path_metadata: PathMetadata::default(),
        }
    }
    fn pq_entry_descriptor(id_byte: u8, weight: u32, endpoints: Vec<Endpoint>) -> RelayDescriptor {
        let mut descriptor = entry_descriptor(id_byte, weight, endpoints);
        descriptor.certificate = Some(pq_test_bundle(descriptor.relay_id));
        descriptor
    }
    fn middle_descriptor(id_byte: u8, weight: u32, pq: bool, priority: u8) -> RelayDescriptor {
        let mut descriptor = RelayDescriptor {
            relay_id: relay_id(id_byte),
            guard_weight: weight,
            bandwidth_bytes_per_sec: 0,
            reputation_weight: 0,
            roles: RelayRoles::new(false, true, false),
            endpoints: vec![Endpoint::new(
                format!("soranet://middle-{id_byte:02x}"),
                priority,
            )],
            certificate: None,
            path_metadata: PathMetadata::default(),
        };
        if pq {
            descriptor.certificate = Some(pq_test_bundle(descriptor.relay_id));
        }
        descriptor
    }
    fn exit_descriptor(id_byte: u8, weight: u32, pq: bool, priority: u8) -> RelayDescriptor {
        let mut descriptor = RelayDescriptor {
            relay_id: relay_id(id_byte),
            guard_weight: weight,
            bandwidth_bytes_per_sec: 0,
            reputation_weight: 0,
            roles: RelayRoles::new(false, false, true),
            endpoints: vec![Endpoint::new(
                format!("soranet://exit-{id_byte:02x}"),
                priority,
            )],
            certificate: None,
            path_metadata: PathMetadata::default(),
        };
        if pq {
            descriptor.certificate = Some(pq_test_bundle(descriptor.relay_id));
        }
        descriptor
    }
    fn asset_definition(name: &str) -> AssetDefinitionId {
        let domain = DomainId::try_new("sora", "universal").expect("domain id");
        let asset_name = Name::from_str(name).expect("asset name");
        AssetDefinitionId::derive_from_components(domain, asset_name)
    }
    fn bond_policy(minimum: &str, asset: &AssetDefinitionId) -> RelayBondPolicyV1 {
        RelayBondPolicyV1 {
            minimum_exit_bond: Quantity::from_str(minimum).expect("quantity"),
            bond_asset_id: asset.clone(),
            uptime_floor_per_mille: 900,
            slash_penalty_basis_points: 250,
            activation_grace_epochs: 0,
        }
    }
    fn bond_entry(
        relay_id: [u8; 32],
        amount: &str,
        asset: &AssetDefinitionId,
        exit_capable: bool,
    ) -> RelayBondLedgerEntryV1 {
        RelayBondLedgerEntryV1 {
            relay_id,
            bonded_amount: Quantity::from_str(amount).expect("quantity"),
            bond_asset_id: asset.clone(),
            bonded_since_unix: 123,
            exit_capable,
        }
    }
    fn guard_record(id_byte: u8, pinned_at_unix: u64, endpoint: &str) -> GuardRecord {
        GuardRecord {
            relay_id: relay_id(id_byte),
            pinned_at_unix,
            endpoint: Endpoint::new(endpoint.to_string(), 0),
            guard_weight: 100,
            bandwidth_bytes_per_sec: 0,
            reputation_weight: 0,
            certificate: None,
            path_metadata: PathMetadata::default(),
        }
    }
    fn pq_guard_record(id_byte: u8, pinned_at_unix: u64, endpoint: &str) -> GuardRecord {
        GuardRecord {
            relay_id: relay_id(id_byte),
            pinned_at_unix,
            endpoint: Endpoint::new(endpoint.to_string(), 0),
            guard_weight: 100,
            bandwidth_bytes_per_sec: 0,
            reputation_weight: 0,
            certificate: Some(pq_test_bundle(relay_id(id_byte))),
            path_metadata: PathMetadata::default(),
        }
    }
    fn descriptor_for_guard(guard: &GuardRecord) -> RelayDescriptor {
        RelayDescriptor {
            relay_id: guard.relay_id,
            guard_weight: guard.guard_weight,
            bandwidth_bytes_per_sec: guard.bandwidth_bytes_per_sec,
            reputation_weight: guard.reputation_weight,
            roles: RelayRoles::new(true, false, false),
            endpoints: vec![guard.endpoint.clone()],
            certificate: guard.certificate.clone(),
            path_metadata: guard.path_metadata.clone(),
        }
    }
    #[test]
    fn guard_cache_key_roundtrip() {
        let expected = [
            0x01, 0x23, 0x45, 0x67, 0x89, 0xAB, 0xCD, 0xEF, 0x01, 0x23, 0x45, 0x67, 0x89, 0xAB,
            0xCD, 0xEF, 0x01, 0x23, 0x45, 0x67, 0x89, 0xAB, 0xCD, 0xEF, 0x01, 0x23, 0x45, 0x67,
            0x89, 0xAB, 0xCD, 0xEF,
        ];
        let key = GuardCacheKey::from_hex(
            "0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF",
        )
        .expect("parse key");
        assert_eq!(key.expose_bytes_for_mac(), &expected);
        assert_eq!(format!("{key:?}"), "GuardCacheKey(<redacted>)");
        assert!(GuardCacheKey::from_hex(&"00".repeat(32)).is_err());
    }
    #[test]
    fn guard_set_roundtrip_with_key() {
        let key = GuardCacheKey::from_hex(
            "FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF",
        )
        .expect("parse key");
        let mut guard = guard_record(0x01, 42, "soranet://relay-1");
        guard.bandwidth_bytes_per_sec = 4 * 1024 * 1024;
        guard.reputation_weight = 77;
        let set = GuardSet::new(vec![guard]);
        let encoded = set.encode_authenticated(&key).expect("encode guard set");
        let decoded = GuardSet::decode_authenticated(&encoded, &key).expect("decode guard set");
        assert_eq!(decoded.guards().len(), 1);
        assert_eq!(decoded.guards()[0].relay_id, relay_id(0x01));
        assert_eq!(decoded.guards()[0].bandwidth_bytes_per_sec, 4 * 1024 * 1024);
        assert_eq!(decoded.guards()[0].reputation_weight, 77);
        assert_eq!(
            <GuardSetEnvelopeV8 as norito::NoritoSchema>::nominal_name(),
            "sorafs_orchestrator::soranet::GuardSetEnvelopeV8"
        );
        assert_eq!(
            <GuardSetPayloadV8 as norito::NoritoSchema>::nominal_name(),
            "sorafs_orchestrator::soranet::GuardSetPayloadV8"
        );
        let mut envelope: GuardSetEnvelopeV8 =
            norito::decode_from_bytes(&encoded).expect("outer owner");
        assert_eq!(
            encoded[6..22],
            norito::schema::identity::frame_hash::<GuardSetEnvelopeV8>()
        );
        assert_eq!(
            envelope.payload[6..22],
            norito::schema::identity::frame_hash::<GuardSetPayloadV8>()
        );
        let payload: GuardSetPayloadV8 =
            norito::decode_from_bytes(&envelope.payload).expect("inner owner");
        assert_eq!(
            to_bytes(&payload).expect("inner roundtrip"),
            envelope.payload
        );
        let mut wrong_outer = encoded.clone();
        wrong_outer[6..22]
            .copy_from_slice(&norito::schema::identity::frame_hash::<GuardSetPayloadV8>());
        assert!(matches!(
            GuardSet::decode_authenticated(&wrong_outer, &key),
            Err(GuardSetPersistenceError::Decode(
                norito::Error::SchemaMismatch
            ))
        ));
        assert!(GuardSet::decode_authenticated(&encoded[..encoded.len() - 1], &key).is_err());
        // A valid MAC must not authorize an inner frame belonging to the outer owner.
        envelope.payload[6..22]
            .copy_from_slice(&norito::schema::identity::frame_hash::<GuardSetEnvelopeV8>());
        envelope.cache_tag_hex = GuardCacheTag::generate(&key, &envelope.payload)
            .expect("authenticate wrong inner owner")
            .to_hex();
        let wrong_inner = to_bytes(&envelope).expect("current outer owner");
        assert!(matches!(
            GuardSet::decode_authenticated(&wrong_inner, &key),
            Err(GuardSetPersistenceError::Decode(
                norito::Error::SchemaMismatch
            ))
        ));
    }
    #[test]
    fn guard_cache_enforces_guard_count_and_rejects_authenticated_malformed_fields() {
        let key = GuardCacheKey::from_bytes([0x7B; 32]).expect("non-zero cache key");
        let oversized = GuardSet::new(
            (0..=GUARD_CACHE_MAX_GUARDS_V1)
                .map(|index| {
                    guard_record(
                        u8::try_from(index + 1).expect("test guard id fits u8"),
                        0,
                        "soranet://bounded-guard",
                    )
                })
                .collect(),
        );
        assert!(matches!(
            oversized.encode_authenticated(&key),
            Err(GuardSetPersistenceError::TooManyGuards { .. })
        ));

        let too_many_payload = to_bytes(&GuardSetPayloadV8 {
            guards: (0..=GUARD_CACHE_MAX_GUARDS_V1)
                .map(|index| {
                    GuardRecordPersist::try_from(&guard_record(
                        u8::try_from(index + 1).expect("test guard id fits u8"),
                        0,
                        "soranet://bounded-guard",
                    ))
                    .expect("test guard record should persist")
                })
                .collect(),
        })
        .expect("encode oversized guard vector without decode limits");
        let too_many_tag =
            GuardCacheTag::generate(&key, &too_many_payload).expect("authenticate guard vector");
        let too_many_envelope = to_bytes(&GuardSetEnvelopeV8 {
            version: GUARD_SET_VERSION,
            payload: too_many_payload,
            cache_tag_hex: too_many_tag.to_hex(),
        })
        .expect("encode guard envelope");
        assert!(matches!(
            GuardSet::decode_authenticated(&too_many_envelope, &key),
            Err(GuardSetPersistenceError::Decode(_))
        ));

        let mut malformed =
            GuardRecordPersist::try_from(&guard_record(0x44, 0, "soranet://malformed-guard"))
                .expect("test guard record should persist");
        malformed.endpoint.url.clear();
        let payload = to_bytes(&GuardSetPayloadV8 {
            guards: vec![malformed],
        })
        .expect("encode malformed inner payload");
        let tag = GuardCacheTag::generate(&key, &payload).expect("authenticate malformed payload");
        let envelope = to_bytes(&GuardSetEnvelopeV8 {
            version: GUARD_SET_VERSION,
            payload,
            cache_tag_hex: tag.to_hex(),
        })
        .expect("encode authenticated envelope");
        assert!(matches!(
            GuardSet::decode_authenticated(&envelope, &key),
            Err(GuardSetPersistenceError::InvalidRecord {
                field: "endpoint.url",
                ..
            })
        ));
    }
    #[test]
    fn guard_selector_rejects_expired_certificate_descriptors() {
        let (_, mut bundle) = build_directory_snapshot([0xDD; 32]);
        bundle.certificate.valid_after = 0;
        bundle.certificate.valid_until = 40;
        let directory = RelayDirectory::new(vec![RelayDescriptor {
            relay_id: bundle.certificate.relay_id,
            guard_weight: bundle.certificate.guard_weight,
            bandwidth_bytes_per_sec: bundle.certificate.bandwidth_bytes_per_sec,
            reputation_weight: bundle.certificate.reputation_weight,
            roles: RelayRoles::new(true, false, false),
            endpoints: vec![Endpoint::new("soranet://expired-cert", 0)],
            certificate: Some(bundle),
            path_metadata: PathMetadata::default(),
        }]);
        let selector = GuardSelector::new(NonZeroUsize::new(1).expect("non-zero"));
        let guards = selector
            .select(&directory, None, 100, AnonymityPolicy::GuardPq)
            .expect("active directory");
        assert!(guards.is_empty());
    }
    #[test]
    fn guard_set_persists_certificate_bundle() {
        let (_, bundle) = build_directory_snapshot([0xCC; 32]);
        let guard = GuardRecord {
            relay_id: bundle.certificate.relay_id,
            pinned_at_unix: 321,
            endpoint: Endpoint::new(
                bundle.certificate.endpoints[0].quic_multiaddr.clone(),
                bundle.certificate.endpoints[0].priority,
            ),
            guard_weight: bundle.certificate.guard_weight,
            bandwidth_bytes_per_sec: bundle.certificate.bandwidth_bytes_per_sec,
            reputation_weight: bundle.certificate.reputation_weight,
            certificate: Some(bundle.clone()),
            path_metadata: PathMetadata::default(),
        };
        let set = GuardSet::new(vec![guard]);
        let key = GuardCacheKey::from_bytes([0xC5; 32]).expect("non-zero cache key");
        let encoded = set.encode_authenticated(&key).expect("encode guard set");
        let decoded = GuardSet::decode_authenticated(&encoded, &key).expect("decode guard set");
        let decoded_guard = decoded.guards().first().expect("guard");
        assert!(decoded_guard.certificate().is_some());
        assert_eq!(decoded_guard.certificate().expect("bundle"), &bundle);
        assert!(decoded_guard.is_pq_capable());
    }
    #[test]
    fn guard_set_encode_propagates_certificate_serialization_failure() {
        let (_, mut bundle) = build_directory_snapshot([0xCD; 32]);
        bundle.certificate.identity_mldsa65.pop();
        let guard = GuardRecord {
            relay_id: bundle.certificate.relay_id,
            pinned_at_unix: 321,
            endpoint: Endpoint::new(
                bundle.certificate.endpoints[0].quic_multiaddr.clone(),
                bundle.certificate.endpoints[0].priority,
            ),
            guard_weight: bundle.certificate.guard_weight,
            bandwidth_bytes_per_sec: bundle.certificate.bandwidth_bytes_per_sec,
            reputation_weight: bundle.certificate.reputation_weight,
            certificate: Some(bundle),
            path_metadata: PathMetadata::default(),
        };
        let key = GuardCacheKey::from_bytes([0xC6; 32]).expect("non-zero cache key");
        assert!(matches!(
            GuardSet::new(vec![guard]).encode_authenticated(&key),
            Err(GuardSetPersistenceError::InvalidRecord {
                field: "certificate_base64",
                ..
            })
        ));
    }
    #[test]
    fn guard_selector_prefers_validator_lane_with_path_hints() {
        let mut directory = RelayDirectory::new(vec![
            entry_descriptor(0x01, 100, vec![Endpoint::new("soranet://relay-1", 0)]),
            entry_descriptor(0x02, 120, vec![Endpoint::new("soranet://relay-2", 0)]),
        ]);
        let hints = vec![
            RelayPathHint {
                relay_id: relay_id(0x01),
                avg_rtt_ms: Some(20),
                region: Some("us-west".to_string()),
                asn: Some(64512),
                validator_lane: true,
            },
            RelayPathHint {
                relay_id: relay_id(0x02),
                avg_rtt_ms: Some(5),
                region: Some("us-east".to_string()),
                asn: Some(64513),
                validator_lane: false,
            },
        ];
        let report = directory.apply_path_hints(&hints);
        assert_eq!(report.applied, 2);
        assert!(report.missing.is_empty());
        let selector = GuardSelector::new(NonZeroUsize::new(1).expect("non-zero"));
        let guards = selector
            .select(&directory, None, 0, AnonymityPolicy::GuardPq)
            .expect("active directory");
        let guard = guards.guards().first().expect("selected guard");
        assert_eq!(guard.relay_id, relay_id(0x01));
        assert_eq!(guard.path_metadata.avg_rtt_ms, Some(20));
        assert!(guard.path_metadata.validator_lane);
    }
    #[test]
    fn guard_set_rejects_oversized_cache_before_decode() {
        let key = GuardCacheKey::from_hex(
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        )
        .expect("parse key");
        let oversized = vec![0_u8; GUARD_CACHE_MAX_BYTES_V1 + 1];
        assert!(matches!(
            GuardSet::decode_authenticated(&oversized, &key),
            Err(GuardSetPersistenceError::Oversized { .. })
        ));
    }
    #[test]
    fn guard_set_tag_verification_detects_tampering() {
        let key = GuardCacheKey::from_hex(
            "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB",
        )
        .expect("parse key");
        let set = GuardSet::new(vec![guard_record(0x03, 5, "soranet://relay-3")]);
        let mut encoded = set.encode_authenticated(&key).expect("encode guard set");
        // Flip one byte in the payload to trigger verification failure.
        if let Some(last_byte) = encoded.last_mut() {
            *last_byte ^= 0xFF;
        } else {
            panic!("guard set encoding produced empty payload");
        }
        let err =
            GuardSet::decode_authenticated(&encoded, &key).expect_err("verification should fail");
        match err {
            GuardSetPersistenceError::InvalidCacheTag
            | GuardSetPersistenceError::Decode(_)
            | GuardSetPersistenceError::NonCanonical => {}
            other => panic!("unexpected error: {other:?}"),
        }
    }
    #[test]
    fn exit_bond_policy_demotes_missing_bond() {
        let asset = asset_definition("xor");
        let policy = bond_policy("100", &asset);
        let mut directory = RelayDirectory::new(vec![RelayDescriptor {
            relay_id: relay_id(0xAA),
            guard_weight: 10,
            bandwidth_bytes_per_sec: 0,
            reputation_weight: 0,
            roles: RelayRoles::new(true, true, true),
            endpoints: vec![Endpoint::new("soranet://exit", 0)],
            certificate: None,
            path_metadata: PathMetadata::default(),
        }]);
        let ledger: BTreeMap<RelayId, RelayBondLedgerEntryV1> = BTreeMap::new();
        let demotions = directory.enforce_exit_bond_policy(&policy, ledger.iter());
        assert_eq!(demotions.len(), 1);
        assert_eq!(demotions[0].relay_id, relay_id(0xAA));
        assert_eq!(demotions[0].reason, ExitDemotionReason::MissingBond);
        assert!(!directory.entries()[0].roles.exit());
    }
    #[test]
    fn exit_bond_policy_demotes_disabled_in_ledger() {
        let asset = asset_definition("xor");
        let policy = bond_policy("100", &asset);
        let entry = bond_entry(relay_id(0xBB), "150", &asset, false);
        let mut ledger = BTreeMap::new();
        ledger.insert(entry.relay_id, entry);
        let mut directory = RelayDirectory::new(vec![RelayDescriptor {
            relay_id: relay_id(0xBB),
            guard_weight: 10,
            bandwidth_bytes_per_sec: 0,
            reputation_weight: 0,
            roles: RelayRoles::new(true, true, true),
            endpoints: vec![Endpoint::new("soranet://exit", 0)],
            certificate: None,
            path_metadata: PathMetadata::default(),
        }]);
        let demotions = directory.enforce_exit_bond_policy(&policy, ledger.iter());
        assert_eq!(demotions.len(), 1);
        assert_eq!(
            demotions[0].reason,
            ExitDemotionReason::ExitDisabledInLedger
        );
        assert!(!directory.entries()[0].roles.exit());
    }
    #[test]
    fn exit_bond_policy_demotes_below_minimum() {
        let asset = asset_definition("xor");
        let policy = bond_policy("100", &asset);
        let entry = bond_entry(relay_id(0xCC), "80", &asset, true);
        let mut ledger = BTreeMap::new();
        ledger.insert(entry.relay_id, entry);
        let mut directory = RelayDirectory::new(vec![RelayDescriptor {
            relay_id: relay_id(0xCC),
            guard_weight: 10,
            bandwidth_bytes_per_sec: 0,
            reputation_weight: 0,
            roles: RelayRoles::new(true, true, true),
            endpoints: vec![Endpoint::new("soranet://exit", 0)],
            certificate: None,
            path_metadata: PathMetadata::default(),
        }]);
        let demotions = directory.enforce_exit_bond_policy(&policy, ledger.iter());
        assert_eq!(demotions.len(), 1);
        assert_eq!(demotions[0].reason, ExitDemotionReason::BelowMinimum);
        assert!(!directory.entries()[0].roles.exit());
    }
    #[test]
    fn exit_bond_policy_demotes_asset_mismatch() {
        let asset = asset_definition("xor");
        let other = asset_definition("usd");
        let policy = bond_policy("100", &asset);
        let entry = bond_entry(relay_id(0xDD), "200", &other, true);
        let mut ledger = BTreeMap::new();
        ledger.insert(entry.relay_id, entry);
        let mut directory = RelayDirectory::new(vec![RelayDescriptor {
            relay_id: relay_id(0xDD),
            guard_weight: 10,
            bandwidth_bytes_per_sec: 0,
            reputation_weight: 0,
            roles: RelayRoles::new(true, true, true),
            endpoints: vec![Endpoint::new("soranet://exit", 0)],
            certificate: None,
            path_metadata: PathMetadata::default(),
        }]);
        let demotions = directory.enforce_exit_bond_policy(&policy, ledger.iter());
        assert_eq!(demotions.len(), 1);
        assert_eq!(demotions[0].reason, ExitDemotionReason::BondAssetMismatch);
        assert!(!directory.entries()[0].roles.exit());
    }
    #[test]
    fn exit_bond_policy_retains_compliant_exit() {
        let asset = asset_definition("xor");
        let policy = bond_policy("100", &asset);
        let entry = bond_entry(relay_id(0xEE), "250", &asset, true);
        let mut ledger = BTreeMap::new();
        ledger.insert(entry.relay_id, entry);
        let mut directory = RelayDirectory::new(vec![RelayDescriptor {
            relay_id: relay_id(0xEE),
            guard_weight: 10,
            bandwidth_bytes_per_sec: 0,
            reputation_weight: 0,
            roles: RelayRoles::new(true, true, true),
            endpoints: vec![Endpoint::new("soranet://exit", 0)],
            certificate: None,
            path_metadata: PathMetadata::default(),
        }]);
        let demotions = directory.enforce_exit_bond_policy(&policy, ledger.iter());
        assert!(demotions.is_empty());
        assert!(directory.entries()[0].roles.exit());
    }
    fn sample_directory() -> RelayDirectory {
        RelayDirectory::new(vec![
            entry_descriptor(0x01, 120, vec![Endpoint::new("soranet://relay-1", 0)]),
            entry_descriptor(0x02, 110, vec![Endpoint::new("soranet://relay-2", 0)]),
            entry_descriptor(0x03, 100, vec![Endpoint::new("soranet://relay-3", 0)]),
            entry_descriptor(0x04, 90, vec![Endpoint::new("soranet://relay-4", 0)]),
        ])
    }
    #[test]
    fn circuit_manager_builds_initial_circuits() {
        let directory = sample_directory();
        let guard_set = GuardSet::new(vec![guard_record(0x01, 0, "soranet://relay-1")]);
        let mut manager = CircuitManager::new(CircuitManagerConfig::default());
        let events = manager
            .refresh(&directory, &guard_set, 0, AnonymityPolicy::GuardPq)
            .expect("refresh");
        assert_eq!(events.len(), 1);
        assert!(matches!(events[0], CircuitEvent::Built { .. }));
        assert_eq!(manager.active_circuits().len(), 1);
    }
    #[test]
    fn guard_and_circuit_selection_reject_inactive_directories() {
        let mut directory = sample_directory();
        directory.valid_after_unix = Some(10);
        directory.valid_until_unix = Some(20);
        let selector = GuardSelector::new(NonZeroUsize::new(1).expect("non-zero"));
        assert!(matches!(
            selector.select(&directory, None, 9, AnonymityPolicy::GuardPq),
            Err(RelayDirectoryValidityError::NotYetValid { .. })
        ));
        let guard_set = GuardSet::new(vec![guard_record(0x01, 10, "soranet://relay-1")]);
        let mut manager = CircuitManager::new(CircuitManagerConfig::default());
        assert!(matches!(
            manager.refresh(&directory, &guard_set, 20, AnonymityPolicy::GuardPq),
            Err(CircuitManagerError::DirectoryValidity(
                RelayDirectoryValidityError::Expired { .. }
            ))
        ));
    }
    #[test]
    fn circuit_expiry_is_capped_for_new_and_continuing_paths() {
        let guard_set = GuardSet::new(vec![guard_record(0x01, 10, "soranet://relay-1")]);
        let mut directory = sample_directory();
        let mut manager = CircuitManager::new(CircuitManagerConfig::new(Duration::from_secs(60)));
        manager
            .refresh(&directory, &guard_set, 10, AnonymityPolicy::GuardPq)
            .expect("build unbounded direct-directory circuit");
        assert_eq!(manager.active_circuits()[0].expires_at_unix, 70);

        directory.valid_after_unix = Some(0);
        directory.valid_until_unix = Some(20);
        manager
            .refresh(&directory, &guard_set, 11, AnonymityPolicy::GuardPq)
            .expect("retain circuit under a newly bounded directory");
        assert_eq!(manager.active_circuits()[0].expires_at_unix, 20);

        let mut fresh_manager =
            CircuitManager::new(CircuitManagerConfig::new(Duration::from_secs(60)));
        fresh_manager
            .refresh(&directory, &guard_set, 12, AnonymityPolicy::GuardPq)
            .expect("build bounded circuit");
        assert_eq!(fresh_manager.active_circuits()[0].expires_at_unix, 20);
        assert!(matches!(
            fresh_manager.refresh(&directory, &guard_set, 20, AnonymityPolicy::GuardPq),
            Err(CircuitManagerError::DirectoryValidity(
                RelayDirectoryValidityError::Expired { .. }
            ))
        ));
        assert!(fresh_manager.active_circuits().is_empty());
        assert_eq!(
            fresh_manager.rotation_history()[0].reason,
            CircuitRetirementReason::DirectoryInvalid
        );
    }
    #[test]
    fn circuit_refresh_rebuilds_on_every_middle_hop_trust_drift() {
        #[derive(Clone, Copy)]
        enum Drift {
            Removal,
            Role,
            Endpoint,
            Certificate,
        }
        let (_, certificate) = build_directory_snapshot([0x91; 32]);
        let guard_set = GuardSet::new(vec![guard_record(0x01, 0, "soranet://relay-1")]);
        for drift in [
            Drift::Removal,
            Drift::Role,
            Drift::Endpoint,
            Drift::Certificate,
        ] {
            let mut directory = sample_directory();
            let mut manager = CircuitManager::new(CircuitManagerConfig::default());
            manager
                .refresh(&directory, &guard_set, 0, AnonymityPolicy::GuardPq)
                .expect("build initial circuit");
            let middle_id = manager.active_circuits()[0].middle.relay_id;
            match drift {
                Drift::Removal => directory
                    .entries
                    .retain(|descriptor| descriptor.relay_id != middle_id),
                Drift::Role => {
                    directory
                        .entries
                        .iter_mut()
                        .find(|descriptor| descriptor.relay_id == middle_id)
                        .expect("middle descriptor")
                        .roles
                        .middle = false
                }
                Drift::Endpoint => {
                    directory
                        .entries
                        .iter_mut()
                        .find(|descriptor| descriptor.relay_id == middle_id)
                        .expect("middle descriptor")
                        .endpoints = vec![Endpoint::new("soranet://replacement-middle", 0)]
                }
                Drift::Certificate => {
                    directory
                        .entries
                        .iter_mut()
                        .find(|descriptor| descriptor.relay_id == middle_id)
                        .expect("middle descriptor")
                        .certificate = Some(certificate.clone())
                }
            }
            let events = manager
                .refresh(&directory, &guard_set, 1, AnonymityPolicy::GuardPq)
                .expect("rebuild after middle-hop drift");
            assert!(events.iter().any(|event| matches!(
                event,
                CircuitEvent::Retired { record }
                    if record.reason == CircuitRetirementReason::DirectoryChanged
            )));
        }
    }
    #[test]
    fn circuit_refresh_rebuilds_when_anonymity_policy_changes() {
        let mut directory = sample_directory();
        for descriptor in &mut directory.entries {
            descriptor.certificate = Some(pq_test_bundle(descriptor.relay_id));
        }
        let guard_set = GuardSet::new(vec![pq_guard_record(0x01, 0, "soranet://relay-1")]);
        let mut manager = CircuitManager::new(CircuitManagerConfig::default());
        manager
            .refresh(&directory, &guard_set, 0, AnonymityPolicy::GuardPq)
            .expect("build initial circuit");
        let events = manager
            .refresh(&directory, &guard_set, 1, AnonymityPolicy::StrictPq)
            .expect("rebuild under strict policy");
        assert!(events.iter().any(|event| matches!(
            event,
            CircuitEvent::Retired { record }
                if record.reason == CircuitRetirementReason::PolicyChanged
        )));
        assert!(manager.active_circuits().iter().all(|circuit| {
            circuit.entry.pq_capable && circuit.middle.pq_capable && circuit.exit.pq_capable
        }));
    }
    #[test]
    fn circuit_id_exhaustion_fails_closed() {
        let directory = sample_directory();
        let guard_set = GuardSet::new(vec![guard_record(0x01, 0, "soranet://relay-1")]);
        let mut manager = CircuitManager::new(CircuitManagerConfig::default());
        manager.next_circuit_id = u64::MAX;
        assert_eq!(
            manager.refresh(&directory, &guard_set, 0, AnonymityPolicy::GuardPq),
            Err(CircuitManagerError::CircuitIdExhausted)
        );
        assert!(manager.active_circuits().is_empty());
    }
    #[test]
    fn circuit_manager_builds_validator_mesh_without_bypass() {
        let mut entry = entry_descriptor(0x01, 120, vec![Endpoint::new("soranet://entry", 0)]);
        entry.path_metadata.validator_lane = true;
        let middle = middle_descriptor(0x02, 80, false, 0);
        let exit = RelayDescriptor {
            relay_id: relay_id(0x03),
            guard_weight: 80,
            bandwidth_bytes_per_sec: 0,
            reputation_weight: 0,
            roles: RelayRoles::new(false, false, true),
            endpoints: vec![Endpoint::new("soranet://exit", 0)],
            certificate: None,
            path_metadata: PathMetadata::default(),
        };
        let directory = RelayDirectory::new(vec![entry, middle, exit]);
        let mut guard = guard_record(0x01, 0, "soranet://entry");
        guard.path_metadata.validator_lane = true;
        let guard_set = GuardSet::new(vec![guard]);
        let mut manager = CircuitManager::new(CircuitManagerConfig::default());
        let events = manager
            .refresh(&directory, &guard_set, 0, AnonymityPolicy::GuardPq)
            .expect("refresh");
        assert!(
            events
                .iter()
                .any(|event| matches!(event, CircuitEvent::Built { .. })),
            "expected a circuit build event"
        );
        let circuits = manager.active_circuits();
        assert!(!circuits.is_empty(), "expected an active circuit");
    }
    #[test]
    fn circuit_manager_rotates_when_guard_pinned_updates() {
        let directory = sample_directory();
        let mut manager = CircuitManager::new(CircuitManagerConfig::default());
        let initial_guard = guard_record(0x01, 10, "soranet://relay-1");
        manager
            .refresh(
                &directory,
                &GuardSet::new(vec![initial_guard]),
                10,
                AnonymityPolicy::GuardPq,
            )
            .expect("initial refresh");
        for circuit in manager.active_circuits() {
            assert!(manager.record_latency(circuit.id, Duration::from_millis(50)));
        }
        let rotated_guard = guard_record(0x01, 200, "soranet://relay-1");
        let events = manager
            .refresh(
                &directory,
                &GuardSet::new(vec![rotated_guard]),
                200,
                AnonymityPolicy::GuardPq,
            )
            .expect("rotation refresh");
        assert!(events.iter().any(|event| match event {
            CircuitEvent::Retired { record } => matches!(
                record.reason,
                CircuitRetirementReason::MetadataChanged(CircuitRenewalReason::GuardRotation)
            ),
            _ => false,
        }));
        assert!(
            events
                .iter()
                .any(|event| matches!(event, CircuitEvent::Built { .. }))
        );
    }
    #[test]
    fn circuit_manager_rotates_when_endpoint_changes() {
        let mut directory = sample_directory();
        let mut manager = CircuitManager::new(CircuitManagerConfig::default());
        let initial_guard = guard_record(0x01, 0, "soranet://relay-1");
        manager
            .refresh(
                &directory,
                &GuardSet::new(vec![initial_guard]),
                0,
                AnonymityPolicy::GuardPq,
            )
            .expect("initial refresh");
        directory.entries[0].endpoints = vec![Endpoint::new("soranet://relay-1-alt", 0)];
        let updated_guard = guard_record(0x01, 0, "soranet://relay-1-alt");
        let events = manager
            .refresh(
                &directory,
                &GuardSet::new(vec![updated_guard]),
                10,
                AnonymityPolicy::GuardPq,
            )
            .expect("refresh with endpoint change");
        assert!(events.iter().any(|event| match event {
            CircuitEvent::Retired { record } =>
                matches!(record.reason, CircuitRetirementReason::DirectoryChanged),
            _ => false,
        }));
    }
    #[test]
    fn circuit_manager_retires_removed_guards() {
        let directory = sample_directory();
        let mut manager = CircuitManager::new(CircuitManagerConfig::default());
        let guard_a = guard_record(0x01, 0, "soranet://relay-1");
        let guard_b = guard_record(0x02, 0, "soranet://relay-2");
        let guard_b_id = guard_b.relay_id;
        manager
            .refresh(
                &directory,
                &GuardSet::new(vec![guard_a.clone(), guard_b]),
                0,
                AnonymityPolicy::GuardPq,
            )
            .expect("initial refresh");
        let events = manager
            .refresh(
                &directory,
                &GuardSet::new(vec![guard_a]),
                60,
                AnonymityPolicy::GuardPq,
            )
            .expect("refresh removing guard");
        assert!(events.iter().any(|event| match event {
            CircuitEvent::Retired { record } => {
                record.info.entry.relay_id == guard_b_id
                    && record.reason == CircuitRetirementReason::EntryRemoved
            }
            _ => false,
        }));
    }
    #[test]
    fn circuit_manager_latency_soak_remains_stable_across_rotations() {
        let directory = sample_directory();
        let mut manager = CircuitManager::new(CircuitManagerConfig::default());
        let rotations = [
            GuardSet::new(vec![
                guard_record(0x01, 0, "soranet://relay-1"),
                guard_record(0x02, 0, "soranet://relay-2"),
            ]),
            GuardSet::new(vec![
                guard_record(0x01, 100, "soranet://relay-1"),
                guard_record(0x02, 100, "soranet://relay-2"),
            ]),
            GuardSet::new(vec![
                guard_record(0x01, 200, "soranet://relay-1"),
                guard_record(0x02, 200, "soranet://relay-2"),
            ]),
            GuardSet::new(vec![
                guard_record(0x01, 300, "soranet://relay-1"),
                guard_record(0x02, 300, "soranet://relay-2"),
            ]),
        ];
        let mut averages = Vec::new();
        let latency_samples = [48u64, 49, 47, 48];
        for (idx, guard_set) in rotations.iter().enumerate() {
            let events = manager
                .refresh(
                    &directory,
                    guard_set,
                    (idx as u64) * 100,
                    AnonymityPolicy::GuardPq,
                )
                .expect("refresh succeeds");
            if idx > 0 {
                let mut rotation_latencies = Vec::new();
                for event in &events {
                    if let CircuitEvent::Retired { record } = event
                        && let Some(snapshot) = &record.latency
                    {
                        rotation_latencies.push(snapshot.average_ms);
                    }
                }
                assert!(!rotation_latencies.is_empty());
                let avg = rotation_latencies.iter().sum::<f64>() / rotation_latencies.len() as f64;
                averages.push(avg);
            }
            for circuit in manager.active_circuits() {
                assert!(
                    manager.record_latency(circuit.id, Duration::from_millis(latency_samples[idx]))
                );
            }
        }
        assert!(
            averages.len() >= 3,
            "expected at least three rotation averages, got {averages:?}"
        );
        let min_avg = averages
            .iter()
            .copied()
            .reduce(f64::min)
            .unwrap_or_default();
        let max_avg = averages
            .iter()
            .copied()
            .reduce(f64::max)
            .unwrap_or_default();
        let spread = max_avg - min_avg;
        assert!(
            spread <= 2.0,
            "latency spread {spread} across rotations exceeds threshold; averages={averages:?}"
        );
    }
    #[test]
    fn selector_prefers_highest_weight_entry_guards() {
        let mut directory = RelayDirectory::new(Vec::new());
        directory.push(entry_descriptor(
            0x01,
            100,
            vec![Endpoint::new("soranet://relay-1", 1)],
        ));
        directory.push(entry_descriptor(
            0x02,
            300,
            vec![Endpoint::new("soranet://relay-2", 0)],
        ));
        directory.push(entry_descriptor(
            0x03,
            200,
            vec![Endpoint::new("soranet://relay-3", 0)],
        ));
        let selector = GuardSelector::new(NonZeroUsize::new(2).expect("non-zero"));
        let guards = selector
            .select(&directory, None, 5, AnonymityPolicy::GuardPq)
            .expect("active directory");
        assert_eq!(guards.len(), 2);
        assert_eq!(guards.guards()[0].relay_id, relay_id(0x02));
        assert_eq!(guards.guards()[1].relay_id, relay_id(0x03));
        assert_eq!(guards.guards()[0].endpoint.url, "soranet://relay-2");
        assert_eq!(guards.guards()[1].endpoint.url, "soranet://relay-3");
        assert_eq!(guards.guards()[0].pinned_at_unix, 5);
        assert_eq!(guards.guards()[1].pinned_at_unix, 5);
    }
    #[test]
    fn selector_prefers_higher_bandwidth_on_weight_tie() {
        let mut high_bw =
            pq_entry_descriptor(0x10, 150, vec![Endpoint::new("soranet://high-bw", 0)]);
        high_bw.bandwidth_bytes_per_sec = 9 * 1024 * 1024;
        high_bw.reputation_weight = 50;
        let mut low_bw = pq_entry_descriptor(0x11, 150, vec![Endpoint::new("soranet://low-bw", 0)]);
        low_bw.bandwidth_bytes_per_sec = 5 * 1024 * 1024;
        low_bw.reputation_weight = 90;
        let directory = RelayDirectory::new(vec![high_bw.clone(), low_bw.clone()]);
        let selector = GuardSelector::new(NonZeroUsize::new(2).expect("non-zero"));
        let guards = selector
            .select(&directory, None, 5, AnonymityPolicy::GuardPq)
            .expect("active directory");
        assert_eq!(guards.len(), 2);
        assert_eq!(guards.guards()[0].relay_id, high_bw.relay_id);
        assert_eq!(guards.guards()[1].relay_id, low_bw.relay_id);
        assert_eq!(guards.guards()[0].bandwidth_bytes_per_sec, 9 * 1024 * 1024);
        assert_eq!(guards.guards()[1].bandwidth_bytes_per_sec, 5 * 1024 * 1024);
    }
    #[test]
    fn selector_prefers_higher_reputation_after_bandwidth() {
        let mut first = pq_entry_descriptor(0x20, 180, vec![Endpoint::new("soranet://first", 0)]);
        first.bandwidth_bytes_per_sec = 7 * 1024 * 1024;
        first.reputation_weight = 60;
        let mut second = pq_entry_descriptor(0x21, 180, vec![Endpoint::new("soranet://second", 0)]);
        second.bandwidth_bytes_per_sec = first.bandwidth_bytes_per_sec;
        second.reputation_weight = 90;
        let directory = RelayDirectory::new(vec![first.clone(), second.clone()]);
        let selector = GuardSelector::new(NonZeroUsize::new(2).expect("non-zero"));
        let guards = selector
            .select(&directory, None, 42, AnonymityPolicy::GuardPq)
            .expect("active directory");
        assert_eq!(guards.len(), 2);
        assert_eq!(guards.guards()[0].relay_id, second.relay_id);
        assert_eq!(guards.guards()[1].relay_id, first.relay_id);
        assert_eq!(guards.guards()[0].reputation_weight, 90);
        assert_eq!(guards.guards()[1].reputation_weight, 60);
    }
    #[test]
    fn selector_prefers_pq_guard_over_heavier_classical_in_compatible_policy() {
        let mut pq_guard =
            pq_entry_descriptor(0x40, 150, vec![Endpoint::new("soranet://pq-guard", 0)]);
        pq_guard.bandwidth_bytes_per_sec = 6 * 1024 * 1024;
        pq_guard.reputation_weight = 110;
        let mut classical_guard = entry_descriptor(
            0x41,
            220,
            vec![Endpoint::new("soranet://classical-guard", 0)],
        );
        classical_guard.bandwidth_bytes_per_sec = 10 * 1024 * 1024;
        classical_guard.reputation_weight = 190;
        let directory = RelayDirectory::new(vec![classical_guard.clone(), pq_guard.clone()]);
        let selector = GuardSelector::new(NonZeroUsize::new(1).expect("non-zero"));
        let guards = selector
            .select(&directory, None, 5, AnonymityPolicy::GuardPq)
            .expect("active directory");
        assert_eq!(guards.len(), 1);
        assert_eq!(guards.guards()[0].relay_id, pq_guard.relay_id);
        assert!(guards.guards()[0].is_pq_capable());
    }
    #[test]
    fn selector_is_deterministic_for_equivalent_descriptors() {
        let directory = RelayDirectory::new(vec![
            entry_descriptor(0x30, 120, vec![Endpoint::new("soranet://relay-30", 0)]),
            entry_descriptor(0x10, 120, vec![Endpoint::new("soranet://relay-10", 0)]),
            entry_descriptor(0x20, 120, vec![Endpoint::new("soranet://relay-20", 0)]),
        ]);
        let selector = GuardSelector::new(NonZeroUsize::new(3).expect("non-zero"));
        let guards = selector
            .select(&directory, None, 7, AnonymityPolicy::GuardPq)
            .expect("active directory");
        let ordered: Vec<[u8; 32]> = guards.iter().map(|record| record.relay_id).collect();
        assert_eq!(
            ordered,
            vec![relay_id(0x10), relay_id(0x20), relay_id(0x30)]
        );
    }
    #[test]
    fn selector_retains_pinned_guards_within_retention() {
        let directory = RelayDirectory::new(vec![
            entry_descriptor(0x01, 10, vec![Endpoint::new("soranet://guard-1", 0)]),
            entry_descriptor(0x02, 50, vec![Endpoint::new("soranet://guard-2", 0)]),
        ]);
        let existing = GuardSet::new(vec![GuardRecord {
            relay_id: relay_id(0x01),
            pinned_at_unix: 10,
            endpoint: Endpoint::new("soranet://guard-1-old", 5),
            guard_weight: 10,
            bandwidth_bytes_per_sec: 0,
            reputation_weight: 0,
            certificate: None,
            path_metadata: PathMetadata::default(),
        }]);
        let retention = GuardRetention::new(NonZeroU64::new(100).expect("non-zero"));
        let selector =
            GuardSelector::new(NonZeroUsize::new(2).expect("non-zero")).with_retention(retention);
        let guards = selector
            .select(&directory, Some(&existing), 50, AnonymityPolicy::GuardPq)
            .expect("active directory");
        assert_eq!(guards.len(), 2);
        assert_eq!(guards.guards()[0].relay_id, relay_id(0x01));
        assert_eq!(guards.guards()[0].pinned_at_unix, 10);
        assert_eq!(guards.guards()[0].endpoint.url, "soranet://guard-1");
        assert_eq!(guards.guards()[1].relay_id, relay_id(0x02));
        assert_eq!(guards.guards()[1].pinned_at_unix, 50);
    }
    #[test]
    fn selector_drops_expired_or_missing_guards() {
        let directory = RelayDirectory::new(vec![
            entry_descriptor(0x10, 70, vec![Endpoint::new("soranet://fresh-1", 0)]),
            entry_descriptor(0x11, 60, vec![Endpoint::new("soranet://fresh-2", 0)]),
        ]);
        let existing = GuardSet::new(vec![
            GuardRecord {
                relay_id: relay_id(0x01),
                pinned_at_unix: 0,
                endpoint: Endpoint::new("soranet://stale", 0),
                guard_weight: 5,
                bandwidth_bytes_per_sec: 0,
                reputation_weight: 0,
                certificate: None,
                path_metadata: PathMetadata::default(),
            },
            GuardRecord {
                relay_id: relay_id(0x02),
                pinned_at_unix: 5,
                endpoint: Endpoint::new("soranet://missing", 0),
                guard_weight: 5,
                bandwidth_bytes_per_sec: 0,
                reputation_weight: 0,
                certificate: None,
                path_metadata: PathMetadata::default(),
            },
        ]);
        let retention = GuardRetention::new(NonZeroU64::new(10).expect("non-zero"));
        let selector =
            GuardSelector::new(NonZeroUsize::new(2).expect("non-zero")).with_retention(retention);
        let guards = selector
            .select(&directory, Some(&existing), 20, AnonymityPolicy::GuardPq)
            .expect("active directory");
        assert_eq!(guards.len(), 2);
        assert_eq!(guards.guards()[0].relay_id, relay_id(0x10));
        assert_eq!(guards.guards()[1].relay_id, relay_id(0x11));
        assert_eq!(guards.guards()[0].pinned_at_unix, 20);
        assert_eq!(guards.guards()[1].pinned_at_unix, 20);
    }
    #[test]
    fn selector_prioritises_pq_guards_when_policy_requires() {
        let directory = RelayDirectory::new(vec![
            pq_entry_descriptor(0x01, 10, vec![Endpoint::new("soranet://pq-1", 0)]),
            entry_descriptor(0x02, 20, vec![Endpoint::new("soranet://classical-1", 0)]),
            pq_entry_descriptor(0x03, 5, vec![Endpoint::new("soranet://pq-2", 0)]),
        ]);
        let selector = GuardSelector::new(NonZeroUsize::new(2).expect("non-zero"));
        let guards = selector
            .select(&directory, None, 100, AnonymityPolicy::GuardPq)
            .expect("active directory");
        assert_eq!(guards.len(), 2);
        assert!(guards.guards()[0].is_pq_capable());
        assert!(guards.guards()[1].is_pq_capable());
    }
    #[test]
    fn selector_replaces_classical_guard_when_pq_available() {
        let directory = RelayDirectory::new(vec![
            pq_entry_descriptor(0x01, 50, vec![Endpoint::new("soranet://pq-guard", 0)]),
            entry_descriptor(
                0x02,
                100,
                vec![Endpoint::new("soranet://classical-guard", 0)],
            ),
        ]);
        let existing = GuardSet::new(vec![GuardRecord {
            relay_id: relay_id(0x02),
            pinned_at_unix: 0,
            endpoint: Endpoint::new("soranet://classical-old", 0),
            guard_weight: 100,
            bandwidth_bytes_per_sec: 0,
            reputation_weight: 0,
            certificate: None,
            path_metadata: PathMetadata::default(),
        }]);
        let selector = GuardSelector::new(NonZeroUsize::new(1).expect("non-zero"));
        let guards = selector
            .select(&directory, Some(&existing), 10, AnonymityPolicy::GuardPq)
            .expect("active directory");
        assert_eq!(guards.len(), 1);
        assert_eq!(guards.guards()[0].relay_id, relay_id(0x01));
        assert!(guards.guards()[0].is_pq_capable());
    }
    #[test]
    fn selector_ignores_classical_when_pq_supply_sufficient() {
        let directory = RelayDirectory::new(vec![
            pq_entry_descriptor(0x01, 80, vec![Endpoint::new("soranet://pq-1", 0)]),
            pq_entry_descriptor(0x02, 70, vec![Endpoint::new("soranet://pq-2", 0)]),
            pq_entry_descriptor(0x03, 60, vec![Endpoint::new("soranet://pq-3", 0)]),
            entry_descriptor(
                0x04,
                90,
                vec![Endpoint::new("soranet://classical-guard", 0)],
            ),
        ]);
        let selector = GuardSelector::new(NonZeroUsize::new(2).expect("non-zero"));
        let guard_set = selector
            .select(&directory, None, 5, AnonymityPolicy::GuardPq)
            .expect("active directory");
        assert_eq!(guard_set.len(), 2);
        assert!(guard_set.guards().iter().all(GuardRecord::is_pq_capable));
        let guard_set_majority = selector
            .select(&directory, None, 5, AnonymityPolicy::MajorityPq)
            .expect("active directory");
        assert_eq!(guard_set_majority.len(), 2);
        assert!(
            guard_set_majority
                .guards()
                .iter()
                .all(GuardRecord::is_pq_capable)
        );
    }
    #[test]
    fn guard_set_persistence_roundtrip() {
        let guards = GuardSet::new(vec![
            GuardRecord {
                relay_id: relay_id(0xAA),
                pinned_at_unix: 42,
                endpoint: Endpoint::new("soranet://persist-1", 0),
                guard_weight: 90,
                bandwidth_bytes_per_sec: 0,
                reputation_weight: 0,
                certificate: None,
                path_metadata: PathMetadata::default(),
            },
            GuardRecord {
                relay_id: relay_id(0xBB),
                pinned_at_unix: 84,
                endpoint: Endpoint::new("soranet://persist-2", 2),
                guard_weight: 80,
                bandwidth_bytes_per_sec: 0,
                reputation_weight: 0,
                certificate: None,
                path_metadata: PathMetadata::default(),
            },
        ]);
        let key = GuardCacheKey::from_bytes([0x5A; 32]).expect("non-zero cache key");
        let bytes = guards.encode_authenticated(&key).expect("encode guard set");
        let decoded = GuardSet::decode_authenticated(&bytes, &key).expect("decode guard set");
        assert_eq!(decoded, guards);
        let envelope: GuardSetEnvelopeV8 =
            decode_from_bytes_with_limits(&bytes, GUARD_CACHE_OUTER_DECODE_LIMITS_V1)
                .expect("bounded outer frame");
        let outer_header = norito::core::Header::read(bytes.as_slice()).unwrap();
        let inner_header = norito::core::Header::read(envelope.payload.as_slice()).unwrap();
        assert_eq!(
            outer_header.schema,
            norito::core::schema_hash_for_name("sorafs_orchestrator::soranet::GuardSetEnvelopeV8")
        );
        assert_eq!(
            inner_header.schema,
            norito::core::schema_hash_for_name("sorafs_orchestrator::soranet::GuardSetPayloadV8")
        );
        assert_ne!(outer_header.schema, inner_header.schema);
        let payload: GuardSetPayloadV8 =
            decode_from_bytes_with_limits(&envelope.payload, GUARD_CACHE_INNER_DECODE_LIMITS_V1)
                .expect("bounded inner frame");
        assert_eq!(to_bytes(&payload).unwrap(), envelope.payload);
        assert_eq!(to_bytes(&envelope).unwrap(), bytes);
        assert!(matches!(
            decode_from_bytes_with_limits::<GuardSetPayloadV8>(
                &bytes,
                GUARD_CACHE_INNER_DECODE_LIMITS_V1
            ),
            Err(norito::Error::SchemaMismatch)
        ));
    }
    #[test]
    fn guard_cache_tag_reports_rng_failure() {
        let key = GuardCacheKey::from_bytes([0xA5; 32]).expect("non-zero cache key");
        let mut rng = FailingTryRng;
        match GuardCacheTag::generate_with_rng(&key, b"guard payload", &mut rng) {
            Err(GuardSetPersistenceError::RandomBytes { operation, message }) => {
                assert_eq!(operation, "generating guard cache tag nonce");
                assert!(message.contains("failing guard cache RNG"));
            }
            Ok(_) => panic!("RNG failure must be reported"),
            Err(other) => panic!("expected RNG failure, got {other:?}"),
        }
    }
    #[test]
    fn circuit_manager_builds_circuits_per_guard() {
        let guard_a = GuardRecord {
            relay_id: relay_id(0x01),
            pinned_at_unix: 100,
            endpoint: Endpoint::new("soranet://guard-a", 0),
            guard_weight: 120,
            bandwidth_bytes_per_sec: 0,
            reputation_weight: 0,
            certificate: Some(pq_test_bundle(relay_id(0x01))),
            path_metadata: PathMetadata::default(),
        };
        let guard_b = GuardRecord {
            relay_id: relay_id(0x02),
            pinned_at_unix: 200,
            endpoint: Endpoint::new("soranet://guard-b", 1),
            guard_weight: 110,
            bandwidth_bytes_per_sec: 0,
            reputation_weight: 0,
            certificate: Some(pq_test_bundle(relay_id(0x02))),
            path_metadata: PathMetadata::default(),
        };
        let guard_set = GuardSet::new(vec![guard_a.clone(), guard_b.clone()]);
        let directory = RelayDirectory::new(vec![
            descriptor_for_guard(&guard_a),
            descriptor_for_guard(&guard_b),
            middle_descriptor(0x10, 50, true, 0),
            exit_descriptor(0x20, 60, true, 0),
            exit_descriptor(0x21, 55, true, 1),
        ]);
        let mut manager = CircuitManager::new(CircuitManagerConfig::new(Duration::from_secs(60)));
        let events = manager
            .refresh(&directory, &guard_set, 1_000, AnonymityPolicy::GuardPq)
            .expect("build circuits");
        assert_eq!(events.len(), 2);
        let circuits = manager.active_circuits();
        assert_eq!(circuits.len(), 2);
        let entry_ids: BTreeSet<[u8; 32]> =
            circuits.iter().map(|info| info.entry.relay_id).collect();
        assert!(entry_ids.contains(&guard_a.relay_id));
        assert!(entry_ids.contains(&guard_b.relay_id));
    }
    #[test]
    fn circuit_manager_rotates_on_ttl() {
        let guard = GuardRecord {
            relay_id: relay_id(0x03),
            pinned_at_unix: 50,
            endpoint: Endpoint::new("soranet://guard-rot", 0),
            guard_weight: 115,
            bandwidth_bytes_per_sec: 0,
            reputation_weight: 0,
            certificate: Some(pq_test_bundle(relay_id(0x03))),
            path_metadata: PathMetadata::default(),
        };
        let guard_set = GuardSet::new(vec![guard.clone()]);
        let directory = RelayDirectory::new(vec![
            descriptor_for_guard(&guard),
            middle_descriptor(0x12, 45, true, 0),
            exit_descriptor(0x22, 70, true, 0),
        ]);
        let ttl = Duration::from_secs(5);
        let mut manager = CircuitManager::new(CircuitManagerConfig::new(ttl));
        let first_events = manager
            .refresh(&directory, &guard_set, 10, AnonymityPolicy::GuardPq)
            .expect("initial build");
        assert_eq!(first_events.len(), 1);
        let initial_circuit = manager
            .active_circuits()
            .into_iter()
            .next()
            .expect("active circuit");
        assert_eq!(initial_circuit.entry.relay_id, guard.relay_id);
        assert!(manager.record_latency(initial_circuit.id, Duration::from_millis(48)));
        assert!(manager.record_latency(initial_circuit.id, Duration::from_millis(52)));
        let later = 10 + ttl.as_secs() + 1;
        let events = manager
            .refresh(&directory, &guard_set, later, AnonymityPolicy::GuardPq)
            .expect("rotate circuit");
        let retired = events
            .iter()
            .filter(|event| matches!(event, CircuitEvent::Retired { .. }))
            .count();
        let built = events
            .iter()
            .filter(|event| matches!(event, CircuitEvent::Built { .. }))
            .count();
        assert_eq!(retired, 1);
        assert_eq!(built, 1);
        let history = manager.rotation_history();
        assert_eq!(history.len(), 1);
        let record = &history[0];
        assert_eq!(record.reason, CircuitRetirementReason::Expired);
        let latency = record
            .latency
            .as_ref()
            .expect("latency snapshot present after samples");
        assert_eq!(latency.samples, 2);
        assert!(latency.average_ms >= 48.0 && latency.average_ms <= 52.0);
        assert_eq!(latency.min_ms, 48);
        assert_eq!(latency.max_ms, 52);
    }
    #[test]
    fn circuit_manager_teardown_all_records_manual_shutdown() {
        let guard_a = GuardRecord {
            relay_id: relay_id(0x05),
            pinned_at_unix: 120,
            endpoint: Endpoint::new("soranet://guard-a", 0),
            guard_weight: 105,
            bandwidth_bytes_per_sec: 0,
            reputation_weight: 0,
            certificate: Some(pq_test_bundle(relay_id(0x05))),
            path_metadata: PathMetadata::default(),
        };
        let guard_b = GuardRecord {
            relay_id: relay_id(0x06),
            pinned_at_unix: 180,
            endpoint: Endpoint::new("soranet://guard-b", 0),
            guard_weight: 95,
            bandwidth_bytes_per_sec: 0,
            reputation_weight: 0,
            certificate: None,
            path_metadata: PathMetadata::default(),
        };
        let guard_set = GuardSet::new(vec![guard_a.clone(), guard_b.clone()]);
        let directory = RelayDirectory::new(vec![
            descriptor_for_guard(&guard_a),
            descriptor_for_guard(&guard_b),
            middle_descriptor(0x30, 70, true, 0),
            exit_descriptor(0x40, 80, true, 0),
            exit_descriptor(0x41, 75, true, 1),
        ]);
        let mut manager = CircuitManager::new(CircuitManagerConfig::new(Duration::from_secs(120)));
        manager
            .refresh(&directory, &guard_set, 1_000, AnonymityPolicy::GuardPq)
            .expect("build initial circuits");
        let active = manager.active_circuits();
        assert_eq!(active.len(), 2);
        let mut expected_latencies = BTreeMap::new();
        for (idx, circuit) in active.iter().enumerate() {
            let millis = if idx == 0 { 55 } else { 62 };
            assert!(manager.record_latency(circuit.id, Duration::from_millis(millis)));
            expected_latencies.insert(circuit.entry.relay_id, millis);
        }
        let retired_at = 2_000;
        let records = manager.teardown_all(retired_at);
        assert_eq!(records.len(), expected_latencies.len());
        assert!(manager.active_circuits().is_empty());
        for record in &records {
            assert_eq!(record.reason, CircuitRetirementReason::ManualTeardown);
            assert_eq!(record.retired_at_unix, retired_at);
            let snapshot = record
                .latency
                .as_ref()
                .expect("latency snapshot recorded during teardown");
            assert_eq!(snapshot.samples, 1);
            let expected = expected_latencies
                .get(&record.info.entry.relay_id)
                .copied()
                .expect("expected latency entry for relay");
            assert_eq!(snapshot.min_ms, expected);
            assert_eq!(snapshot.max_ms, expected);
            assert!(
                (snapshot.average_ms - expected as f64).abs() < f64::EPSILON,
                "expected average {} for relay {:?}, got {}",
                expected,
                record.info.entry.relay_id,
                snapshot.average_ms
            );
        }
        assert_eq!(manager.rotation_history().len(), records.len());
        for record in manager.rotation_history() {
            assert_eq!(record.reason, CircuitRetirementReason::ManualTeardown);
            assert!(record.latency.is_some());
        }
    }
    #[test]
    fn circuit_manager_soak_maintains_latency_stability() {
        let guard = GuardRecord {
            relay_id: relay_id(0x04),
            pinned_at_unix: 75,
            endpoint: Endpoint::new("soranet://guard-soak", 0),
            guard_weight: 102,
            bandwidth_bytes_per_sec: 0,
            reputation_weight: 0,
            certificate: Some(pq_test_bundle(relay_id(0x04))),
            path_metadata: PathMetadata::default(),
        };
        let guard_set = GuardSet::new(vec![guard.clone()]);
        let directory = RelayDirectory::new(vec![
            descriptor_for_guard(&guard),
            middle_descriptor(0x13, 55, true, 0),
            exit_descriptor(0x23, 65, true, 0),
        ]);
        let ttl = Duration::from_secs(2);
        let mut manager = CircuitManager::new(CircuitManagerConfig::new(ttl));
        let mut now = 0u64;
        let mut averages = Vec::new();
        for rotation in 0..3 {
            if manager.active_circuits().is_empty() {
                let events = manager
                    .refresh(&directory, &guard_set, now, AnonymityPolicy::GuardPq)
                    .expect("build circuit");
                assert!(
                    events
                        .iter()
                        .any(|event| matches!(event, CircuitEvent::Built { .. }))
                );
            }
            let circuit = manager
                .active_circuits()
                .into_iter()
                .next()
                .expect("circuit available");
            let base = 50 + rotation as u64;
            for sample in [base, base + 2, base - 1] {
                assert!(manager.record_latency(circuit.id, Duration::from_millis(sample)));
            }
            now += ttl.as_secs() + 1;
            let events = manager
                .refresh(&directory, &guard_set, now, AnonymityPolicy::GuardPq)
                .expect("rotate circuit");
            let retired_avg = events
                .iter()
                .filter_map(|event| match event {
                    CircuitEvent::Retired { record } => {
                        record.latency.as_ref().map(|snap| snap.average_ms)
                    }
                    _ => None,
                })
                .next()
                .expect("retired circuit latency present");
            averages.push(retired_avg);
        }
        assert_eq!(averages.len(), 3);
        let min = averages
            .iter()
            .fold(f64::INFINITY, |acc, &value| acc.min(value));
        let max = averages
            .iter()
            .fold(f64::NEG_INFINITY, |acc, &value| acc.max(value));
        assert!(
            (max - min) <= 5.0,
            "latency drift exceeded threshold: {max} - {min} > 5ms"
        );
        assert!(
            manager.rotation_history().len() >= 3,
            "expected at least three rotation records"
        );
    }
    #[test]
    fn provider_support_helpers_match_metadata() {
        use sorafs_car::multi_fetch::{FetchProvider, ProviderMetadata, TransportHint};
        let mut pq_metadata = ProviderMetadata::new();
        pq_metadata.capability_names = vec!["soranet_pq_strict".into()];
        pq_metadata.transport_hints = vec![TransportHint {
            protocol: "soranet".into(),
            protocol_id: 3,
            priority: 0,
        }];
        let pq_provider = FetchProvider::new("pq-provider").with_metadata(pq_metadata);
        let mut classical_metadata = ProviderMetadata::new();
        classical_metadata.capability_names = vec!["soranet_classical".into()];
        classical_metadata.transport_hints = vec![TransportHint {
            protocol: "soranet".into(),
            protocol_id: 3,
            priority: 0,
        }];
        let classical_provider =
            FetchProvider::new("classic-provider").with_metadata(classical_metadata);
        assert!(crate::provider_supports_soranet(&pq_provider));
        assert!(crate::provider_supports_pq(&pq_provider));
        assert!(crate::provider_supports_soranet(&classical_provider));
        assert!(!crate::provider_supports_pq(&classical_provider));
    }
    #[test]
    fn endpoint_tag_roundtrip() {
        let tag = EndpointTag::from_label("norito-stream").expect("parse norito-stream tag");
        assert_eq!(tag, EndpointTag::NoritoStream);
        assert_eq!(tag.as_label(), "norito-stream");
        assert!(EndpointTag::from_label("unknown-tag").is_err());
    }
    #[test]
    fn circuit_hop_selection_preserves_rank_and_eligibility() {
        let avoided_asn = 64512;
        // IDs are scrambled so input order cannot supply the expected ranking.
        let cases = [
            (8, false, None, Some(10), true, 1),
            (5, false, None, Some(10), false, 100),
            (3, false, Some(avoided_asn), Some(0), true, 100),
            (9, true, Some(avoided_asn), None, false, 0),
            (7, false, None, Some(10), true, 2),
            (4, false, None, Some(u32::MAX), true, 100),
            (6, false, None, Some(10), true, 2),
            (2, false, None, None, true, 100),
        ];
        let mut entries: Vec<_> = cases
            .into_iter()
            .map(|(id, validator_lane, asn, avg_rtt_ms, pq, weight)| {
                let mut relay = middle_descriptor(id, weight, pq, 0);
                relay.path_metadata = PathMetadata {
                    validator_lane,
                    asn,
                    avg_rtt_ms,
                    ..PathMetadata::default()
                };
                relay
            })
            .collect();
        let mut expired = middle_descriptor(10, u32::MAX, true, 0);
        expired
            .certificate
            .as_mut()
            .unwrap()
            .certificate
            .valid_until = 5;
        entries.push(expired);
        entries.push(entry_descriptor(11, u32::MAX, Vec::new()));
        entries.push(exit_descriptor(12, u32::MAX, true, 0));

        let directory = RelayDirectory::new(entries);
        let avoid = HashSet::from([avoided_asn]);
        for (policy, expected) in [
            (AnonymityPolicy::GuardPq, &[9, 6, 7, 8, 5, 4, 2, 3][..]),
            (AnonymityPolicy::StrictPq, &[6, 7, 8, 4, 2, 3][..]),
        ] {
            let mut selected = Vec::new();
            let mut next = || {
                let relay = select_relay(
                    &directory,
                    |relay| relay.roles.middle && !selected.contains(&relay.relay_id),
                    5,
                    policy,
                    &avoid,
                )?;
                selected.push(relay.relay_id);
                Some(relay.relay_id)
            };
            for &id in expected {
                assert_eq!(next(), Some(relay_id(id)));
            }
            assert_eq!(next(), None);
        }
    }
    #[test]
    fn descriptor_prefers_tagged_endpoint_for_exit() {
        let descriptor = RelayDescriptor {
            relay_id: relay_id(0xA1),
            guard_weight: 5,
            bandwidth_bytes_per_sec: 0,
            reputation_weight: 0,
            roles: RelayRoles::new(false, false, true),
            endpoints: vec![
                Endpoint::new("soranet://exit-default", 0),
                Endpoint::with_tags("soranet://exit-norito", 1, vec![EndpointTag::NoritoStream]),
            ],
            certificate: None,
            path_metadata: PathMetadata::default(),
        };
        let relay = descriptor_to_circuit_relay(&descriptor, Some(EndpointTag::NoritoStream), 0);
        assert_eq!(relay.endpoint.url, "soranet://exit-norito");
        let fallback = descriptor_to_circuit_relay(&descriptor, None, 0);
        assert_eq!(fallback.endpoint.url, "soranet://exit-default");
    }
    #[test]
    fn preferred_endpoint_uses_first_minimum_and_primary_fallback() {
        let mut relay = entry_descriptor(1, 0, Vec::new());
        let tag = EndpointTag::NoritoStream;
        assert_eq!(relay.preferred_endpoint(Some(tag)), None);
        relay.endpoints = vec![
            Endpoint::new("soranet://z", 0),
            Endpoint::new("soranet://a", 0),
        ];
        assert_eq!(
            relay.preferred_endpoint(Some(tag)),
            Some(&relay.endpoints[1])
        );
        relay.endpoints.extend([
            Endpoint::with_tags("soranet://a", 2, vec![tag]),
            Endpoint::with_tags("soranet://z", 1, vec![tag]),
            Endpoint::with_tags("soranet://b", 1, vec![tag]),
            Endpoint::with_tags("soranet://b", 1, vec![tag, tag]),
        ]);
        assert_eq!(
            relay.preferred_endpoint(Some(tag)),
            Some(&relay.endpoints[4])
        );
    }
    #[test]
    fn path_hints_enrich_directory_metadata() {
        let relay_id = relay_id(0xEF);
        let mut directory = RelayDirectory::new(vec![RelayDescriptor {
            relay_id,
            guard_weight: 100,
            bandwidth_bytes_per_sec: 0,
            reputation_weight: 0,
            roles: RelayRoles::new(true, true, true),
            endpoints: vec![Endpoint::new("soranet://hinted", 0)],
            certificate: None,
            path_metadata: PathMetadata::default(),
        }]);
        let hint = RelayPathHint {
            relay_id,
            avg_rtt_ms: Some(22),
            region: Some("us-west".to_string()),
            asn: Some(64_512),
            validator_lane: true,
        };
        let report = directory.apply_path_hints(&[hint]);
        assert_eq!(report.applied, 1);
        assert!(report.missing.is_empty());
        let metadata = &directory.entries()[0].path_metadata;
        assert_eq!(metadata.avg_rtt_ms, Some(22));
        assert_eq!(metadata.region.as_deref(), Some("us-west"));
        assert_eq!(metadata.asn, Some(64_512));
        assert!(metadata.validator_lane);
    }
    #[test]
    fn selector_rechecks_the_diverse_tail_when_classical_slots_fill() {
        // RTT fixes the rank, independently of PQ capability. Relay 5 can
        // initially supply diversity, then relays 0 and 3 use both classical slots.
        let relays = [
            (false, 1),
            (false, 1),
            (true, 2),
            (false, 3),
            (true, 1),
            (false, 4),
        ]
        .into_iter()
        .enumerate()
        .map(|(rank, (pq, asn))| {
            let id = rank as u8;
            let endpoints = vec![Endpoint::new("soranet://entry", 0)];
            let mut relay = if pq {
                pq_entry_descriptor(id, 1, endpoints)
            } else {
                entry_descriptor(id, 1, endpoints)
            };
            relay.path_metadata.asn = Some(asn);
            relay.path_metadata.avg_rtt_ms = Some(u32::from(id));
            relay
        })
        .collect();
        let directory = RelayDirectory::new(relays);
        let guards = GuardSelector::new(NonZeroUsize::new(4).unwrap())
            .select(&directory, None, 5, AnonymityPolicy::GuardPq)
            .unwrap();
        let ids: Vec<_> = guards.iter().map(|guard| guard.relay_id[0]).collect();
        assert_eq!(ids, [0, 2, 3, 4]);
    }

    #[test]
    fn diversity_cursor_matches_forward_suffix_search() {
        let relays: Vec<_> = (0..16u8)
            .map(|id| {
                let mut relay = entry_descriptor(id, 1, Vec::new());
                relay.path_metadata.asn = (id % 3 != 0).then_some(u32::from(id % 4));
                relay.path_metadata.region = (id % 4 != 0).then(|| (id % 3).to_string());
                relay
            })
            .collect();
        let candidates: Vec<_> = relays
            .iter()
            .enumerate()
            .map(|(index, descriptor)| GuardCandidate {
                descriptor,
                score: 0,
                pq_capable: index % 3 == 0,
            })
            .collect();

        for last_classical_slot in 0..=candidates.len() {
            let mut end = candidates.len();
            let mut used_asn = HashSet::new();
            let mut used_regions = HashSet::new();
            for (idx, current) in candidates.iter().enumerate() {
                let allow_classical = idx < last_classical_slot;
                let expected = candidates[idx + 1..].iter().any(|future| {
                    let path = &future.descriptor.path_metadata;
                    (allow_classical || future.pq_capable)
                        && (path.asn.iter().any(|asn| !used_asn.contains(asn))
                            || path
                                .region
                                .iter()
                                .any(|region| !used_regions.contains(region)))
                });
                assert_eq!(
                    has_diverse_future(
                        &candidates,
                        idx,
                        &mut end,
                        allow_classical,
                        &used_asn,
                        &used_regions
                    ),
                    expected,
                    "rank {idx}, classical cutoff {last_classical_slot}"
                );
                record_path_usage(
                    &current.descriptor.path_metadata,
                    &mut used_asn,
                    &mut used_regions,
                );
            }
        }
    }

    #[test]
    fn selector_prioritises_validator_and_asn_diversity() {
        let validator = RelayDescriptor {
            relay_id: relay_id(0x01),
            guard_weight: 160,
            bandwidth_bytes_per_sec: 0,
            reputation_weight: 0,
            roles: RelayRoles::new(true, true, true),
            endpoints: vec![Endpoint::new("soranet://validator", 0)],
            certificate: Some(pq_test_bundle(relay_id(0x01))),
            path_metadata: PathMetadata {
                avg_rtt_ms: Some(25),
                region: Some("us-east".to_string()),
                asn: Some(64_512),
                validator_lane: true,
            },
        };
        let same_asn = RelayDescriptor {
            relay_id: relay_id(0x02),
            guard_weight: 170,
            bandwidth_bytes_per_sec: 0,
            reputation_weight: 0,
            roles: RelayRoles::new(true, true, true),
            endpoints: vec![Endpoint::new("soranet://classic-fast", 0)],
            certificate: Some(pq_test_bundle(relay_id(0x02))),
            path_metadata: PathMetadata {
                avg_rtt_ms: Some(10),
                region: Some("us-east".to_string()),
                asn: Some(64_512),
                validator_lane: false,
            },
        };
        let diverse_asn = RelayDescriptor {
            relay_id: relay_id(0x03),
            guard_weight: 150,
            bandwidth_bytes_per_sec: 0,
            reputation_weight: 0,
            roles: RelayRoles::new(true, true, true),
            endpoints: vec![Endpoint::new("soranet://diverse", 0)],
            certificate: Some(pq_test_bundle(relay_id(0x03))),
            path_metadata: PathMetadata {
                avg_rtt_ms: Some(12),
                region: Some("us-west".to_string()),
                asn: Some(64_570),
                validator_lane: false,
            },
        };
        let directory = RelayDirectory::new(vec![validator, same_asn, diverse_asn]);
        let selector = GuardSelector::new(NonZeroUsize::new(2).expect("non-zero"));
        let guards = selector
            .select(&directory, None, 5, AnonymityPolicy::GuardPq)
            .expect("active directory");
        assert_eq!(guards.len(), 2);
        assert_eq!(guards.guards()[0].relay_id, relay_id(0x01));
        assert!(guards.guards()[0].path_metadata.validator_lane);
        assert_eq!(guards.guards()[1].relay_id, relay_id(0x03));
        assert_eq!(guards.guards()[1].path_metadata.asn, Some(64_570));
    }
}
