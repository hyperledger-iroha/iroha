//! Canonical configuration snapshots and operator update requests for Torii.
//!
//! These wire records have no dependency on node configuration or runtime services.
//! Field declaration order fixes JSON output order. Snapshots include nullable
//! fields. Updates omit absent overrides and preserve explicit resets and empty lists.

use core::num::{NonZero, NonZeroU32, NonZeroU64};
use iroha_crypto::PublicKey;
use iroha_data_model::{
    Level, compute::ComputePriceWeights, prelude::Quantity, soranet::vpn::VpnExitClassV1,
};
use iroha_model_base::name::Name;
use norito::{
    Error as NoritoError,
    json::{self, Arena, FastFromJson, FastJsonWrite, JsonDeserialize, TapeWalker},
};
use std::{collections::BTreeMap, str::FromStr};

fn required<T>(value: Option<T>, field: &str) -> Result<T, NoritoError> {
    value.ok_or_else(|| NoritoError::Message(format!("missing {field}")))
}

fn read_u8(w: &mut TapeWalker<'_>) -> Result<u8, NoritoError> {
    u8::try_from(w.parse_u64_inline()?).map_err(|_| NoritoError::Message("u8 overflow".into()))
}

fn read_u16(w: &mut TapeWalker<'_>) -> Result<u16, NoritoError> {
    u16::try_from(w.parse_u64_inline()?).map_err(|_| NoritoError::Message("u16 overflow".into()))
}

fn read_u32(w: &mut TapeWalker<'_>) -> Result<u32, NoritoError> {
    u32::try_from(w.parse_u64_inline()?).map_err(|_| NoritoError::Message("u32 overflow".into()))
}

fn read_i32(w: &mut TapeWalker<'_>) -> Result<i32, NoritoError> {
    i32::try_from(w.parse_i64_inline()?).map_err(|_| NoritoError::Message("i32 overflow".into()))
}

fn read_usize(w: &mut TapeWalker<'_>) -> Result<usize, NoritoError> {
    usize::try_from(w.parse_u64_inline()?)
        .map_err(|_| NoritoError::Message("usize overflow".into()))
}

/// P2P shaping profile selected by an operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaneProfile {
    /// Datacenter or validator shaping profile.
    Core,
    /// Constrained home connection shaping profile.
    Home,
}

impl LaneProfile {
    /// Parse the canonical profile label.
    #[must_use]
    pub fn parse_label(label: &str) -> Option<Self> {
        match label {
            "core" => Some(Self::Core),
            "home" => Some(Self::Home),
            _ => None,
        }
    }

    /// Return the canonical wire label.
    #[must_use]
    pub fn as_label(self) -> &'static str {
        match self {
            Self::Core => "core",
            Self::Home => "home",
        }
    }
}

impl<'a> FastFromJson<'a> for LaneProfile {
    fn parse(w: &mut TapeWalker<'a>, arena: &mut Arena) -> Result<Self, NoritoError> {
        let label = w.parse_string_ref_inline(arena)?;
        Self::parse_label(label.as_ref()).ok_or_else(|| {
            NoritoError::Message("lane_profile must be exactly `core` or `home`".into())
        })
    }
}

impl FastJsonWrite for LaneProfile {
    fn write_json(&self, out: &mut String) {
        self.as_label().write_json(out);
    }

    fn write_json_to(
        &self,
        out: &mut dyn json::JsonWriteSink,
    ) -> Result<(), json::BoundedJsonError> {
        self.as_label().write_json_to(out)
    }
}

