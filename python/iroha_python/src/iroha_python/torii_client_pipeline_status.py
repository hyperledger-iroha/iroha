"""Pipeline receipt, status response and option validation."""

from __future__ import annotations

import math
import re
from typing import Any, Mapping, Optional

_TRANSACTION_STATUS_SCOPES = frozenset({"local", "global"})


def _transaction_receipt_hash_hex(receipt: Any) -> str:
    """Validate an external transaction receipt and extract its single intent hash."""

    # Nexus imports the wait helpers at SDK startup. Load Torii only when a
    # submission actually returns a receipt to validate.
    from iroha_torii_client._public_key_multihash import decode_canonical_public_key_multihash
    from iroha_torii_client.canonical_request_v1 import CANONICAL_REQUEST_MAX_SIGNATURE_BYTES_V1
    from iroha_torii_client.client import _offline_hash_literal

    if not isinstance(receipt, Mapping) or set(receipt) != {"payload", "signature"}:
        raise ValueError("transaction receipt must contain exactly payload and signature")
    payload = receipt["payload"]
    if not isinstance(payload, Mapping) or set(payload) != {
        "entrypoint_hash",
        "signed_transaction_hash",
        "submitted_at_ms",
        "submitted_at_height",
        "signer",
    }:
        raise ValueError("transaction receipt payload has missing or unsupported fields")
    # A delegated submitter may return objects with custom equality semantics.
    for field in ("entrypoint_hash", "signed_transaction_hash"):
        if type(payload[field]) is not str:
            raise ValueError(f"transaction receipt {field} must be a hash literal string")
    literal = _offline_hash_literal(payload["entrypoint_hash"], "transaction receipt entrypoint_hash")
    if payload["signed_transaction_hash"] != literal:
        raise ValueError("transaction receipt signed_transaction_hash differs from entrypoint_hash")
    for field in ("submitted_at_ms", "submitted_at_height"):
        if type(payload[field]) is not int or not 0 <= payload[field] < 1 << 64:
            raise ValueError(f"transaction receipt {field} must be a u64")
    # The wire spelling and the key material must both be valid.
    from .crypto import parse_public_key_multihash

    signer, _ = decode_canonical_public_key_multihash(payload["signer"], "transaction receipt signer")
    parse_public_key_multihash(signer)
    signature = receipt["signature"]
    if (
        not isinstance(signature, str)
        or len(signature) > 2 * CANONICAL_REQUEST_MAX_SIGNATURE_BYTES_V1
        or re.fullmatch(r"(?:[0-9A-F]{2})+", signature) is None
    ):
        raise ValueError("transaction receipt signature must be uppercase hexadecimal bytes")
    if not signature.strip("0"):
        raise ValueError("transaction receipt signature must not be all zero")
    return literal[5:69].lower()


def _validate_transaction_wait_options(
    *,
    interval: float = 1.0,
    timeout: Optional[float] = None,
    max_attempts: Optional[int] = None,
    on_status: Any = None,
    submitting: bool = False,
) -> None:
    """Check polling arguments before a transaction can be submitted."""

    for name, value in (("interval", interval), ("timeout", timeout)):
        if name == "timeout" and value is None:
            continue
        message = f"wait_for_transaction_status.{name} must be a finite non-negative number"
        if isinstance(value, bool) or not isinstance(value, (int, float)):
            raise TypeError(message)
        if not math.isfinite(value) or value < 0:
            raise ValueError(message)
        if submitting and name == "timeout" and value == 0:
            raise ValueError("wait_for_transaction_status.timeout must be positive before submission")
    if max_attempts is not None:
        message = "wait_for_transaction_status.max_attempts must be a positive integer"
        if isinstance(max_attempts, bool) or not isinstance(max_attempts, int):
            raise TypeError(message)
        if max_attempts <= 0:
            raise ValueError(message)
    if on_status is not None and not callable(on_status):
        raise TypeError("wait_for_transaction_status.on_status must be callable")


def _extract_pipeline_status_kind(payload: Any) -> Optional[str]:
    """Return the pipeline status ``kind`` from a Torii response, if present."""

    if not isinstance(payload, Mapping):
        return None
    status = payload.get("status")
    if not isinstance(status, Mapping):
        return None
    kind = status.get("kind")
    return kind if isinstance(kind, str) else None


def _normalize_transaction_status_scope(value: str, context: str) -> str:
    if not isinstance(value, str):
        raise TypeError(f"{context} must be a string")
    if not value:
        raise ValueError(f"{context} must be a non-empty string")
    if value not in _TRANSACTION_STATUS_SCOPES:
        raise ValueError(f"{context} must be one of: local, global")
    return value
