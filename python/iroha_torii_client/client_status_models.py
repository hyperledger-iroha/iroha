"""Connect, Kaigi, and Sumeragi status models exposed by the Torii client."""

from __future__ import annotations

import json
from dataclasses import dataclass, fields
from decimal import Decimal
from typing import (
    Any,
    Callable,
    Dict,
    List,
    Literal,
    Mapping,
    Optional,
    Sequence,
    Tuple,
    TypeVar,
    Union,
)


@dataclass(frozen=True)
class ConnectPerIpSessions:
    """Per-IP session counter inside a Connect status snapshot."""

    ip: str
    sessions: int


@dataclass(frozen=True)
class ConnectStatusPolicy:
    """Policy knobs currently enforced by the Connect service."""

    relay_enabled: Optional[bool]
    ws_max_sessions: Optional[int]
    ws_per_ip_max_sessions: Optional[int]
    ws_rate_per_ip_per_min: Optional[int]
    session_ttl_ms: Optional[int]
    frame_max_bytes: Optional[int]
    session_buffer_max_bytes: Optional[int]
    relay_strategy: Optional[str]
    relay_effective_strategy: Optional[str]
    relay_p2p_attached: Optional[bool]
    p2p_ttl_hops: Optional[int]
    heartbeat_interval_ms: Optional[int]
    heartbeat_miss_tolerance: Optional[int]
    heartbeat_min_interval_ms: Optional[int]
    extra: Dict[str, Any]


@dataclass(frozen=True)
class ConnectStatusSnapshot:
    """Aggregate Connect status metrics."""

    enabled: bool
    sessions_total: int
    sessions_active: int
    per_ip_sessions: List[ConnectPerIpSessions]
    buffered_sessions: int
    total_buffer_bytes: int
    dedupe_size: int
    frames_in_total: int
    frames_out_total: int
    ciphertext_total: int
    dedupe_drops_total: int
    buffer_drops_total: int
    plaintext_control_drops_total: int
    monotonic_drops_total: int
    sequence_violation_closes_total: int
    role_direction_mismatch_total: int
    ping_miss_total: int
    p2p_rebroadcasts_total: int
    p2p_rebroadcast_skipped_total: int
    p2p_auth_failures_total: int
    p2p_ttl_drops_total: int
    p2p_unknown_session_drops_total: int
    p2p_session_claims_in_total: int
    p2p_session_claims_installed_total: int
    p2p_session_claim_conflicts_total: int
    p2p_role_consumed_total: int
    p2p_session_terminated_total: int
    policy: Optional[ConnectStatusPolicy]


@dataclass(frozen=True)
class ConnectSessionInfo:
    """Session tokens returned by ``POST /v1/connect/session``."""

    sid: str
    network_id: str
    app_pk: str
    nonce: str
    wallet_uri: str
    app_uri: str
    token_app: str
    token_wallet: str
    token_management: str
    token_relay: str


@dataclass(frozen=True)
class ConnectAppRecord:
    """Registered Connect application descriptor."""

    app_id: str
    display_name: Optional[str]
    description: Optional[str]
    icon_url: Optional[str]
    namespaces: List[str]
    metadata: Dict[str, Any]
    policy: Dict[str, Any]
    extra: Dict[str, Any]


@dataclass(frozen=True)
class ConnectAppRegistryPage:
    """Paginated Connect app registry response."""

    items: List[ConnectAppRecord]
    total: Optional[int]
    next_cursor: Optional[str]
    extra: Dict[str, Any]


@dataclass(frozen=True)
class ConnectAppPolicyControls:
    """Mutable Connect app policy toggles."""

    relay_enabled: Optional[bool]
    ws_max_sessions: Optional[int]
    ws_per_ip_max_sessions: Optional[int]
    ws_rate_per_ip_per_min: Optional[int]
    session_ttl_ms: Optional[int]
    frame_max_bytes: Optional[int]
    session_buffer_max_bytes: Optional[int]
    heartbeat_interval_ms: Optional[int]
    heartbeat_miss_tolerance: Optional[int]
    heartbeat_min_interval_ms: Optional[int]
    extra: Dict[str, Any]