fn parse_via_fast<T>(parser: &mut json::Parser<'_>) -> Result<T, json::Error>
where
    for<'a> T: FastFromJson<'a>,
{
    let input = parser.input();
    let start = parser.position();
    // Bound and validate exactly the next value before building the structural
    // tape. In particular, do not rebuild a tape for the entire enclosing
    // document for every element when this bridge is used under `Vec<T>`.
    let mut boundary = *parser;
    boundary.skip_value()?;
    let end = boundary.position();
    let subtree = input
        .get(start..end)
        .ok_or_else(|| json::Error::Message("JSON value bounds are not UTF-8 boundaries".into()))?;
    let mut walker = TapeWalker::new(subtree);
    walker.ensure_document_depth()?;
    let mut arena = Arena::new();
    let value =
        T::parse(&mut walker, &mut arena).map_err(|err| json::Error::Message(err.to_string()))?;
    walker.skip_ws();
    if walker.raw_pos() != subtree.len() {
        return Err(json::Error::Message(
            "fast JSON parser did not consume the exact JSON value".into(),
        ));
    }
    *parser = boundary;
    Ok(value)
}

// The typed and tape entry points must enforce the same field and depth rules.
macro_rules! deserialize_via_fast {
    ($($record:ty),+ $(,)?) => {
        $(
            impl JsonDeserialize for $record {
                fn json_deserialize(parser: &mut json::Parser<'_>) -> Result<Self, json::Error> {
                    parse_via_fast(parser)
                }
            }
        )+
    };
}

deserialize_via_fast!(
    Axt,
    ConfidentialGas,
    Configuration,
    ConfigurationUpdate,
    Consensus,
    Logger,
    Network,
    NetworkAcl,
    Nexus,
    Queue,
    SoranetHandshakePowSummary,
    SoranetHandshakePowUpdate,
    SoranetHandshakePuzzleSummary,
    SoranetHandshakePuzzleUpdate,
    SoranetHandshakeSummary,
    SoranetHandshakeUpdate,
    SoranetVpnSummary,
);

/// Decode each field name once. The callback consumes its value and decides
/// how this record handles unknown fields.
fn visit_fields<'a>(
    w: &mut TapeWalker<'a>,
    mut visit: impl FnMut(&mut TapeWalker<'a>, &str) -> Result<(), NoritoError>,
) -> Result<(), NoritoError> {
    w.expect_object_start()?;
    // Escaped keys need scratch space independent of nested value decoding.
    let mut keys = Arena::new();
    while !w.peek_object_end()? {
        keys.clear();
        let field = w.parse_string_ref_inline(&mut keys)?;
        w.expect_colon()?;
        visit(w, field.as_ref())?;
        w.finish_object_field()?;
    }
    w.expect_object_end()?;
    Ok(())
}

fn read_string(w: &mut TapeWalker<'_>, arena: &mut Arena) -> Result<String, NoritoError> {
    Ok(w.parse_string_ref_inline(arena)?.to_string())
}

fn read_nullable_string(
    w: &mut TapeWalker<'_>,
    arena: &mut Arena,
) -> Result<Option<String>, NoritoError> {
    if w.try_consume_null()? {
        Ok(None)
    } else {
        read_string(w, arena).map(Some)
    }
}

fn parse_public_key(key: &str) -> Result<PublicKey, NoritoError> {
    PublicKey::from_str(key).map_err(|_| NoritoError::Message("invalid public key".into()))
}

fn read_public_keys(w: &mut TapeWalker<'_>) -> Result<Vec<PublicKey>, NoritoError> {
    let keys: Vec<String> = w.deserialize_value()?;
    keys.into_iter().map(|key| parse_public_key(&key)).collect()
}

/// Subset of Iroha configuration returned to clients via the API.
#[derive(Debug, Clone, norito::derive::FastJsonWrite)]
pub struct Configuration {
    /// Peer public key.
    pub public_key: PublicKey,
    /// Logger configuration.
    pub logger: Logger,
    /// Network-related configuration.
    pub network: Network,
    /// Queue-related configuration.
    pub queue: Queue,
    /// Consensus-related configuration summary.
    pub consensus: Consensus,
    /// Read-only confidential verification gas schedule committed by the ZK policy.
    pub confidential_gas: ConfidentialGas,
    /// Transport-specific configuration summary.
    pub transport: Transport,
    /// Nexus-specific configuration snapshot.
    pub nexus: Nexus,
}

impl<'a> FastFromJson<'a> for Configuration {
    fn parse(w: &mut TapeWalker<'a>, arena: &mut Arena) -> Result<Self, NoritoError> {
        let mut public_key = None;
        let mut logger = None;
        let mut network = None;
        let mut queue = None;
        let mut consensus = None;
        let mut confidential_gas = None;
        let mut transport = None;
        let mut nexus = None;
        visit_fields(w, |w, field| {
            match field {
                "public_key" => {
                    let key = w.parse_string_ref_inline(arena)?;
                    public_key = Some(parse_public_key(key.as_ref())?);
                }
                "logger" => logger = Some(Logger::parse(w, arena)?),
                "network" => network = Some(Network::parse(w, arena)?),
                "queue" => queue = Some(Queue::parse(w, arena)?),
                "consensus" => consensus = Some(Consensus::parse(w, arena)?),
                "confidential_gas" => confidential_gas = Some(ConfidentialGas::parse(w, arena)?),
                "transport" => transport = Some(Transport::parse(w, arena)?),
                "nexus" => nexus = Some(Nexus::parse(w, arena)?),
                _ => w.skip_value()?,
            }
            Ok(())
        })?;
        Ok(Self {
            public_key: required(public_key, "public_key")?,
            logger: required(logger, "logger")?,
            network: required(network, "network")?,
            queue: required(queue, "queue")?,
            consensus: required(consensus, "consensus")?,
            confidential_gas: required(confidential_gas, "confidential_gas")?,
            transport: required(transport, "transport")?,
            nexus: required(nexus, "nexus")?,
        })
    }
}

/// Subset of the configuration that clients are allowed to update.
#[derive(Debug, Clone, norito::derive::FastJsonWrite)]
pub struct ConfigurationUpdate {
    /// Logger settings to update.
    pub logger: Logger,
    /// Optional P2P ACL update.
    #[norito(skip_serializing_if = "Option::is_none")]
    pub network_acl: Option<NetworkAcl>,
    /// Optional network update.
    #[norito(skip_serializing_if = "Option::is_none")]
    pub network: Option<NetworkUpdate>,
    /// Optional `SoraNet` handshake override.
    #[norito(skip_serializing_if = "Option::is_none")]
    pub soranet_handshake: Option<SoranetHandshakeUpdate>,
    /// Optional transport configuration override.
    #[norito(skip_serializing_if = "Option::is_none")]
    pub transport: Option<TransportUpdate>,
    /// Optional compute pricing override (governance bounded).
    #[norito(skip_serializing_if = "Option::is_none")]
    pub compute_pricing: Option<ComputePricingUpdate>,
}

impl<'a> FastFromJson<'a> for ConfigurationUpdate {
    fn parse(w: &mut TapeWalker<'a>, arena: &mut Arena) -> Result<Self, NoritoError> {
        let mut logger = None;
        let mut network_acl = None;
        let mut network = None;
        let mut soranet_handshake = None;
        let mut transport = None;
        let mut compute_pricing = None;
        visit_fields(w, |w, field| {
            match field {
                "logger" => logger = Some(Logger::parse(w, arena)?),
                "network_acl" => network_acl = Some(NetworkAcl::parse(w, arena)?),
                "network" => network = Some(NetworkUpdate::parse(w, arena)?),
                "confidential_gas" => {
                    return Err(NoritoError::Message(
                        "confidential_gas is read-only and cannot be updated at runtime".into(),
                    ));
                }
                "soranet_handshake" => {
                    soranet_handshake = Some(SoranetHandshakeUpdate::parse(w, arena)?);
                }
                "transport" => transport = Some(TransportUpdate::parse(w, arena)?),
                "compute_pricing" => compute_pricing = Some(ComputePricingUpdate::parse(w, arena)?),
                _ => w.skip_value()?,
            }
            Ok(())
        })?;
        Ok(Self {
            logger: required(logger, "logger")?,
            network_acl,
            network,
            soranet_handshake,
            transport,
            compute_pricing,
        })
    }
}

/// Logger configuration exposed to clients.
#[derive(Debug, Clone, norito::derive::FastJsonWrite)]
pub struct Logger {
    /// Global log level threshold.
    pub level: Level,
    /// Optional module-specific filters.
    pub filter: Option<String>,
}

impl<'a> FastFromJson<'a> for Logger {
    fn parse(w: &mut TapeWalker<'a>, arena: &mut Arena) -> Result<Self, NoritoError> {
        let mut level = None;
        let mut filter = None;
        visit_fields(w, |w, field| {
            match field {
                "level" => {
                    let label = w.parse_string_ref_inline(arena)?;
                    level = Some(match label.as_ref() {
                        "TRACE" => Level::TRACE,
                        "DEBUG" => Level::DEBUG,
                        "INFO" => Level::INFO,
                        "WARN" => Level::WARN,
                        "ERROR" => Level::ERROR,
                        _ => return Err(NoritoError::Message("invalid level".into())),
                    });
                }
                "filter" => filter = read_nullable_string(w, arena)?,
                _ => w.skip_value()?,
            }
            Ok(())
        })?;
        Ok(Self {
            level: required(level, "level")?,
            filter,
        })
    }
}

/// Selected queue configuration exposed to clients.
#[derive(Debug, Clone, Copy, norito::derive::FastJsonWrite)]
pub struct Queue {
    /// Maximum number of transactions kept in the queue.
    pub capacity: NonZero<usize>,
    /// Estimated maximum retained queue memory budget in bytes.
    pub max_retained_bytes: NonZeroU64,
}

impl<'a> FastFromJson<'a> for Queue {
    fn parse(w: &mut TapeWalker<'a>, _arena: &mut Arena) -> Result<Self, NoritoError> {
        let mut capacity = None;
        let mut max_retained_bytes = None;
        visit_fields(w, |w, field| {
            match field {
                "capacity" => capacity = NonZero::new(read_usize(w)?),
                "max_retained_bytes" => max_retained_bytes = NonZeroU64::new(w.parse_u64_inline()?),
                _ => w.skip_value()?,
            }
            Ok(())
        })?;
        Ok(Self {
            capacity: required(capacity, "capacity")?,
            max_retained_bytes: required(max_retained_bytes, "max_retained_bytes")?,
        })
    }
}

/// Consensus configuration summary exposed via the client API.
#[derive(Debug, Clone, norito::derive::FastJsonWrite)]
pub struct Consensus {
    /// Fixed live consensus protocol revision.
    pub protocol_version: u32,
    /// Node-local participation role.
    pub role: String,
}

impl<'a> FastFromJson<'a> for Consensus {
    fn parse(w: &mut TapeWalker<'a>, arena: &mut Arena) -> Result<Self, NoritoError> {
        let mut protocol_version = None;
        let mut role = None;
        visit_fields(w, |w, field| {
            match field {
                "protocol_version" => {
                    protocol_version =
                        Some(u32::try_from(w.parse_u64_inline()?).map_err(|_| {
                            NoritoError::Message("protocol_version too large".into())
                        })?);
                }
                "role" => role = Some(read_string(w, arena)?),
                _ => w.skip_value()?,
            }
            Ok(())
        })?;
        Ok(Self {
            protocol_version: required(protocol_version, "protocol_version")?,
            role: required(role, "role")?,
        })
    }
}

/// Client-facing confidential gas schedule parameters.
#[derive(Debug, Clone, Copy, norito::derive::FastJsonWrite)]
pub struct ConfidentialGas {
    /// Base verify cost for a confidential proof.
    pub proof_base: u64,
    /// Cost per public input field element.
    pub per_public_input: u64,
    /// Cost per proof byte.
    pub per_proof_byte: u64,
    /// Cost per nullifier.
    pub per_nullifier: u64,
    /// Cost per commitment.
    pub per_commitment: u64,
}

impl<'a> FastFromJson<'a> for ConfidentialGas {
    fn parse(w: &mut TapeWalker<'a>, _arena: &mut Arena) -> Result<Self, NoritoError> {
        let mut proof_base = None;
        let mut per_public_input = None;
        let mut per_proof_byte = None;
        let mut per_nullifier = None;
        let mut per_commitment = None;
        visit_fields(w, |w, field| {
            match field {
                "proof_base" => proof_base = Some(w.parse_u64_inline()?),
                "per_public_input" => per_public_input = Some(w.parse_u64_inline()?),
                "per_proof_byte" => per_proof_byte = Some(w.parse_u64_inline()?),
                "per_nullifier" => per_nullifier = Some(w.parse_u64_inline()?),
                "per_commitment" => per_commitment = Some(w.parse_u64_inline()?),
                _ => w.skip_value()?,
            }
            Ok(())
        })?;
        Ok(Self {
            proof_base: required(proof_base, "proof_base")?,
            per_public_input: required(per_public_input, "per_public_input")?,
            per_proof_byte: required(per_proof_byte, "per_proof_byte")?,
            per_nullifier: required(per_nullifier, "per_nullifier")?,
            per_commitment: required(per_commitment, "per_commitment")?,
        })
    }
}

/// Nexus configuration summary exposed via the client API.
#[derive(Debug, Clone, Copy, norito::derive::FastJsonWrite)]
pub struct Nexus {
    /// AXT expiry/cache/replay guardrails.
    pub axt: Axt,
}

impl<'a> FastFromJson<'a> for Nexus {
    fn parse(w: &mut TapeWalker<'a>, arena: &mut Arena) -> Result<Self, NoritoError> {
        let mut axt = None;
        visit_fields(w, |w, field| {
            match field {
                "axt" => axt = Some(Axt::parse(w, arena)?),
                _ => w.skip_value()?,
            }
            Ok(())
        })?;
        Ok(Self {
            axt: required(axt, "axt")?,
        })
    }
}

/// AXT timing/cache configuration surfaced to SDKs.
#[derive(Debug, Clone, Copy, norito::derive::FastJsonWrite)]
pub struct Axt {
    /// Slot length used when deriving expiry slots.
    pub slot_length_ms: NonZeroU64,
    /// Maximum tolerated wall-clock skew when enforcing expiry.
    pub max_clock_skew_ms: u64,
    /// Number of slots to retain cached proofs for reuse and replay rejection.
    pub proof_cache_ttl_slots: NonZeroU64,
    /// Number of slots to retain handle usage for replay rejection across restarts/peers.
    pub replay_retention_slots: NonZeroU64,
}

impl<'a> FastFromJson<'a> for Axt {
    fn parse(w: &mut TapeWalker<'a>, _arena: &mut Arena) -> Result<Self, NoritoError> {
        let mut slot_length_ms = None;
        let mut max_clock_skew_ms = None;
        let mut proof_cache_ttl_slots = None;
        let mut replay_retention_slots = None;
        visit_fields(w, |w, field| {
            match field {
                "slot_length_ms" => slot_length_ms = NonZeroU64::new(w.parse_u64_inline()?),
                "max_clock_skew_ms" => max_clock_skew_ms = Some(w.parse_u64_inline()?),
                "proof_cache_ttl_slots" => {
                    proof_cache_ttl_slots = NonZeroU64::new(w.parse_u64_inline()?);
                }
                "replay_retention_slots" => {
                    replay_retention_slots = NonZeroU64::new(w.parse_u64_inline()?);
                }
                _ => w.skip_value()?,
            }
            Ok(())
        })?;
        Ok(Self {
            slot_length_ms: required(slot_length_ms, "slot_length_ms")?,
            max_clock_skew_ms: required(max_clock_skew_ms, "max_clock_skew_ms")?,
            proof_cache_ttl_slots: required(proof_cache_ttl_slots, "proof_cache_ttl_slots")?,
            replay_retention_slots: required(replay_retention_slots, "replay_retention_slots")?,
        })
    }
}

/// Transport configuration summary exposed via the client API.
#[derive(Debug, Clone, norito::derive::FastJsonWrite)]
pub struct Transport {
    /// Norito-RPC rollout summary.
    pub norito_rpc: NoritoRpcSummary,
}

impl<'a> FastFromJson<'a> for Transport {
    fn parse(w: &mut TapeWalker<'a>, arena: &mut Arena) -> Result<Self, NoritoError> {
        let mut norito_rpc = None;
        visit_fields(w, |w, field| {
            match field {
                "norito_rpc" => norito_rpc = Some(NoritoRpcSummary::parse(w, arena)?),
                _ => w.skip_value()?,
            }
            Ok(())
        })?;
        Ok(Self {
            norito_rpc: required(norito_rpc, "norito_rpc")?,
        })
    }
}

/// Partial transport update payload.
#[derive(Debug, Clone, Default, norito::derive::FastJsonWrite)]
pub struct TransportUpdate {
    /// Optional Norito-RPC update.
    #[norito(skip_serializing_if = "Option::is_none")]
    pub norito_rpc: Option<NoritoRpcUpdate>,
}

impl<'a> FastFromJson<'a> for TransportUpdate {
    fn parse(w: &mut TapeWalker<'a>, arena: &mut Arena) -> Result<Self, NoritoError> {
        let mut update = Self::default();
        visit_fields(w, |w, field| {
            if field == "norito_rpc" {
                update.norito_rpc = Some(NoritoRpcUpdate::parse(w, arena)?);
            } else {
                w.skip_value()?;
            }
            Ok(())
        })?;
        Ok(update)
    }
}

/// Norito-RPC summary (enable flag, stage, allowlist metadata).
#[derive(Debug, Clone, norito::derive::FastJsonWrite)]
pub struct NoritoRpcSummary {
    /// Master enable switch for Norito-RPC decoding.
    pub enabled: bool,
    /// Rollout stage label (`disabled`, `canary`, `ga`).
    pub stage: String,
    /// Whether ingress requires mTLS for Norito-RPC traffic.
    pub require_mtls: bool,
    /// Number of tokens currently allowlisted for canary access.
    pub canary_allowlist_size: usize,
}

impl<'a> FastFromJson<'a> for NoritoRpcSummary {
    fn parse(w: &mut TapeWalker<'a>, arena: &mut Arena) -> Result<Self, NoritoError> {
        let mut enabled = None;
        let mut stage = None;
        let mut require_mtls = None;
        let mut allow_size = None;
        visit_fields(w, |w, field| {
            match field {
                "enabled" => enabled = Some(w.parse_bool_inline()?),
                "stage" => stage = Some(read_string(w, arena)?),
                "require_mtls" => require_mtls = Some(w.parse_bool_inline()?),
                "canary_allowlist_size" => {
                    let raw = w.parse_u64_inline()?;
                    let converted = usize::try_from(raw).map_err(|_| {
                        NoritoError::Message(
                            "canary_allowlist_size exceeds platform usize bounds".into(),
                        )
                    })?;
                    allow_size = Some(converted);
                }
                _ => w.skip_value()?,
            }
            Ok(())
        })?;
        Ok(Self {
            enabled: required(enabled, "enabled")?,
            stage: required(stage, "stage")?,
            require_mtls: required(require_mtls, "require_mtls")?,
            canary_allowlist_size: required(allow_size, "canary_allowlist_size")?,
        })
    }
}

/// Norito-RPC transport update payload.
#[derive(Debug, Clone, Default, norito::derive::FastJsonWrite)]
pub struct NoritoRpcUpdate {
    /// Optional enable toggle override.
    #[norito(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// Optional mTLS requirement flag override.
    #[norito(skip_serializing_if = "Option::is_none")]
    pub require_mtls: Option<bool>,
    /// Optional replacement allowlist for canary access (empty vector clears the list).
    #[norito(skip_serializing_if = "Option::is_none")]
    pub allowed_clients: Option<Vec<String>>,
    /// Optional stage label override (`disabled`, `canary`, `ga`).
    #[norito(skip_serializing_if = "Option::is_none")]
    pub stage: Option<String>,
}

impl<'a> FastFromJson<'a> for NoritoRpcUpdate {
    fn parse(w: &mut TapeWalker<'a>, arena: &mut Arena) -> Result<Self, NoritoError> {
        let mut update = Self::default();
        visit_fields(w, |w, field| {
            match field {
                "enabled" => update.enabled = Some(w.parse_bool_inline()?),
                "require_mtls" => update.require_mtls = Some(w.parse_bool_inline()?),
                "allowed_clients" => update.allowed_clients = Some(w.deserialize_value()?),
                "stage" => update.stage = Some(read_string(w, arena)?),
                _ => w.skip_value()?,
            }
            Ok(())
        })?;
        Ok(update)
    }
}

/// Selected network configuration exposed to clients.
#[derive(Debug, Clone, norito::derive::FastJsonWrite)]
pub struct Network {
    /// I105 chain discriminant used when encoding canonical account literals.
    pub chain_discriminant: u16,
    /// Number of block hashes per gossip message.
    pub block_gossip_size: NonZero<u32>,
    /// Block gossip interval in milliseconds.
    pub block_gossip_period_ms: u32,
    /// Peer gossip interval in milliseconds.
    pub peer_gossip_period_ms: u32,
    /// Peer trust decay half-life in milliseconds.
    pub trust_decay_half_life_ms: u32,
    /// Penalty applied for invalid/bad trust gossip.
    pub trust_penalty_bad_gossip: i32,
    /// Penalty applied when gossip mentions peers outside the topology.
    pub trust_penalty_unknown_peer: i32,
    /// Minimum trust score before gossip is ignored.
    pub trust_min_score: i32,
    /// Whether trust gossip capability is enabled.
    pub trust_gossip: bool,
    /// Relay hop limit.
    pub relay_ttl: u8,
    /// Number of transactions per gossip message.
    pub transaction_gossip_size: NonZero<u32>,
    /// Transaction gossip interval in milliseconds.
    pub transaction_gossip_period_ms: u32,
    /// Number of gossip periods to wait before re-sending the same transactions.
    pub transaction_gossip_resend_ticks: NonZero<u32>,
    /// `SoraNet` handshake configuration summary.
    pub soranet_handshake: SoranetHandshakeSummary,
    /// `SoraNet` privacy telemetry configuration summary.
    pub soranet_privacy: SoranetPrivacySummary,
    /// `SoraNet` VPN control-plane configuration summary.
    pub soranet_vpn: SoranetVpnSummary,
    /// Lane profile preset applied to the node.
    pub lane_profile: LaneProfile,
    /// Whether peers must match SM helper availability during handshake.
    pub require_sm_handshake_match: bool,
    /// Whether peers must match the OpenSSL preview toggle during handshake.
    pub require_sm_openssl_preview_match: bool,
}

impl<'a> FastFromJson<'a> for Network {
    fn parse(w: &mut TapeWalker<'a>, arena: &mut Arena) -> Result<Self, NoritoError> {
        let mut chain_discriminant = None;
        let mut block_gossip_size = None;
        let mut block_gossip_period_ms = None;
        let mut peer_gossip_period_ms = None;
        let mut trust_decay_half_life_ms = None;
        let mut trust_penalty_bad_gossip = None;
        let mut trust_penalty_unknown_peer = None;
        let mut trust_min_score = None;
        let mut trust_gossip = None;
        let mut relay_ttl = None;
        let mut tx_gossip_size = None;
        let mut tx_gossip_period_ms = None;
        let mut tx_gossip_resend_ticks = None;
        let mut soranet_handshake = None;
        let mut soranet_privacy_summary = None;
        let mut soranet_vpn_summary = None;
        let mut lane_profile = None;
        let mut require_sm_handshake_match = None;
        let mut require_sm_openssl_preview_match = None;
        visit_fields(w, |w, field| {
            match field {
                "chain_discriminant" => chain_discriminant = Some(read_u16(w)?),
                "block_gossip_size" => block_gossip_size = NonZeroU32::new(read_u32(w)?),
                "block_gossip_period_ms" => block_gossip_period_ms = Some(read_u32(w)?),
                "peer_gossip_period_ms" => peer_gossip_period_ms = Some(read_u32(w)?),
                "trust_decay_half_life_ms" => trust_decay_half_life_ms = Some(read_u32(w)?),
                "trust_penalty_bad_gossip" => trust_penalty_bad_gossip = Some(read_i32(w)?),
                "trust_penalty_unknown_peer" => trust_penalty_unknown_peer = Some(read_i32(w)?),
                "trust_min_score" => trust_min_score = Some(read_i32(w)?),
                "trust_gossip" => trust_gossip = Some(w.parse_bool_inline()?),
                "relay_ttl" => relay_ttl = Some(read_u8(w)?),
                "transaction_gossip_size" => tx_gossip_size = NonZeroU32::new(read_u32(w)?),
                "transaction_gossip_period_ms" => tx_gossip_period_ms = Some(read_u32(w)?),
                "transaction_gossip_resend_ticks" => {
                    tx_gossip_resend_ticks = NonZeroU32::new(read_u32(w)?)
                }
                "soranet_handshake" => {
                    soranet_handshake = Some(SoranetHandshakeSummary::parse(w, arena)?);
                }
                "soranet_privacy" => {
                    soranet_privacy_summary = Some(SoranetPrivacySummary::parse(w, arena)?);
                }
                "soranet_vpn" => soranet_vpn_summary = Some(SoranetVpnSummary::parse(w, arena)?),
                "lane_profile" => lane_profile = Some(LaneProfile::parse(w, arena)?),
                "require_sm_handshake_match" => {
                    require_sm_handshake_match = Some(w.parse_bool_inline()?);
                }
                "require_sm_openssl_preview_match" => {
                    require_sm_openssl_preview_match = Some(w.parse_bool_inline()?);
                }
                _ => w.skip_value()?,
            }
            Ok(())
        })?;
        Ok(Self {
            chain_discriminant: required(chain_discriminant, "chain_discriminant")?,
            block_gossip_size: required(block_gossip_size, "block_gossip_size")?,
            block_gossip_period_ms: required(block_gossip_period_ms, "block_gossip_period_ms")?,
            peer_gossip_period_ms: required(peer_gossip_period_ms, "peer_gossip_period_ms")?,
            trust_decay_half_life_ms: required(
                trust_decay_half_life_ms,
                "trust_decay_half_life_ms",
            )?,
            trust_penalty_bad_gossip: required(
                trust_penalty_bad_gossip,
                "trust_penalty_bad_gossip",
            )?,
            trust_penalty_unknown_peer: required(
                trust_penalty_unknown_peer,
                "trust_penalty_unknown_peer",
            )?,
            trust_min_score: required(trust_min_score, "trust_min_score")?,
            trust_gossip: required(trust_gossip, "trust_gossip")?,
            relay_ttl: required(relay_ttl, "relay_ttl")?,
            lane_profile: required(lane_profile, "lane_profile")?,
            require_sm_handshake_match: required(
                require_sm_handshake_match,
                "require_sm_handshake_match",
            )?,
            require_sm_openssl_preview_match: required(
                require_sm_openssl_preview_match,
                "require_sm_openssl_preview_match",
            )?,
            transaction_gossip_size: required(tx_gossip_size, "transaction_gossip_size")?,
            transaction_gossip_period_ms: required(
                tx_gossip_period_ms,
                "transaction_gossip_period_ms",
            )?,
            transaction_gossip_resend_ticks: required(
                tx_gossip_resend_ticks,
                "transaction_gossip_resend_ticks",
            )?,
            soranet_handshake: required(soranet_handshake, "soranet_handshake")?,
            soranet_privacy: required(soranet_privacy_summary, "soranet_privacy")?,
            soranet_vpn: required(soranet_vpn_summary, "soranet_vpn")?,
        })
    }
}

/// Partial network update payload.
#[derive(Debug, Clone, Copy, Default, norito::derive::FastJsonWrite)]
pub struct NetworkUpdate {
    /// Override the lane profile preset (`core` or `home`).
    #[norito(skip_serializing_if = "Option::is_none")]
    pub lane_profile: Option<LaneProfile>,
    /// Override whether peers must match SM helper availability.
    #[norito(skip_serializing_if = "Option::is_none")]
    pub require_sm_handshake_match: Option<bool>,
    /// Override whether peers must match the OpenSSL preview flag.
    #[norito(skip_serializing_if = "Option::is_none")]
    pub require_sm_openssl_preview_match: Option<bool>,
}

impl<'a> FastFromJson<'a> for NetworkUpdate {
    fn parse(w: &mut TapeWalker<'a>, arena: &mut Arena) -> Result<Self, NoritoError> {
        let mut update = Self::default();
        visit_fields(w, |w, field| {
            match field {
                "lane_profile" => update.lane_profile = Some(LaneProfile::parse(w, arena)?),
                "require_sm_handshake_match" => {
                    update.require_sm_handshake_match = Some(w.parse_bool_inline()?);
                }
                "require_sm_openssl_preview_match" => {
                    update.require_sm_openssl_preview_match = Some(w.parse_bool_inline()?);
                }
                _ => w.skip_value()?,
            }
            Ok(())
        })?;
        Ok(update)
    }
}

/// P2P ACL update DTO.
#[derive(Debug, Clone, Default, norito::derive::FastJsonWrite)]
pub struct NetworkAcl {
    /// When true, only allow peers listed in `allow_keys`.
    #[norito(skip_serializing_if = "Option::is_none")]
    pub allowlist_only: Option<bool>,
    /// Allowlist of peer public keys.
    #[norito(skip_serializing_if = "Option::is_none")]
    pub allow_keys: Option<Vec<PublicKey>>,
    /// Denylist of peer public keys.
    #[norito(skip_serializing_if = "Option::is_none")]
    pub deny_keys: Option<Vec<PublicKey>>,
    /// CIDR allowlist.
    #[norito(skip_serializing_if = "Option::is_none")]
    pub allow_cidrs: Option<Vec<String>>,
    /// CIDR denylist.
    #[norito(skip_serializing_if = "Option::is_none")]
    pub deny_cidrs: Option<Vec<String>>,
}

impl<'a> FastFromJson<'a> for NetworkAcl {
    fn parse(w: &mut TapeWalker<'a>, _arena: &mut Arena) -> Result<Self, NoritoError> {
        let mut update = Self::default();
        visit_fields(w, |w, field| {
            match field {
                "allowlist_only" => update.allowlist_only = Some(w.parse_bool_inline()?),
                "allow_keys" => update.allow_keys = Some(read_public_keys(w)?),
                "deny_keys" => update.deny_keys = Some(read_public_keys(w)?),
                "allow_cidrs" => update.allow_cidrs = Some(w.deserialize_value()?),
                "deny_cidrs" => update.deny_cidrs = Some(w.deserialize_value()?),
                _ => w.skip_value()?,
            }
            Ok(())
        })?;
        Ok(update)
    }
}

/// Summary of the privacy telemetry configuration advertised by the relay.
#[derive(Debug, Clone, Copy, Default, norito::derive::FastJsonWrite)]
pub struct SoranetPrivacySummary {
    /// Duration of each telemetry bucket in seconds.
    pub bucket_secs: u64,
    /// Minimum contributors required before publishing a bucket.
    pub min_handshakes: u64,
    /// Buckets to wait after the first contribution before attempting a flush.
    pub flush_delay_buckets: u64,
    /// Forced flush interval in buckets.
    pub force_flush_buckets: u64,
    /// Maximum completed buckets retained at once.
    pub max_completed_buckets: usize,
    /// Maximum bucket lag tolerated for collector shares before suppression.
    pub max_share_lag_buckets: u64,
    /// Expected number of collector shares per bucket.
    pub expected_shares: u16,
    /// Capacity of the in-memory privacy event buffer.
    pub event_buffer_capacity: usize,
}

impl<'a> FastFromJson<'a> for SoranetPrivacySummary {
    fn parse(w: &mut TapeWalker<'a>, _arena: &mut Arena) -> Result<Self, NoritoError> {
        let mut bucket_secs = None;
        let mut min_handshakes = None;
        let mut flush_delay_buckets = None;
        let mut force_flush_buckets = None;
        let mut max_completed_buckets = None;
        let mut max_share_lag_buckets = None;
        let mut expected_shares = None;
        let mut event_buffer_capacity = None;
        visit_fields(w, |w, field| {
            match field {
                "bucket_secs" => bucket_secs = Some(w.parse_u64_inline()?),
                "min_handshakes" => min_handshakes = Some(w.parse_u64_inline()?),
                "flush_delay_buckets" => flush_delay_buckets = Some(w.parse_u64_inline()?),
                "force_flush_buckets" => force_flush_buckets = Some(w.parse_u64_inline()?),
                "max_completed_buckets" => max_completed_buckets = Some(read_usize(w)?),
                "max_share_lag_buckets" => max_share_lag_buckets = Some(w.parse_u64_inline()?),
                "expected_shares" => expected_shares = Some(read_u16(w)?),
                "event_buffer_capacity" => event_buffer_capacity = Some(read_usize(w)?),
                _ => w.skip_value()?,
            }
            Ok(())
        })?;
        Ok(Self {
            bucket_secs: required(bucket_secs, "bucket_secs")?,
            min_handshakes: required(min_handshakes, "min_handshakes")?,
            flush_delay_buckets: required(flush_delay_buckets, "flush_delay_buckets")?,
            force_flush_buckets: required(force_flush_buckets, "force_flush_buckets")?,
            max_completed_buckets: required(max_completed_buckets, "max_completed_buckets")?,
            max_share_lag_buckets: required(max_share_lag_buckets, "max_share_lag_buckets")?,
            expected_shares: required(expected_shares, "expected_shares")?,
            event_buffer_capacity: required(event_buffer_capacity, "event_buffer_capacity")?,
        })
    }
}

/// Summary of the VPN control-plane configuration.
#[derive(Debug, Clone, Default, norito::derive::FastJsonWrite)]
pub struct SoranetVpnSummary {
    /// Whether the VPN surface is enabled.
    pub enabled: bool,
    /// Fixed cell size (bytes).
    pub cell_size_bytes: u16,
    /// Flow label width (bits).
    pub flow_label_bits: u8,
    /// Cover-to-data ratio (permille).
    pub cover_to_data_per_mille: u16,
    /// Maximum burst of cover cells.
    pub max_cover_burst: u16,
    /// Heartbeat cadence (milliseconds).
    pub heartbeat_ms: u16,
    /// Maximum jitter (milliseconds).
    pub jitter_ms: u16,
    /// Padding budget (milliseconds).
    pub padding_budget_ms: u16,
    /// Guard/exit refresh cadence (seconds).
    pub guard_refresh_secs: u64,
    /// Lease duration (seconds).
    pub lease_secs: u64,
    /// DNS push interval (seconds).
    pub dns_push_interval_secs: u64,
    /// Exit class label for billing/telemetry.
    pub exit_class: String,
    /// Meter family identifier.
    pub meter_family: String,
    /// Relay operator account eligible for receipt settlement.
    pub operator_account_id: String,
    /// Fixed prepaid XOR lease fee.
    pub lease_fee: Quantity,
    /// Grace window after disconnect before unearned escrow can be refunded.
    pub settlement_grace_secs: u64,
    /// Routes pushed to VPN clients.
    pub route_pushes: Vec<String>,
    /// Routes explicitly excluded from the VPN tunnel.
    pub excluded_routes: Vec<String>,
    /// DNS servers pushed to VPN clients.
    pub dns_servers: Vec<String>,
}

impl<'a> FastFromJson<'a> for SoranetVpnSummary {
    fn parse(w: &mut TapeWalker<'a>, arena: &mut Arena) -> Result<Self, NoritoError> {
        let mut enabled = None;
        let mut cell_size_bytes = None;
        let mut flow_label_bits = None;
        let mut cover_to_data_per_mille = None;
        let mut max_cover_burst = None;
        let mut heartbeat_ms = None;
        let mut jitter_ms = None;
        let mut padding_budget_ms = None;
        let mut guard_refresh_secs = None;
        let mut lease_secs = None;
        let mut dns_push_interval_secs = None;
        let mut exit_class = None;
        let mut meter_family = None;
        let mut operator_account_id = None;
        let mut lease_fee = None;
        let mut settlement_grace_secs = None;
        let mut route_pushes = None;
        let mut excluded_routes = None;
        let mut dns_servers = None;
        visit_fields(w, |w, field| {
            match field {
                "enabled" => enabled = Some(w.parse_bool_inline()?),
                "cell_size_bytes" => cell_size_bytes = Some(read_u16(w)?),
                "flow_label_bits" => flow_label_bits = Some(read_u8(w)?),
                "cover_to_data_per_mille" => cover_to_data_per_mille = Some(read_u16(w)?),
                "max_cover_burst" => max_cover_burst = Some(read_u16(w)?),
                "heartbeat_ms" => heartbeat_ms = Some(read_u16(w)?),
                "jitter_ms" => jitter_ms = Some(read_u16(w)?),
                "padding_budget_ms" => padding_budget_ms = Some(read_u16(w)?),
                "guard_refresh_secs" => guard_refresh_secs = Some(w.parse_u64_inline()?),
                "lease_secs" => lease_secs = Some(w.parse_u64_inline()?),
                "dns_push_interval_secs" => dns_push_interval_secs = Some(w.parse_u64_inline()?),
                "exit_class" => exit_class = Some(read_string(w, arena)?),
                "meter_family" => meter_family = Some(read_string(w, arena)?),
                "operator_account_id" => operator_account_id = Some(read_string(w, arena)?),
                "lease_fee" => lease_fee = Some(w.deserialize_value()?),
                "settlement_grace_secs" => settlement_grace_secs = Some(w.parse_u64_inline()?),
                "route_pushes" => route_pushes = Some(w.deserialize_value()?),
                "excluded_routes" => excluded_routes = Some(w.deserialize_value()?),
                "dns_servers" => dns_servers = Some(w.deserialize_value()?),
                _ => w.skip_value()?,
            }
            Ok(())
        })?;
        let flow_label_bits = required(flow_label_bits, "flow_label_bits")?;
        iroha_data_model::soranet::vpn::VpnFlowLabelV1::max_value_for_bits(flow_label_bits)
            .map_err(|err| NoritoError::Message(err.to_string()))?;
        let lease_secs = u32::try_from(required(lease_secs, "lease_secs")?)
            .map_err(|_| NoritoError::Message("lease_secs exceeds u32::MAX".into()))?;
        let exit_class = VpnExitClassV1::try_from_label(&required(exit_class, "exit_class")?)
            .map_err(|err| NoritoError::Message(err.to_string()))?
            .as_label()
            .to_string();
        Ok(SoranetVpnSummary {
            flow_label_bits,
            lease_secs: u64::from(lease_secs),
            exit_class,
            enabled: required(enabled, "enabled")?,
            cell_size_bytes: required(cell_size_bytes, "cell_size_bytes")?,
            cover_to_data_per_mille: required(cover_to_data_per_mille, "cover_to_data_per_mille")?,
            max_cover_burst: required(max_cover_burst, "max_cover_burst")?,
            heartbeat_ms: required(heartbeat_ms, "heartbeat_ms")?,
            jitter_ms: required(jitter_ms, "jitter_ms")?,
            padding_budget_ms: required(padding_budget_ms, "padding_budget_ms")?,
            guard_refresh_secs: required(guard_refresh_secs, "guard_refresh_secs")?,
            dns_push_interval_secs: required(dns_push_interval_secs, "dns_push_interval_secs")?,
            meter_family: required(meter_family, "meter_family")?,
            operator_account_id: required(operator_account_id, "operator_account_id")?,
            lease_fee: required(lease_fee, "lease_fee")?,
            settlement_grace_secs: required(settlement_grace_secs, "settlement_grace_secs")?,
            route_pushes: required(route_pushes, "route_pushes")?,
            excluded_routes: required(excluded_routes, "excluded_routes")?,
            dns_servers: required(dns_servers, "dns_servers")?,
        })
    }
}

/// Client-facing view of the `SoraNet` handshake settings.
#[derive(Debug, Clone, Default, norito::derive::FastJsonWrite)]
pub struct SoranetHandshakeSummary {
    /// Descriptor commitment advertised by the relay (hex).
    pub descriptor_commit_hex: String,
    /// Client capability TLVs encoded as hex string.
    pub client_capabilities_hex: String,
    /// Relay capability TLVs encoded as hex string.
    pub relay_capabilities_hex: String,
    /// Negotiated ML-KEM identifier.
    pub kem_id: u8,
    /// Negotiated signature suite identifier.
    pub sig_id: u8,
    /// Optional resume hash advertised to peers (hex).
    pub resume_hash_hex: Option<String>,
    /// Proof-of-work admission parameters.
    pub pow: SoranetHandshakePowSummary,
}

impl<'a> FastFromJson<'a> for SoranetHandshakeSummary {
    fn parse(w: &mut TapeWalker<'a>, arena: &mut Arena) -> Result<Self, NoritoError> {
        let mut descriptor_commit_hex = None;
        let mut client_capabilities_hex = None;
        let mut relay_capabilities_hex = None;
        let mut kem_id = None;
        let mut sig_id = None;
        let mut resume_hash_hex = None;
        let mut pow = None;
        visit_fields(w, |w, field| {
            match field {
                "descriptor_commit_hex" => descriptor_commit_hex = Some(read_string(w, arena)?),
                "client_capabilities_hex" => client_capabilities_hex = Some(read_string(w, arena)?),
                "relay_capabilities_hex" => relay_capabilities_hex = Some(read_string(w, arena)?),
                "kem_id" => kem_id = Some(read_u8(w)?),
                "sig_id" => sig_id = Some(read_u8(w)?),
                "resume_hash_hex" => resume_hash_hex = read_nullable_string(w, arena)?,
                "pow" => pow = Some(SoranetHandshakePowSummary::parse(w, arena)?),
                _ => w.skip_value()?,
            }
            Ok(())
        })?;
        Ok(Self {
            descriptor_commit_hex: required(
                descriptor_commit_hex,
                "descriptor_commit_hex in SoraNet handshake summary",
            )?,
            client_capabilities_hex: required(
                client_capabilities_hex,
                "client_capabilities_hex in SoraNet handshake summary",
            )?,
            relay_capabilities_hex: required(
                relay_capabilities_hex,
                "relay_capabilities_hex in SoraNet handshake summary",
            )?,
            kem_id: required(kem_id, "kem_id in SoraNet handshake summary")?,
            sig_id: required(sig_id, "sig_id in SoraNet handshake summary")?,
            resume_hash_hex,
            pow: required(pow, "pow in SoraNet handshake summary")?,
        })
    }
}

/// Directive describing how to update the handshake resume hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResumeHashDirective {
    /// Remove the existing resume hash.
    Clear,
    /// Set the resume hash to the provided hex string.
    Set(String),
}

