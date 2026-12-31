"""Exact operator-auth transport for the existing ISO 20022 client APIs."""

from __future__ import annotations

import hashlib
import math
import re
from dataclasses import dataclass
from typing import Any, Dict, List, Mapping, Optional, Sequence, Tuple
from urllib.parse import urlencode

import requests
from iroha_torii_client.canonical_request_v1 import require_zero_retry_adapter

_RETIRED_ISO_AUTH_HEADERS = frozenset(
    {
        "authorization",
        "proxy-authorization",
        "cookie",
        "cookie2",
        "x-api-token",
        "x-iroha-account",
        "x-iroha-signature",
        "x-iroha-timestamp-ms",
        "x-iroha-nonce",
        "x-iroha-public-key",
        "x-iroha-witness",
        "x-iroha-iso-profile",
        "x-iroha-operator-public-key",
        "x-iroha-operator-timestamp-ms",
        "x-iroha-operator-nonce",
        "x-iroha-operator-signature",
    }
)
_PROFILE_ID = re.compile(r"[a-z0-9](?:[a-z0-9-]*[a-z0-9])?\Z")
_ISO_STATUS_VALUES = {
    "pending": "Pending",
    "accepted": "Accepted",
    "rejected": "Rejected",
}
# The current ISO bridge's IsoMessageRecordV2::derived_status pairs.
_PACS002_BY_STATUS = {
    "Pending": frozenset({"ACTC", "ACSP", "ACWC", "PDNG"}),
    "Accepted": frozenset({"ACSP", "ACSC"}),
    "Rejected": frozenset({"RJCT"}),
}
_PACS002_STATUS_CODES = frozenset(code for codes in _PACS002_BY_STATUS.values() for code in codes)
_ISO_RESPONSE_MAX_BYTES = 64 * 1024 * 1024


def normalize_iso_optional_string(
    value: Any,
    context: str,
    *,
    allow_empty: bool = False,
) -> Optional[str]:
    """Normalize one optional ISO string field."""

    if value is None:
        return None
    if not isinstance(value, str):
        raise TypeError(f"{context} must be a string")
    trimmed = value.strip()
    if not trimmed and not allow_empty:
        return None
    return trimmed


def normalize_iso_string_array(value: Any, context: str) -> Tuple[str, ...]:
    """Normalize an optional ISO string array."""

    if value is None:
        return ()
    if isinstance(value, (str, bytes, bytearray)) or not isinstance(value, Sequence):
        raise TypeError(f"{context} must be an array of strings")
    entries: List[str] = []
    for index, entry in enumerate(value):
        if not isinstance(entry, str):
            raise TypeError(f"{context}[{index}] must be a string")
        trimmed = entry.strip()
        if not trimmed:
            raise ValueError(f"{context}[{index}] must be a non-empty string")
        entries.append(trimmed)
    return tuple(entries)


def normalize_iso_status(value: Any, context: str) -> str:
    """Normalize an ISO submission status."""

    if not isinstance(value, str):
        raise TypeError(f"{context} must be a string")
    trimmed = value.strip().lower()
    if not trimmed:
        raise ValueError(f"{context} must be non-empty")
    normalized = _ISO_STATUS_VALUES.get(trimmed)
    if normalized is None:
        allowed = ", ".join(sorted(_ISO_STATUS_VALUES.values()))
        raise ValueError(f"{context} must be one of {allowed}")
    return normalized


def normalize_pacs002_code(value: Any, context: str) -> Optional[str]:
    """Normalize an optional pacs.002 status code."""

    if value is None:
        return None
    if not isinstance(value, str):
        raise TypeError(f"{context} must be a string or null")
    trimmed = value.strip().upper()
    if trimmed not in _PACS002_STATUS_CODES:
        allowed = ", ".join(sorted(_PACS002_STATUS_CODES))
        raise ValueError(f"{context} must be one of {allowed}")
    return trimmed


def normalize_iso_lifecycle(record: Mapping[str, Any], context: str) -> Tuple[str, Optional[str]]:
    """A pacs.002 code, when reported, must be consistent with the bridge state."""

    status = normalize_iso_status(record.get("status"), f"{context}.status")
    code = normalize_pacs002_code(record.get("pacs002_code"), f"{context}.pacs002_code")
    if code is not None and code not in _PACS002_BY_STATUS[status]:
        raise ValueError(f"{context}.pacs002_code conflicts with status {status}")
    return status, code