@dataclass(frozen=True)
class ConnectAdmissionManifestEntry:
    """Admission manifest entry describing permitted Connect apps."""

    app_id: str
    namespaces: List[str]
    metadata: Dict[str, Any]
    policy: Dict[str, Any]
    extra: Dict[str, Any]


@dataclass(frozen=True)
class ConnectAdmissionManifest:
    """Admission manifest contents returned by Connect governance endpoints."""

    version: Optional[int]
    manifest_hash: Optional[str]
    updated_at: Optional[str]
    entries: List[ConnectAdmissionManifestEntry]
    extra: Dict[str, Any]


SUMERAGI_EVIDENCE_KINDS = frozenset({"NativeSumeragiEvidence", "SccpForgeryEvidence"})
SUMERAGI_EVIDENCE_CLASSES = {
    "proposal",
    "phase_vote",
    "timeout_vote",
    "invalid_proposal",
    "conflicting_certificates",
}


@dataclass(frozen=True)
class SumeragiEvidencePenaltyDetails:
    """Canonical block height that applied the consensus penalty."""

    height: int


@dataclass(frozen=True)
class SumeragiEvidencePendingPenaltyStatus:
    """Penalty lifecycle state for evidence awaiting a committed outcome."""

    status: Literal["pending"]
    details: None


@dataclass(frozen=True)
class SumeragiEvidenceAppliedPenaltyStatus:
    """Penalty lifecycle state for evidence applied in a committed block."""

    status: Literal["applied"]
    details: SumeragiEvidencePenaltyDetails


SumeragiEvidencePenaltyStatus = Union[
    SumeragiEvidencePendingPenaltyStatus,
    SumeragiEvidenceAppliedPenaltyStatus,
]


@dataclass(frozen=True)
class SumeragiEvidenceOffender:
    """Original signer index and peer resolved from authenticated historical state."""

    signer: int
    peer_id: str


@dataclass(frozen=True)
class SumeragiNativeEvidenceRecord:
    """Exact native audit payload; transported DATA does not authenticate its source."""

    scope: SumeragiEvidenceScope
    class_: Literal["proposal", "phase_vote", "timeout_vote", "invalid_proposal", "conflicting_certificates"]
    instance: str
    height: int
    epoch: int
    context_id: str
    authority_generation: str
    offenders: Tuple[SumeragiEvidenceOffender, ...]
    safety_violation: bool
    native_frame_hash: str
    recorded_height: int
    recorded_view: int
    recorded_ms: int
    consensus_admitted_height: int
    penalty_status: SumeragiEvidencePenaltyStatus

@dataclass(frozen=True)
class SumeragiLaneEvidenceScope:
    """Original lane incarnation and admitting parent coordinates as offered DATA."""

    lane: int
    incarnation: str
    created_at: int
    admission_parent_height: int
    admission_parent_hash: str
    admission_parent_core_hash: str
    admission_parent_result: str


@dataclass(frozen=True)
class SccpGenerationEvidenceScope:
    """Recorded generation, independent of the certificate's claimed height."""

    generation: int


@dataclass(frozen=True)
class SumeragiEvidenceScope:
    """Closed scope envelope; the decoder binds its kind to its exact value."""

    kind: Literal["root", "lane", "sccp_generation"]
    value: Union[None, SumeragiLaneEvidenceScope, SccpGenerationEvidenceScope]


@dataclass(frozen=True)
class SccpForgeryAnchor:
    """Exact original anchor bytes and twelve siblings; not a verified witness."""

    core_hash: str
    result: str
    path: Tuple[str, ...]


@dataclass(frozen=True)
class SccpForgerySubmission:
    """Original fixed-width certificate bytes offered by the server."""

    qc: str
    header: str
    aggregate_signature: str
    anchor: Optional[SccpForgeryAnchor]


@dataclass(frozen=True)
class SccpForgeryRule:
    """Closed first-mismatch label reported by the server."""

    rule: Literal["E1", "E2", "E3", "E4"]
    detail: None


@dataclass(frozen=True)
class SccpForgeryOffender:
    """Original generation member registration, without independent authentication."""

    signer: int
    lane_id: int
    validator: str
    activation_height: int


@dataclass(frozen=True)
class SccpForgeryRecord:
    """Self-contained forgery record DATA with exact certificate and generation."""

    evidence: SccpForgerySubmission
    rule: SccpForgeryRule
    generation: int
    start_height: int
    offenders: Tuple[SccpForgeryOffender, ...]