impl FastJsonWrite for ResumeHashDirective {
    fn write_json(&self, out: &mut String) {
        json::write_json_unbounded(self, out);
    }

    fn write_json_to(
        &self,
        out: &mut dyn json::JsonWriteSink,
    ) -> Result<(), json::BoundedJsonError> {
        match self {
            Self::Clear => out.push_str("null"),
            Self::Set(text) => text.write_json_to(out),
        }
    }
}

/// Partial update DTO for the `SoraNet` handshake settings.
#[derive(Debug, Clone, Default, norito::derive::FastJsonWrite)]
pub struct SoranetHandshakeUpdate {
    /// Optional descriptor commitment override (hex).
    #[norito(skip_serializing_if = "Option::is_none")]
    pub descriptor_commit_hex: Option<String>,
    /// Optional client capabilities override (hex).
    #[norito(skip_serializing_if = "Option::is_none")]
    pub client_capabilities_hex: Option<String>,
    /// Optional relay capabilities override (hex).
    #[norito(skip_serializing_if = "Option::is_none")]
    pub relay_capabilities_hex: Option<String>,
    /// Optional ML-KEM identifier override.
    #[norito(skip_serializing_if = "Option::is_none")]
    pub kem_id: Option<u8>,
    /// Optional signature suite identifier override.
    #[norito(skip_serializing_if = "Option::is_none")]
    pub sig_id: Option<u8>,
    /// Resume hash directive. `None` leaves the current value unchanged.
    #[norito(skip_serializing_if = "Option::is_none")]
    pub resume_hash_hex: Option<ResumeHashDirective>,
    /// Optional `PoW` override.
    #[norito(skip_serializing_if = "Option::is_none")]
    pub pow: Option<SoranetHandshakePowUpdate>,
}