def is_iso_status_terminal(status: Optional[Any], resolve_on_accepted: bool) -> bool:
    """Return whether a parsed ISO status satisfies the caller's wait policy."""

    if status is None:
        return False
    # Torii retains Accepted when the ledger settles and advances ACSP to ACSC.
    return status.status == "Rejected" or (
        status.status == "Accepted" and (status.pacs002_code == "ACSC" or resolve_on_accepted)
    )


def normalize_iso_wait_kwargs(
    options: Optional[Mapping[str, Any]],
    *,
    context: str,
) -> Dict[str, Any]:
    """Check the same wait options before a payment submission or standalone poll."""

    if options is None:
        return {}
    if not isinstance(options, Mapping):
        raise TypeError(f"{context} must be a mapping when provided")
    allowed = ("poll_interval", "max_attempts", "resolve_on_accepted", "timeout", "on_poll")
    normalized = dict(options)
    extras = [str(key) for key in normalized if key not in allowed]
    if extras:
        extras_str = ", ".join(sorted(extras))
        raise ValueError(f"{context} contains unsupported fields: {extras_str}")
    for key in ("poll_interval", "timeout"):
        if key not in normalized or (key == "timeout" and normalized[key] is None):
            continue
        value = normalized[key]
        if isinstance(value, bool) or not isinstance(value, (int, float)):
            raise TypeError(f"{context}.{key} must be a number")
        if not math.isfinite(value) or value < 0 or (key == "timeout" and value == 0):
            bound = "positive" if key == "timeout" else "non-negative"
            raise ValueError(f"{context}.{key} must be finite and {bound}")
    if "max_attempts" in normalized:
        attempts = normalized["max_attempts"]
        if isinstance(attempts, bool) or not isinstance(attempts, int):
            raise TypeError(f"{context}.max_attempts must be a positive integer")
        if attempts <= 0:
            raise ValueError(f"{context}.max_attempts must be a positive integer")
    if not isinstance(normalized.get("resolve_on_accepted", False), bool):
        raise TypeError(f"{context}.resolve_on_accepted must be a boolean")
    on_poll = normalized.get("on_poll")
    if on_poll is not None and not callable(on_poll):
        raise TypeError(f"{context}.on_poll must be callable when provided")
    return normalized


@dataclass(frozen=True)
class OperatorSigningContext:
    """Immutable exact-network key pair for generated Torii operator auth."""

    network_id: Any
    key_pair: Any

    def __post_init__(self) -> None:
        from .crypto import _require_network_id

        network_id = _require_network_id(
            self.network_id,
            "OperatorSigningContext.network_id",
        )
        signer = getattr(self.key_pair, "sign", None)
        public_key = getattr(self.key_pair, "public_key_multihash", None)
        if not callable(signer):
            raise TypeError("OperatorSigningContext.key_pair must expose sign(message)")
        if not isinstance(public_key, str):
            raise TypeError("OperatorSigningContext.key_pair must expose public_key_multihash")
        if (
            not public_key
            or public_key.strip() != public_key
            or not public_key.isascii()
            or any(ord(character) < 0x21 or ord(character) > 0x7E for character in public_key)
        ):
            raise ValueError("operator public key must be exact non-empty printable ASCII")
        object.__setattr__(self, "network_id", network_id)


class ToriiClientIsoOperatorContextMixin:
    """Store the operator context without exposing a mutable public setter."""

    __operator_signing_context: Optional[OperatorSigningContext] = None

    def _install_operator_signing_context(
        self,
        value: Optional[OperatorSigningContext],
    ) -> None:
        if value is not None and not isinstance(value, OperatorSigningContext):
            raise TypeError("operator_signing_context must be an OperatorSigningContext")
        self.__operator_signing_context = value

    @property
    def operator_signing_context(self) -> Optional[OperatorSigningContext]:
        """Immutable exact-network context used only by operator APIs."""

        return self.__operator_signing_context

    def _submit_iso_message(
        self,
        path: str,
        message: Any,
        *,
        content_type: Optional[str],
        profile: Optional[str],
        timeout: Optional[float],
        context: str,
    ) -> Optional[Any]:
        payload = normalize_iso_payload(message, f"{context}.message")
        return submit_iso_message(
            self,
            path,
            payload,
            content_type=content_type,
            profile=profile,
            timeout=timeout,
            context=context,
        )

    def _operator_get(
        self,
        path: str,
        *,
        headers: Optional[Mapping[str, str]] = None,
        timeout: Optional[float] = None,
        stream: bool = False,
        context: str = "operator GET",
    ) -> Any:
        """Sign and dispatch one exact-network operator GET without redirect or retry."""

        return operator_get(
            self,
            path,
            headers=headers,
            timeout=timeout,
            stream=stream,
            context=context,
        )

    def _operator_post(
        self,
        path: str,
        body: bytes,
        *,
        content_type: str = "application/json",
        headers: Optional[Mapping[str, str]] = None,
        timeout: Optional[float] = None,
        context: str = "operator POST",
    ) -> Any:
        """Sign and dispatch one exact-network operator POST of ``body`` without redirect or retry."""

        return operator_post(
            self,
            path,
            body,
            content_type=content_type,
            headers=headers,
            timeout=timeout,
            context=context,
        )