@dataclass(frozen=True)
class SccpEvidenceOffender:
    """Corresponding recorded signer and peer; SCCP has no native lane stake."""

    signer: int
    peer_id: str
    lane_stake: None


@dataclass(frozen=True)
class SccpEvidenceAttribution:
    """Exact model attribution DATA; signed epoch/context are not scheduling authority."""

    scope: SumeragiEvidenceScope
    instance: str
    height: int
    epoch: int
    context_id: str
    authority_generation: str
    offenders: Tuple[SccpEvidenceOffender, ...]
    safety_violation: bool


@dataclass(frozen=True)
class SccpForgeryEvidenceRecord:
    """Closed SCCP audit payload; parsing grants no signature or penalty authority."""

    record: SccpForgeryRecord
    attribution: SccpEvidenceAttribution
    recorded_height: int
    recorded_view: int
    recorded_ms: int
    consensus_admitted_height: int
    penalty_status: SumeragiEvidencePenaltyStatus


@dataclass(frozen=True)
class SumeragiEvidenceRecord:
    """Current closed kind/value evidence envelope; no flat-record fallback."""

    kind: Literal["NativeSumeragiEvidence", "SccpForgeryEvidence"]
    value: Union[SumeragiNativeEvidenceRecord, SccpForgeryEvidenceRecord]


@dataclass(frozen=True)
class SumeragiEvidenceListPage:
    """Paginated evidence listing."""

    items: List[SumeragiEvidenceRecord]
    total: int


_KAIGI_HEALTH_STATUSES = {"healthy", "degraded", "unavailable"}


@dataclass(frozen=True)
class KaigiRelaySummary:
    """Summary entry returned by ``GET /v1/kaigi/relays``."""

    relay_id: str
    domain: str
    bandwidth_class: int
    hpke_fingerprint_hex: str
    status: Optional[str]
    reported_at_ms: Optional[int]


@dataclass(frozen=True)
class KaigiRelaySummaryList:
    """Response envelope for ``GET /v1/kaigi/relays``."""

    total: int
    items: List[KaigiRelaySummary]


@dataclass(frozen=True)
class KaigiRelayReportedCall:
    """Call metadata reported alongside Kaigi relay health snapshots."""

    domain_id: str
    call_name: str


@dataclass(frozen=True)
class KaigiRelayDomainMetrics:
    """Per-domain metrics emitted by Kaigi relay endpoints."""

    domain: str
    registrations_total: int
    manifest_updates_total: int
    failovers_total: int
    health_reports_total: int


@dataclass(frozen=True)
class KaigiRelayDetail:
    """Detailed relay metadata returned by ``GET /v1/kaigi/relays/{relay_id}``."""

    relay: KaigiRelaySummary
    hpke_public_key_b64: str
    reported_call: Optional[KaigiRelayReportedCall]
    reported_by: Optional[str]
    notes: Optional[str]
    metrics: Optional[KaigiRelayDomainMetrics]


@dataclass(frozen=True)
class KaigiRelayHealthSnapshot:
    """Aggregated relay health counters returned by ``GET /v1/kaigi/relays/health``."""

    healthy_total: int
    degraded_total: int
    unavailable_total: int
    reports_total: int
    registrations_total: int
    failovers_total: int
    domains: List[KaigiRelayDomainMetrics]


@dataclass(frozen=True)
class SumeragiParamsSnapshot:
    """Consensus parameter snapshot returned by ``GET /v1/sumeragi/params``."""

    block_cadence_ms: int
    max_clock_drift_ms: int
    chain_height: int


def parse_sumeragi_json_object(payload: bytes, label: str) -> Dict[str, Any]:
    """Decode strict UTF-8 JSON while retaining typed-parser numeric diagnostics."""

    try:
        text = payload.decode("utf-8", "strict")
    except UnicodeDecodeError as error:
        raise ValueError(f"{label} must be UTF-8 JSON") from error

    def unique_object(pairs: Sequence[Tuple[str, Any]]) -> Dict[str, Any]:
        result: Dict[str, Any] = {}
        for key, value in pairs:
            if key in result:
                raise ValueError(f"{label} contains duplicate field `{key}`")
            result[key] = value
        return result

    def reject_constant(token: str) -> Any:
        raise ValueError(f"{label} contains a non-finite numeric value `{token}`")

    try:
        value = json.loads(
            text,
            object_pairs_hook=unique_object,
            parse_float=Decimal,
            parse_constant=reject_constant,
        )
    except (json.JSONDecodeError, RecursionError) as error:
        raise ValueError(f"{label} must be valid JSON") from error
    if not isinstance(value, dict):
        raise ValueError(f"{label} must be a JSON object")
    return value