impl<'a> FastFromJson<'a> for SoranetHandshakeUpdate {
    fn parse(w: &mut TapeWalker<'a>, arena: &mut Arena) -> Result<Self, NoritoError> {
        let mut update = Self::default();
        visit_fields(w, |w, field| {
            match field {
                "descriptor_commit_hex" => {
                    update.descriptor_commit_hex = Some(read_string(w, arena)?)
                }
                "client_capabilities_hex" => {
                    update.client_capabilities_hex = Some(read_string(w, arena)?)
                }
                "relay_capabilities_hex" => {
                    update.relay_capabilities_hex = Some(read_string(w, arena)?)
                }
                "kem_id" => update.kem_id = Some(read_u8(w)?),
                "sig_id" => update.sig_id = Some(read_u8(w)?),
                "resume_hash_hex" => {
                    update.resume_hash_hex = Some(match read_nullable_string(w, arena)? {
                        None => ResumeHashDirective::Clear,
                        Some(value) => ResumeHashDirective::Set(value),
                    });
                }
                "pow" => update.pow = Some(SoranetHandshakePowUpdate::parse(w, arena)?),
                _ => w.skip_value()?,
            }
            Ok(())
        })?;
        Ok(update)
    }
}

/// Summary of the proof-of-work admission settings.
#[derive(Debug, Clone, Copy, Default, norito::derive::FastJsonWrite)]
pub struct SoranetHandshakePowSummary {
    /// Required difficulty in leading zero bits.
    pub difficulty: u8,
    /// Maximum allowed ticket future skew in seconds.
    pub max_future_skew_secs: u64,
    /// Minimum ticket time-to-live in seconds.
    pub min_ticket_ttl_secs: u64,
    /// Target ticket time-to-live in seconds.
    pub ticket_ttl_secs: u64,
    /// Maximum concurrent local Argon2 ticket mints.
    pub outbound_mint_capacity: usize,
    /// Maximum concurrent remote Argon2 ticket verifications.
    pub inbound_verify_capacity: usize,
    /// Mandatory Argon2 puzzle parameters.
    pub puzzle: SoranetHandshakePuzzleSummary,
}