def _require_profile(value: Optional[str], context: str) -> Optional[str]:
    if value is None:
        return None
    if not isinstance(value, str):
        raise TypeError(f"{context} must be a string")
    if _PROFILE_ID.fullmatch(value) is None:
        raise ValueError(f"{context} must be a canonical lowercase profile id")
    return value


def normalize_iso_payload(message: Any, context: str) -> bytes:
    """Snapshot the exact XML bytes for both operator signing and status recovery."""

    if isinstance(message, (bytes, bytearray, memoryview)):
        payload = bytes(message)
        if not payload:
            raise ValueError(f"{context} must be non-empty")
        return payload
    if isinstance(message, str):
        if not message.strip():
            raise ValueError(f"{context} must be a non-empty string")
        return message.encode("utf-8")
    raise TypeError(f"{context} must be bytes or a UTF-8 string")


def _reject_retired_auth(
    client: Any,
    context: str,
    headers: Optional[Mapping[str, Any]] = None,
) -> None:
    session = getattr(client, "_session", None)
    for source in (
        getattr(client, "_default_headers", {}),
        getattr(session, "headers", {}),
        headers or {},
    ):
        for name in source:
            if str(name).lower() in _RETIRED_ISO_AUTH_HEADERS:
                raise ValueError(
                    f"{context} requires generated operator signing; header {name} is not accepted"
                )
    if getattr(session, "auth", None) is not None:
        raise ValueError(
            f"{context} requires generated operator signing; Session.auth is not accepted"
        )
    cookies = getattr(session, "cookies", None)
    if cookies is not None:
        try:
            has_cookies = len(cookies) != 0
        except TypeError as exc:
            raise TypeError(f"{context} requires a sized Session.cookies jar") from exc
        if has_cookies:
            raise ValueError(
                f"{context} requires generated operator signing; Session.cookies is not accepted"
            )


def _require_one_shot_transport(client: Any, target: str, context: str) -> None:
    try:
        retry_total = client._session.get_adapter(f"{client._base_url}{target}").max_retries.total
    except (AttributeError, LookupError, ValueError) as exc:
        raise ValueError(f"{context} requires a verifiable one-shot HTTP transport") from exc
    if retry_total is not False and retry_total != 0:
        raise ValueError(f"{context} requires transport retries to be disabled")


def _signed_headers(
    client: Any,
    method: str,
    target: str,
    body: bytes,
    context: str,
) -> dict[str, str]:
    signing_context = client.operator_signing_context
    if signing_context is None:
        raise ValueError(f"{context} requires immutable operator_signing_context")
    _reject_retired_auth(client, context)
    _require_one_shot_transport(client, target, context)
    return client.build_operator_signature_headers(
        network_id=signing_context.network_id,
        method=method,
        path=target,
        body=body,
        key_pair=signing_context.key_pair,
    )


def operator_get(
    client: Any,
    path: str,
    *,
    headers: Optional[Mapping[str, str]],
    timeout: Optional[float],
    stream: bool,
    context: str,
) -> Any:
    """Sign and dispatch one exact-path, empty-body operator GET."""

    if not isinstance(path, str) or not path.startswith("/") or "#" in path:
        raise ValueError(f"{context} path must be an absolute-path reference without a fragment")
    _reject_retired_auth(client, context, headers)
    final_headers = _signed_headers(client, "GET", path, b"", context)
    if headers is not None:
        for name, value in headers.items():
            final_headers[str(name)] = str(value)
    response = client._request(
        "GET",
        path,
        data=b"",
        headers=final_headers,
        timeout=timeout,
        stream=stream,
        allow_retry=False,
        allow_redirects=False,
    )
    return response