@dataclass(frozen=True)
class PeerInfo:
    """Online peer descriptor returned by ``GET /v1/peers``."""

    address: str
    public_key_hex: str

    @classmethod
    def from_payload(cls, payload: Mapping[str, Any]) -> "PeerInfo":
        if not isinstance(payload, Mapping):
            raise RuntimeError("peer payload must be an object")
        address = payload.get("address")
        if not isinstance(address, str) or not address:
            raise RuntimeError("peer payload missing `address`")
        identity = payload.get("id")
        if not isinstance(identity, Mapping):
            raise RuntimeError("peer payload missing `id` object")
        public_key = identity.get("public_key")
        if not isinstance(public_key, str) or not public_key:
            raise RuntimeError("peer payload missing `id.public_key`")
        return cls(address=address, public_key_hex=public_key)


@dataclass(frozen=True)
class PeerTelemetryConfig:
    """Configuration snapshot attached to a telemetry peer entry."""

    public_key_hex: str
    queue_capacity: Optional[int]
    network_block_gossip_size: Optional[int]
    network_block_gossip_period_ms: Optional[int]
    network_tx_gossip_size: Optional[int]
    network_tx_gossip_period_ms: Optional[int]


@dataclass(frozen=True)
class PeerTelemetryLocation:
    """Geolocation metadata for a telemetry peer."""

    lat: float
    lon: float
    country: str
    city: str


@dataclass(frozen=True)
class PeerTelemetryInfo:
    """Entry returned by ``GET /v1/telemetry/peers-info``."""

    url: str
    connected: bool
    telemetry_unsupported: bool
    config: Optional[PeerTelemetryConfig]
    location: Optional[PeerTelemetryLocation]
    connected_peers: Optional[List[str]]


_Section = TypeVar("_Section")


def _optional_section(
    value: object, parse: Callable[[Mapping[str, Any]], _Section]
) -> Optional[_Section]:
    return parse(value) if isinstance(value, Mapping) else None


def _numeric_section(
    payload: Mapping[str, Any], model: type, section: str, missing: str
) -> Dict[str, int]:
    """Read the declared fields of an all-integer configuration section in order."""
    if not isinstance(payload, Mapping):
        raise RuntimeError(f"{section} section must be an object")
    try:
        return {field.name: int(payload[field.name]) for field in fields(model)}
    except (KeyError, TypeError, ValueError) as exc:
        raise RuntimeError(f"{section} section {missing}") from exc


@dataclass(frozen=True)
class LoggerConfig:
    """Logger configuration fragment exposed via ``/v1/configuration``."""

    level: str
    filter: Optional[str]

    @classmethod
    def from_payload(cls, payload: Mapping[str, Any]) -> "LoggerConfig":
        if not isinstance(payload, Mapping):
            raise RuntimeError("logger section must be an object")
        level = payload.get("level")
        if not isinstance(level, str) or not level:
            raise RuntimeError("logger section missing `level`")
        filter_value = payload.get("filter")
        if filter_value is not None and not isinstance(filter_value, str):
            raise RuntimeError("logger section `filter` must be a string when present")
        return cls(level=level, filter=filter_value)

    def to_payload(self) -> Dict[str, Any]:
        return {"level": self.level, "filter": self.filter}


@dataclass(frozen=True)
class NetworkConfig:
    """Network gossip configuration exposed via ``/v1/configuration``."""

    block_gossip_size: int
    block_gossip_period_ms: int
    transaction_gossip_size: int
    transaction_gossip_period_ms: int

    @classmethod
    def from_payload(cls, payload: Mapping[str, Any]) -> "NetworkConfig":
        values = _numeric_section(
            payload, NetworkConfig, "network", "is missing numeric gossip fields"
        )
        return cls(**values)