impl<'a> FastFromJson<'a> for SoranetHandshakePowSummary {
    fn parse(w: &mut TapeWalker<'a>, arena: &mut Arena) -> Result<Self, NoritoError> {
        let mut difficulty = None;
        let mut max_future_skew = None;
        let mut min_ticket_ttl = None;
        let mut ticket_ttl = None;
        let mut outbound_mint_capacity = None;
        let mut inbound_verify_capacity = None;
        let mut puzzle = None;
        visit_fields(w, |w, field| {
            match field {
                "difficulty" => difficulty = Some(read_u8(w)?),
                "max_future_skew_secs" => max_future_skew = Some(w.parse_u64_inline()?),
                "min_ticket_ttl_secs" => min_ticket_ttl = Some(w.parse_u64_inline()?),
                "ticket_ttl_secs" => ticket_ttl = Some(w.parse_u64_inline()?),
                "outbound_mint_capacity" => outbound_mint_capacity = Some(read_usize(w)?),
                "inbound_verify_capacity" => inbound_verify_capacity = Some(read_usize(w)?),
                "puzzle" => puzzle = Some(SoranetHandshakePuzzleSummary::parse(w, arena)?),
                _ => {
                    return Err(NoritoError::Message(format!(
                        "unknown field `{field}` in SoraNet handshake PoW summary"
                    )));
                }
            }
            Ok(())
        })?;
        Ok(Self {
            difficulty: required(difficulty, "difficulty in SoraNet handshake PoW summary")?,
            max_future_skew_secs: required(
                max_future_skew,
                "max_future_skew_secs in SoraNet handshake PoW summary",
            )?,
            min_ticket_ttl_secs: required(
                min_ticket_ttl,
                "min_ticket_ttl_secs in SoraNet handshake PoW summary",
            )?,
            ticket_ttl_secs: required(
                ticket_ttl,
                "ticket_ttl_secs in SoraNet handshake PoW summary",
            )?,
            outbound_mint_capacity: required(
                outbound_mint_capacity,
                "outbound_mint_capacity in SoraNet handshake PoW summary",
            )?,
            inbound_verify_capacity: required(
                inbound_verify_capacity,
                "inbound_verify_capacity in SoraNet handshake PoW summary",
            )?,
            puzzle: puzzle.ok_or_else(|| {
                NoritoError::Message("missing puzzle: mandatory SoraNet puzzle summary".into())
            })?,
        })
    }
}

