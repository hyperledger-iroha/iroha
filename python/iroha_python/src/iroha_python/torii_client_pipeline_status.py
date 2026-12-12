"""Pipeline-status response and option normalization."""

from __future__ import annotations

import math
from typing import Any, Mapping, Optional

_TRANSACTION_STATUS_SCOPES = frozenset({"local", "global"})


def _validate_transaction_wait_options(
    *,
    interval: float = 1.0,
    timeout: Optional[float] = None,
    max_attempts: Optional[int] = None,
    on_status: Any = None,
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