@dataclass(frozen=True)
class QueueConfig:
    """Transaction queue configuration exposed via ``/v1/configuration``."""

    capacity: int

    @classmethod
    def from_payload(cls, payload: Mapping[str, Any]) -> "QueueConfig":
        values = _numeric_section(payload, QueueConfig, "queue", "missing numeric `capacity`")
        return cls(**values)


@dataclass(frozen=True)
class ConfidentialGasSchedule:
    """Confidential verification gas schedule."""

    proof_base: int
    per_public_input: int
    per_proof_byte: int
    per_nullifier: int
    per_commitment: int

    @classmethod
    def from_payload(cls, payload: Mapping[str, Any]) -> "ConfidentialGasSchedule":
        values = _numeric_section(
            payload, ConfidentialGasSchedule, "confidential gas", "missing numeric fields"
        )
        return cls(**values)

    def to_payload(self) -> Dict[str, Any]:
        return {field.name: getattr(self, field.name) for field in fields(ConfidentialGasSchedule)}


@dataclass(frozen=True)
class TransportNoritoRpcConfig:
    """Norito-RPC transport summary exposed via ``/v1/configuration``."""

    enabled: bool
    stage: str
    require_mtls: bool
    canary_allowlist_size: int

    @classmethod
    def from_payload(cls, payload: Mapping[str, Any]) -> "TransportNoritoRpcConfig":
        if not isinstance(payload, Mapping):
            raise RuntimeError("transport.norito_rpc section must be an object")
        enabled = payload.get("enabled")
        if not isinstance(enabled, bool):
            raise RuntimeError("transport.norito_rpc section missing `enabled`")
        stage = payload.get("stage")
        if not isinstance(stage, str) or not stage:
            raise RuntimeError("transport.norito_rpc section missing `stage`")
        require_mtls = payload.get("require_mtls")
        if not isinstance(require_mtls, bool):
            raise RuntimeError("transport.norito_rpc section missing `require_mtls`")
        try:
            canary_allowlist_size = int(payload["canary_allowlist_size"])
        except (KeyError, TypeError, ValueError) as exc:
            raise RuntimeError(
                "transport.norito_rpc section missing numeric `canary_allowlist_size`"
            ) from exc
        return cls(
            enabled=enabled,
            stage=stage,
            require_mtls=require_mtls,
            canary_allowlist_size=canary_allowlist_size,
        )


@dataclass(frozen=True)
class TransportConfig:
    """Transport configuration exposed via ``/v1/configuration``."""

    norito_rpc: Optional[TransportNoritoRpcConfig]

    @classmethod
    def from_payload(cls, payload: Mapping[str, Any]) -> "TransportConfig":
        if not isinstance(payload, Mapping):
            raise RuntimeError("transport section must be an object")
        return cls(
            norito_rpc=_optional_section(
                payload.get("norito_rpc"), TransportNoritoRpcConfig.from_payload
            )
        )


@dataclass(frozen=True)
class ConfigurationSnapshot:
    """Typed configuration payload returned by ``GET /v1/configuration``."""

    public_key_hex: str
    logger: LoggerConfig
    network: NetworkConfig
    queue: Optional[QueueConfig]
    confidential_gas: Optional[ConfidentialGasSchedule]
    transport: Optional[TransportConfig]

    @classmethod
    def from_payload(cls, payload: Mapping[str, Any]) -> "ConfigurationSnapshot":
        if not isinstance(payload, Mapping):
            raise RuntimeError("configuration response must be an object")
        public_key = payload.get("public_key")
        if not isinstance(public_key, str) or not public_key:
            raise RuntimeError("configuration response missing `public_key`")
        return cls(
            public_key_hex=public_key,
            logger=LoggerConfig.from_payload(payload.get("logger", {})),
            network=NetworkConfig.from_payload(payload.get("network", {})),
            queue=_optional_section(payload.get("queue"), QueueConfig.from_payload),
            confidential_gas=_optional_section(
                payload.get("confidential_gas"), ConfidentialGasSchedule.from_payload
            ),
            transport=_optional_section(payload.get("transport"), TransportConfig.from_payload),
        )

# Keep the public model identity stable even though definitions live in this
# private support module.
for _model in tuple(globals().values()):
    if isinstance(_model, type) and _model.__module__ == __name__:
        _model.__module__ = f"{__package__}.client"
del _model