/// Partial update DTO for `PoW` admission configuration.
#[derive(Debug, Clone, Copy, Default, norito::derive::FastJsonWrite)]
pub struct SoranetHandshakePowUpdate {
    /// Override difficulty.
    #[norito(skip_serializing_if = "Option::is_none")]
    pub difficulty: Option<u8>,
    /// Override future skew.
    #[norito(skip_serializing_if = "Option::is_none")]
    pub max_future_skew_secs: Option<u64>,
    /// Override minimum ticket TTL.
    #[norito(skip_serializing_if = "Option::is_none")]
    pub min_ticket_ttl_secs: Option<u64>,
    /// Override ticket TTL.
    #[norito(skip_serializing_if = "Option::is_none")]
    pub ticket_ttl_secs: Option<u64>,
    /// Request a local Argon2 mint-capacity change (requires restart).
    #[norito(skip_serializing_if = "Option::is_none")]
    pub outbound_mint_capacity: Option<usize>,
    /// Request a remote Argon2 verify-capacity change (requires restart).
    #[norito(skip_serializing_if = "Option::is_none")]
    pub inbound_verify_capacity: Option<usize>,
    /// Override puzzle parameters.
    #[norito(skip_serializing_if = "Option::is_none")]
    pub puzzle: Option<SoranetHandshakePuzzleUpdate>,
}

