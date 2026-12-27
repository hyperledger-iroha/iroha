"""Typed models for Torii Connect registry and policy responses."""

from __future__ import annotations

from dataclasses import dataclass, field
from typing import Any, Dict, List, Mapping, Optional, Sequence


def _payload_copy(payload: Mapping[str, Any], context: str) -> Dict[str, Any]:
    """Consume known fields from a copy so the remainder holds only extra fields."""
    if not isinstance(payload, Mapping):
        raise TypeError(f"{context} must be an object")
    return dict(payload)


def _pop_list(data: Dict[str, Any], name: str, context: str) -> List[Any]:
    value = data.pop(name, None) or []
    if not isinstance(value, list):
        raise TypeError(f"{context} `{name}` must be a list")
    return value


def _pop_string(data: Dict[str, Any], name: str, label: str) -> Optional[str]:
    value = data.pop(name, None)
    if value is not None and not isinstance(value, str):
        raise TypeError(f"{label} must be a string when present")
    return value


def _pop_int(data: Dict[str, Any], name: str, error: str) -> Optional[int]:
    value = data.pop(name, None)
    if value is None:
        return None
    try:
        return int(value)
    except (TypeError, ValueError) as exc:
        raise TypeError(error) from exc


def _entry_fields(
    data: Dict[str, Any], context: str, namespace_error: str
) -> tuple[str, tuple[str, ...], Mapping[str, Any], Mapping[str, Any]]:
    app_id = data.pop("app_id", None)
    if not isinstance(app_id, str) or not app_id:
        raise TypeError(f"{context} requires string `app_id` field")
    namespaces = []
    for item in _pop_list(data, "namespaces", context):
        if not isinstance(item, str):
            raise TypeError(f"{context} `namespaces` {namespace_error}")
        namespaces.append(item)
    metadata = data.pop("metadata", None) or {}
    if not isinstance(metadata, Mapping):
        raise TypeError(f"{context} `metadata` must be an object")
    policy = data.pop("policy", None) or {}
    if not isinstance(policy, Mapping):
        raise TypeError(f"{context} `policy` must be an object")
    return app_id, tuple(namespaces), metadata, policy


def _present_fields(record: object, names: Sequence[str]) -> Dict[str, Any]:
    return {name: value for name in names if (value := getattr(record, name)) is not None}


_APP_TEXT_FIELDS = ("display_name", "description", "icon_url")


@dataclass(frozen=True)
class ConnectAppRecord:
    """Registered Connect application metadata."""

    app_id: str
    display_name: Optional[str]
    description: Optional[str]
    icon_url: Optional[str]
    namespaces: Sequence[str]
    metadata: Mapping[str, Any]
    policy: Mapping[str, Any]
    extra: Mapping[str, Any] = field(default_factory=dict, repr=False)

    @classmethod
    def from_payload(cls, payload: Mapping[str, Any]) -> "ConnectAppRecord":
        context = "connect app entry"
        data = _payload_copy(payload, context)
        app_id, namespaces, metadata, policy = _entry_fields(data, context, "must contain strings")
        text = {name: _pop_string(data, name, f"{context} `{name}`") for name in _APP_TEXT_FIELDS}
        return cls(
            app_id=app_id,
            **text,
            namespaces=namespaces,
            metadata=dict(metadata),
            policy=dict(policy),
            extra=data,
        )

    def to_payload(self) -> Dict[str, Any]:
        """Serialize the record back into a JSON-friendly mapping."""

        payload: Dict[str, Any] = dict(self.extra)
        payload["app_id"] = self.app_id
        payload.update(_present_fields(self, _APP_TEXT_FIELDS))
        payload["namespaces"] = list(self.namespaces)
        payload["metadata"] = dict(self.metadata)
        payload["policy"] = dict(self.policy)
        return payload


@dataclass(frozen=True)
class ConnectAppRegistryPage:
    """Paginated Connect application registry results."""

    items: Sequence[ConnectAppRecord]
    total: Optional[int]
    next_cursor: Optional[str]
    extra: Mapping[str, Any] = field(default_factory=dict, repr=False)

    @classmethod
    def from_payload(cls, payload: Mapping[str, Any]) -> "ConnectAppRegistryPage":
        context = "connect app registry"
        data = _payload_copy(payload, f"{context} payload")
        items = tuple(
            ConnectAppRecord.from_payload(entry) for entry in _pop_list(data, "items", context)
        )
        total = _pop_int(data, "total", "connect app registry `total` must be numeric when present")
        cursor = _pop_string(data, "next_cursor", "connect app registry cursor")
        return cls(items=items, total=total, next_cursor=cursor, extra=data)