def operator_post(
    client: Any,
    path: str,
    body: bytes,
    *,
    content_type: str,
    headers: Optional[Mapping[str, str]],
    timeout: Optional[float],
    context: str,
) -> Any:
    """Sign and dispatch one exact-path operator POST; the signature covers the exact body."""

    if not isinstance(path, str) or not path.startswith("/") or "#" in path:
        raise ValueError(f"{context} path must be an absolute-path reference without a fragment")
    if type(body) is not bytes:
        raise TypeError(f"{context} body must be exact immutable bytes")
    _reject_retired_auth(client, context, headers)
    final_headers = _signed_headers(client, "POST", path, body, context)
    final_headers["Content-Type"] = content_type
    final_headers["Accept"] = "application/json"
    if headers is not None:
        for name, value in headers.items():
            final_headers[str(name)] = str(value)
    return client._request(
        "POST",
        path,
        data=body,
        headers=final_headers,
        timeout=timeout,
        allow_retry=False,
        allow_redirects=False,
    )


def _iso_endpoint(client: Any, method: str, target: str, context: str) -> str:
    """Check the URL Requests will send and the adapter selected for that URL."""

    session = client._session
    if getattr(session, "params", None):
        raise ValueError(f"{context} forbids Session.params on a signed request target")
    if any(getattr(session, "hooks", {}).values()):
        raise ValueError(f"{context} forbids session response hooks that can repeat a request")
    url = f"{client._base_url}{target}"
    prepared = requests.Request(method, url).prepare()
    if not prepared.url or prepared.path_url != target:
        raise ValueError(f"{context} requires an exact request target")
    # A normalized origin can select a different adapter from the raw URL
    # checked by _signed_headers and the client's _request.
    if prepared.url != url:
        require_zero_retry_adapter(session, prepared.url)
    return prepared.url


def _request_iso_record(
    client: Any,
    target: str,
    *,
    payload: Optional[bytes] = None,
    content_type: Optional[str] = None,
    timeout: Optional[float],
    context: str,
) -> Optional[Mapping[str, Any]]:
    """Bind one submission or status read to its exact signed endpoint."""

    method = "GET" if payload is None else "POST"
    endpoint = _iso_endpoint(client, method, target, context)
    headers = _signed_headers(client, method, target, payload or b"", context)
    headers["Accept"] = "application/json"
    if payload is not None:
        headers["Content-Type"] = (
            content_type.strip()
            if isinstance(content_type, str) and content_type.strip()
            else "application/xml"
        )
    # A delegated signer can change the Session during signing.
    if _iso_endpoint(client, method, target, context) != endpoint:
        raise ValueError(f"{context} endpoint changed during signing")
    response = client._request(
        method,
        target,
        data=payload,
        headers=headers,
        timeout=timeout,
        stream=True,
        allow_retry=False,
        allow_redirects=False,
    )
    try:
        url = getattr(response, "url", None)
        if getattr(response, "history", None) or (url is not None and url != endpoint):
            raise RuntimeError(f"{context} response did not come from the requested endpoint")
        if 200 <= response.status_code < 300 and "x-iroha-reject-code" in response.headers:
            raise RuntimeError(f"{context} success response must not include x-iroha-reject-code")
    except BaseException:
        response.close()
        raise

    client._expect_status(response, (200,) if payload is None else (202,))
    record = client._bounded_strict_json_object_response(response, _ISO_RESPONSE_MAX_BYTES, context)
    if record is not None:
        message_id = record.get("message_id")
        if not isinstance(message_id, str) or not message_id or message_id.strip() != message_id:
            raise RuntimeError(f"{context}.message_id must be an exact nonempty string")
        normalize_iso_lifecycle(record, context)
    return record


def submit_iso_message(
    client: Any,
    path: str,
    payload: bytes,
    *,
    content_type: Optional[str],
    profile: Optional[str],
    timeout: Optional[float],
    context: str,
) -> Optional[Any]:
    """Sign and dispatch one existing pacs submission exactly once."""

    profile_id = _require_profile(profile, f"{context}.profile")
    target = path if profile_id is None else f"{path}?{urlencode({'profile': profile_id})}"
    record = _request_iso_record(
        client,
        target,
        payload=payload,
        content_type=content_type,
        timeout=timeout,
        context=context,
    )
    if record is not None:
        reported = record.get("payload_hash")
        if reported is not None and reported != hashlib.sha256(payload).hexdigest():
            raise RuntimeError("ISO submission payload_hash does not match the submitted XML")
    return record


def get_iso_message_status(
    client: Any,
    path: str,
    *,
    sender: Optional[str] = None,
    timeout: Optional[float],
    context: str,
) -> Optional[Any]:
    """Sign and dispatch one existing ISO status read exactly once."""

    target = path if sender is None else f"{path}?{urlencode({'sender': sender})}"
    record = _request_iso_record(client, target, timeout=timeout, context=context)
    if (
        record is not None
        and sender is not None
        and record.get("admitting_participant_id") != sender
    ):
        raise RuntimeError(
            "ISO status response admitting_participant_id does not match the requested sender"
        )
    return record