impl<'a> FastFromJson<'a> for SoranetHandshakePowUpdate {
    fn parse(w: &mut TapeWalker<'a>, arena: &mut Arena) -> Result<Self, NoritoError> {
        let mut update = Self::default();
        visit_fields(w, |w, field| {
            match field {
                "difficulty" => update.difficulty = Some(read_u8(w)?),
                "max_future_skew_secs" => update.max_future_skew_secs = Some(w.parse_u64_inline()?),
                "min_ticket_ttl_secs" => update.min_ticket_ttl_secs = Some(w.parse_u64_inline()?),
                "ticket_ttl_secs" => update.ticket_ttl_secs = Some(w.parse_u64_inline()?),
                "outbound_mint_capacity" => update.outbound_mint_capacity = Some(read_usize(w)?),
                "inbound_verify_capacity" => update.inbound_verify_capacity = Some(read_usize(w)?),
                "puzzle" => update.puzzle = Some(SoranetHandshakePuzzleUpdate::parse(w, arena)?),
                _ => {
                    return Err(NoritoError::Message(format!(
                        "unknown field `{field}` in SoraNet handshake PoW update"
                    )));
                }
            }
            Ok(())
        })?;
        Ok(update)
    }
}

/// Summary of the Argon2 puzzle gate.
#[derive(Debug, Clone, Copy, Default, norito::derive::FastJsonWrite)]
pub struct SoranetHandshakePuzzleSummary {
    /// Memory cost in kibibytes.
    pub memory_kib: u32,
    /// Time cost (iterations).
    pub time_cost: u32,
    /// Parallel lanes.
    pub lanes: u32,
}