@dataclass(frozen=True)
class ConnectAdmissionManifestEntry:
    """Admission control record for a Connect application."""

    app_id: str
    namespaces: Sequence[str]
    metadata: Mapping[str, Any]
    policy: Mapping[str, Any]
    extra: Mapping[str, Any] = field(default_factory=dict, repr=False)

    @classmethod
    def from_payload(cls, payload: Mapping[str, Any]) -> "ConnectAdmissionManifestEntry":
        context = "connect admission entry"
        data = _payload_copy(payload, context)
        app_id, namespaces, metadata, policy = _entry_fields(
            data, context, "values must be strings"
        )
        return cls(
            app_id=app_id,
            namespaces=namespaces,
            metadata=dict(metadata),
            policy=dict(policy),
            extra=data,
        )


@dataclass(frozen=True)
class ConnectAdmissionManifest:
    """Connect admission manifest describing allowed applications."""

    version: Optional[int]
    entries: Sequence[ConnectAdmissionManifestEntry]
    manifest_hash: Optional[str]
    updated_at: Optional[str]
    extra: Mapping[str, Any] = field(default_factory=dict, repr=False)

    @classmethod
    def from_payload(cls, payload: Mapping[str, Any]) -> "ConnectAdmissionManifest":
        context = "connect admission manifest"
        data = _payload_copy(payload, f"{context} payload")
        entries = tuple(
            ConnectAdmissionManifestEntry.from_payload(entry)
            for entry in _pop_list(data, "entries", context)
        )
        version = _pop_int(data, "version", "connect admission manifest `version` must be numeric")
        return cls(
            version=version,
            entries=entries,
            manifest_hash=_pop_string(data, "manifest_hash", f"{context} `manifest_hash`"),
            updated_at=_pop_string(data, "updated_at", f"{context} `updated_at`"),
            extra=data,
        )

    def to_payload(self) -> Dict[str, Any]:
        """Serialize the manifest to a JSON-serializable mapping."""

        payload: Dict[str, Any] = dict(self.extra)
        payload["entries"] = [
            {
                "app_id": entry.app_id,
                "namespaces": list(entry.namespaces),
                "metadata": dict(entry.metadata),
                "policy": dict(entry.policy),
                **dict(entry.extra),
            }
            for entry in self.entries
        ]
        payload.update(_present_fields(self, ("version", "manifest_hash", "updated_at")))
        return payload


_NUMERIC_POLICY_FIELDS = (
    "ws_max_sessions",
    "ws_per_ip_max_sessions",
    "ws_rate_per_ip_per_min",
    "session_ttl_ms",
    "frame_max_bytes",
    "session_buffer_max_bytes",
    "ping_interval_ms",
    "ping_miss_tolerance",
    "ping_min_interval_ms",
)


@dataclass(frozen=True)
class ConnectAppPolicyControls:
    """Runtime-configurable Connect policy toggles."""

    relay_enabled: Optional[bool]
    ws_max_sessions: Optional[int]
    ws_per_ip_max_sessions: Optional[int]
    ws_rate_per_ip_per_min: Optional[int]
    session_ttl_ms: Optional[int]
    frame_max_bytes: Optional[int]
    session_buffer_max_bytes: Optional[int]
    ping_interval_ms: Optional[int]
    ping_miss_tolerance: Optional[int]
    ping_min_interval_ms: Optional[int]
    extra: Mapping[str, Any] = field(default_factory=dict, repr=False)

    @classmethod
    def from_payload(cls, payload: Mapping[str, Any]) -> "ConnectAppPolicyControls":
        data = _payload_copy(payload, "connect app policy payload")
        relay_enabled = data.pop("relay_enabled", None)
        if relay_enabled is not None and not isinstance(relay_enabled, bool):
            raise TypeError("connect app policy `relay_enabled` must be boolean when present")
        limits = {
            name: _pop_int(data, name, f"connect app policy field `{name}` must be numeric")
            for name in _NUMERIC_POLICY_FIELDS
        }
        return cls(relay_enabled=relay_enabled, **limits, extra=data)

    def to_payload(self) -> Dict[str, Any]:
        """Serialize the policy controls back to a JSON-serializable mapping."""

        payload = dict(self.extra)
        payload.update(_present_fields(self, ("relay_enabled", *_NUMERIC_POLICY_FIELDS)))
        return payload
