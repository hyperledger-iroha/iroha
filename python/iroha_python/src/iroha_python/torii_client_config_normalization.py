"""Scalar and collection normalization for Torii client configuration."""

from __future__ import annotations

import math
from typing import Any, Dict, Iterable, Mapping, Optional

_HTTP_METHODS = frozenset({"DELETE", "GET", "HEAD", "OPTIONS", "PATCH", "POST", "PUT"})
_DEFAULT_RETRY_STATUSES = frozenset({429, 502, 503, 504})
_DEFAULT_RETRY_METHODS = frozenset({"GET", "HEAD", "OPTIONS"})


def _coerce_int(value: Any, name: str, *, allow_zero: bool = False) -> Optional[int]:
    if value is None or value == "":
        return None
    if isinstance(value, bool):
        raise TypeError(f"{name} must be an integer")
    if isinstance(value, int):
        number = value
    elif isinstance(value, str):
        digits = value[1:] if value.startswith("-") else value
        if not digits.isdecimal():
            raise TypeError(f"{name} must be an integer")
        number = int(value)
    else:
        raise TypeError(f"{name} must be an integer")
    if number < 0 or (number == 0 and not allow_zero):
        raise ValueError(f"{name} must be {'non-negative' if allow_zero else 'positive'}")
    return number


def _coerce_float(value: Any, name: str, *, allow_zero: bool = False) -> Optional[float]:
    if value is None or value == "":
        return None
    if isinstance(value, bool):
        raise TypeError(f"{name} must be numeric")
    try:
        number = float(value)
    except (TypeError, ValueError):
        raise TypeError(f"{name} must be numeric") from None
    if not math.isfinite(number):
        raise ValueError(f"{name} must be finite")
    if number < 0 or (number == 0 and not allow_zero):
        raise ValueError(f"{name} must be greater than 0")
    return number


def _seconds(source: Mapping[str, Any], key: str) -> Optional[float]:
    millis, seconds = source.get(f"{key}_ms"), source.get(key)
    allow_zero = key != "timeout"
    label = "duration" if allow_zero else "timeout"
    parsed = _coerce_float(millis, f"{label}_ms", allow_zero=allow_zero)
    if parsed is not None:
        return parsed / 1000.0
    return _coerce_float(seconds, label, allow_zero=allow_zero)


def _backoff_multiplier(value: Any) -> Optional[float]:
    multiplier = _coerce_float(value, "backoff_multiplier")
    if multiplier is not None and multiplier < 1.0:
        raise ValueError("backoff_multiplier must be at least 1")
    return multiplier


def _retry_entries(value: Any) -> Optional[Iterable[Any]]:
    """Only comma-separated settings trim whitespace and skip blank entries."""
    if value is None or value == "":
        return None
    if isinstance(value, str):
        return [part for item in value.split(",") if (part := item.strip())]
    if isinstance(value, (list, tuple, set)):
        return value
    return [value]


def _retry_statuses(entries: Iterable[Any], *, from_config: bool) -> set[int]:
    name = "retry_statuses" if from_config else "retry_on_status"
    result: set[int] = set()
    for status in entries:
        if from_config:
            if isinstance(status, bool) or not isinstance(status, (int, str)):
                raise TypeError("retry_statuses entries must be integers")
            if isinstance(status, str) and not status.isdecimal():
                raise TypeError("retry_statuses entries must be integers")
            status = int(status)
        elif isinstance(status, bool) or not isinstance(status, int):
            raise TypeError("retry_on_status entries must be HTTP status integers")
        if not 400 <= status <= 599:
            raise ValueError(f"{name} entries must be HTTP error statuses (400..599)")
        result.add(status)
    return result


def _retry_methods(entries: Iterable[Any], *, from_config: bool) -> set[str]:
    name = "retry_methods" if from_config else "retry_on_methods"
    result: set[str] = set()
    for entry in entries:
        if not isinstance(entry, str) or not entry or entry != entry.strip():
            if from_config:
                raise TypeError("retry_methods entries must be non-empty strings")
            raise TypeError("retry_on_methods entries must be non-empty HTTP method strings")
        method = entry.upper()
        if method not in _HTTP_METHODS:
            raise ValueError(f"{name} contains unsupported HTTP method {entry!r}")
        result.add(method)
    return result


def _normalize_retry_statuses(value: Optional[Iterable[Any]]) -> frozenset[int]:
    if value is None:
        return _DEFAULT_RETRY_STATUSES
    if isinstance(value, (str, bytes, bytearray)):
        raise TypeError("retry_on_status must be an iterable of HTTP status integers")
    return frozenset(_retry_statuses(value, from_config=False))


def _normalize_retry_methods(value: Optional[Iterable[Any]]) -> frozenset[str]:
    if value is None:
        return _DEFAULT_RETRY_METHODS
    if isinstance(value, (str, bytes, bytearray)):
        raise TypeError("retry_on_methods must be an iterable of HTTP method strings")
    return frozenset(_retry_methods(value, from_config=False))


def _retry_options(source: Mapping[str, Any]) -> Dict[str, Any]:
    """Return the timeout and retry settings supplied by one configuration layer."""
    for key in ("timeout", "backoff_initial", "max_backoff"):
        if source.get(f"{key}_ms") is not None and source.get(key) is not None:
            raise TypeError(f"torii_client config cannot contain both {key}_ms and {key}")

    options: Dict[str, Any] = {
        "timeout": _seconds(source, "timeout"),
        "max_retries": _coerce_int(source.get("max_retries"), "max_retries", allow_zero=True),
        "backoff_initial": _seconds(source, "backoff_initial"),
        "backoff_multiplier": _backoff_multiplier(source.get("backoff_multiplier")),
        "max_backoff": _seconds(source, "max_backoff"),
    }
    statuses = _retry_entries(source.get("retry_statuses"))
    if statuses is not None:
        options["retry_statuses"] = _retry_statuses(statuses, from_config=True)
    methods = _retry_entries(source.get("retry_methods"))
    if methods is not None:
        options["retry_methods"] = _retry_methods(methods, from_config=True)
    return {key: value for key, value in options.items() if value is not None}


def _normalize_headers(headers: Any) -> Dict[str, str]:
    if headers is None:
        return {}
    if not isinstance(headers, Mapping):
        raise TypeError("default_headers must be a mapping")
    normalized: Dict[str, str] = {}
    for key, value in headers.items():
        if not isinstance(key, str) or not key:
            raise TypeError("default_headers names must be non-empty strings")
        if not isinstance(value, str):
            raise TypeError(f"default_headers[{key!r}] must be a string")
        if any(ord(character) < 0x20 or ord(character) == 0x7F for character in value):
            raise ValueError(
                f"default_headers[{key!r}] must not contain control characters"
            )
        normalized[key] = value
    return normalized