impl<'a> FastFromJson<'a> for SoranetHandshakePuzzleSummary {
    fn parse(w: &mut TapeWalker<'a>, _arena: &mut Arena) -> Result<Self, NoritoError> {
        let mut memory_kib = None;
        let mut time_cost = None;
        let mut lanes = None;
        visit_fields(w, |w, field| {
            match field {
                "memory_kib" => memory_kib = Some(read_u32(w)?),
                "time_cost" => time_cost = Some(read_u32(w)?),
                "lanes" => lanes = Some(read_u32(w)?),
                _ => {
                    return Err(NoritoError::Message(format!(
                        "unknown field `{field}` in SoraNet handshake puzzle summary"
                    )));
                }
            }
            Ok(())
        })?;
        Ok(Self {
            memory_kib: required(memory_kib, "memory_kib in SoraNet handshake puzzle summary")?,
            time_cost: required(time_cost, "time_cost in SoraNet handshake puzzle summary")?,
            lanes: required(lanes, "lanes in SoraNet handshake puzzle summary")?,
        })
    }
}

/// Partial update directive for Argon2 puzzle parameters.
#[derive(Debug, Clone, Copy, Default, norito::derive::FastJsonWrite)]
pub struct SoranetHandshakePuzzleUpdate {
    /// Override memory cost (KiB).
    #[norito(skip_serializing_if = "Option::is_none")]
    pub memory_kib: Option<u32>,
    /// Override time cost (iterations).
    #[norito(skip_serializing_if = "Option::is_none")]
    pub time_cost: Option<u32>,
    /// Override Argon2 lanes.
    #[norito(skip_serializing_if = "Option::is_none")]
    pub lanes: Option<u32>,
}

impl<'a> FastFromJson<'a> for SoranetHandshakePuzzleUpdate {
    fn parse(w: &mut TapeWalker<'a>, _arena: &mut Arena) -> Result<Self, NoritoError> {
        let mut update = Self::default();
        visit_fields(w, |w, field| {
            match field {
                "memory_kib" => update.memory_kib = Some(read_u32(w)?),
                "time_cost" => update.time_cost = Some(read_u32(w)?),
                "lanes" => update.lanes = Some(read_u32(w)?),
                _ => {
                    return Err(NoritoError::Message(format!(
                        "unknown field `{field}` in SoraNet handshake puzzle update"
                    )));
                }
            }
            Ok(())
        })?;
        Ok(update)
    }
}

fn parse_price_weights(
    w: &mut TapeWalker<'_>,
    arena: &mut Arena,
) -> Result<ComputePriceWeights, NoritoError> {
    let mut cycles = None;
    let mut egress = None;
    let mut unit_label = None;
    visit_fields(w, |w, field| {
        match field {
            "cycles_per_unit" => cycles = Some(w.parse_u64_inline()?),
            "egress_bytes_per_unit" => egress = Some(w.parse_u64_inline()?),
            "unit_label" => unit_label = Some(read_string(w, arena)?),
            _ => w.skip_value()?,
        }
        Ok(())
    })?;
    Ok(ComputePriceWeights {
        cycles_per_unit: NonZeroU64::new(required(cycles, "cycles_per_unit")?)
            .ok_or_else(|| NoritoError::Message("cycles_per_unit must be > 0".into()))?,
        egress_bytes_per_unit: NonZeroU64::new(required(egress, "egress_bytes_per_unit")?)
            .ok_or_else(|| NoritoError::Message("egress_bytes_per_unit must be > 0".into()))?,
        unit_label: required(unit_label, "unit_label")?,
    })
}

fn parse_price_families(
    w: &mut TapeWalker<'_>,
    arena: &mut Arena,
) -> Result<BTreeMap<Name, ComputePriceWeights>, NoritoError> {
    let mut families = BTreeMap::new();
    visit_fields(w, |w, family_label| {
        let name = Name::from_str(family_label)
            .map_err(|_| NoritoError::Message("invalid price family name".into()))?;
        let weights = parse_price_weights(w, arena)?;
        families.insert(name, weights);
        Ok(())
    })?;
    Ok(families)
}

/// Compute pricing update payload (price families + default family).
#[derive(Debug, Clone, Default, norito::derive::FastJsonWrite)]
pub struct ComputePricingUpdate {
    /// Replacement price family weights (governance bounded).
    #[norito(skip_serializing_if = "BTreeMap::is_empty")]
    pub price_families: BTreeMap<Name, ComputePriceWeights>,
    /// Optional default price family override.
    #[norito(skip_serializing_if = "Option::is_none")]
    pub default_price_family: Option<Name>,
}

impl<'a> FastFromJson<'a> for ComputePricingUpdate {
    fn parse(w: &mut TapeWalker<'a>, arena: &mut Arena) -> Result<Self, NoritoError> {
        let mut update = Self::default();
        visit_fields(w, |w, field| {
            match field {
                "price_families" => update.price_families = parse_price_families(w, arena)?,
                "default_price_family" => {
                    let label = w.parse_string_ref_inline(arena)?;
                    let name = Name::from_str(label.as_ref())
                        .map_err(|_| NoritoError::Message("invalid default_price_family".into()))?;
                    update.default_price_family = Some(name);
                }
                _ => w.skip_value()?,
            }
            Ok(())
        })?;
        Ok(update)
    }
}

#[cfg(test)]
mod tests;
