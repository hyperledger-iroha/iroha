#!/usr/bin/env python3
"""Publish ISO 20022 audit export anchors to external archival/notary services.

Purpose:
  This operator-side adapter consumes the digest-bound preimages written by
  Torii's ``iso_bridge.audit_export_dir``. It verifies the local
  ``messages.index.json`` and ``*.notary.json`` preimages before publishing them
  to configured HTTPS endpoints, then writes bounded local receipts.

Prerequisites:
  Python 3.11+ and a populated ISO audit export directory from Torii. No third
  party Python packages are required.

  To check populated native payments, install the same-revision offline decoder
  with ``cargo install --locked --path crates/iroha_torii --features iso-native-payment-verifier --bin iroha-verify-iso-native-payment``
  and place it on PATH.

  Windows receipt publication uses the sibling release_artifact_windows,
  release_artifact_contract and workspace_source_keeper_windows helpers on local NTFS.

Safety:
  The script never mutates Torii state and never deletes files. Plain HTTP
  endpoints are rejected unless ``--allow-insecure-http`` is supplied for local
  tests. Bearer tokens are read from a runtime-only file and are never persisted
  into receipts.
"""

from __future__ import annotations

import argparse
import datetime as dt
import errno
import hashlib
import ipaddress
import json
import math
import os
import re
import secrets
import stat
import sys
import unicodedata
import urllib.error
import urllib.parse
import urllib.request
from dataclasses import dataclass
from pathlib import Path
from typing import Any

if __package__:
    from .iso_notary_payment import PAYMENT_KEYS, verify_payment_context, verify_payment_sources
else:
    try:
        from iso_notary_payment import PAYMENT_KEYS, verify_payment_context, verify_payment_sources
    except ModuleNotFoundError as error:
        if error.name != "iso_notary_payment":
            raise
        from scripts.iso_notary_payment import PAYMENT_KEYS, verify_payment_context, verify_payment_sources


ANCHOR_DIGEST_FIELD = "anchor_sha256"
ANCHOR_DIR = "anchors"
ANCHOR_VERSION = 1
PERSISTED_RECORD_DIGEST_FIELD = "record_sha256"
PERSISTED_RECORD_VERSION = 3
RECORDS_DIR = "messages"
MAX_BEARER_TOKEN_BYTES = 8192
MAX_HTTP_URL_CHARS = 2048
MAX_LOCAL_PATH_CHARS = 4096
MAX_CLEAN_STRING_CHARS = 4096
MAX_ENDPOINT_INPUTS = 64
MAX_JSON_LIST_ITEMS = 8192
MAX_JSON_OBJECT_MEMBERS = 8192
MAX_JSON_NESTING_DEPTH = 128
MAX_AUDIT_EXPORT_JSON_BYTES = 64 * 1024 * 1024
MAX_PERSISTED_RECORD_JSON_BYTES = 1024 * 1024
LOCAL_REBINDING_HOST_SUFFIXES = {"localtest.me", "lvh.me", "nip.io", "sslip.io", "vcap.me"}
RESERVED_PLACEHOLDER_HOST_SUFFIXES = {
    "example",
    "example.com",
    "example.invalid",
    "example.net",
    "example.org",
}
TEMPLATE_CANARY_ENDPOINT_HOSTS = {
    "operator-canary.bank",
}
CLI_CANONICAL_INT_RE = re.compile(r"(?:0|-?[1-9][0-9]*)")
JSON_CANONICAL_INT_RE = re.compile(r"(?:0|-?[1-9][0-9]*)")
CLI_CANONICAL_NUMBER_RE = re.compile(
    r"-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?(?:0|[1-9][0-9]*))?"
)
CLI_NONFINITE_NUMBER_TEXTS = {
    "inf",
    "+inf",
    "-inf",
    "infinity",
    "+infinity",
    "-infinity",
    "nan",
    "+nan",
    "-nan",
}


def _is_negative_zero_number_text(value: str) -> bool:
    if not value.startswith("-"):
        return False
    mantissa = re.split(r"[eE]", value[1:], maxsplit=1)[0]
    return all(ch in {"0", "."} for ch in mantissa)
REPOSITORY_XML_FIXTURE_PARTS = (
    "fixtures",
    "iso20022",
)
NAT64_WELL_KNOWN_PREFIX = ipaddress.ip_network("64:ff9b::/96")
IPV4_COMPATIBLE_IPV6_PREFIX = ipaddress.ip_network("::/96")
DEFAULT_RESPONSE_LIMIT_BYTES = 64 * 1024
MAX_RESPONSE_LIMIT_BYTES = 4 * 1024 * 1024
INDEX_DIGEST_FIELD = "index_sha256"
INDEX_FILE = "messages.index.json"
INDEX_VERSION = 4
LATEST_ANCHOR_FILE = "latest.notary.json"
RECEIPT_DIGEST_FIELD = "receipt_sha256"
RECEIPT_VERSION = 1
AUDIT_INDEX_KEYS = {
    "version",
    "record_count",
    "records",
    INDEX_DIGEST_FIELD,
}
PACS002_CODES = {"ACTC", "ACSP", "ACSC", "ACWC", "PDNG", "RJCT"}
ISO_RECORD_STATES = {"Pending", "Accepted", "Rejected"}
PERSISTED_RECORD_KEYS = {
    "version",
    "message_id",
    "state",
    "updated_at_ms",
    "transaction_hash",
    "detail",
    "ledger_tx_queued",
    "settled_at_ms",
    "hold_reason_code",
    "change_reason_codes",
    "rejection_reason_code",
    "context",
    "metadata",
    "parties",
    "replay_expires_at_ms",
    "status_history",
    PERSISTED_RECORD_DIGEST_FIELD,
}
PERSISTED_CONTEXT_TEXT_KEYS = {
    "ledger_id",
    "source_account_id",
    "source_account_address",
    "target_account_id",
    "target_account_address",
    "asset_definition_id",
    "asset_id",
    "settlement_amount",
    "settlement_currency",
    "settlement_date",
    "settlement_quantity",
    "settlement_movement_type",
    "settlement_payment_type",
    "security_instrument_id",
    "collateral_obligation_id",
    "collateral_original_amount",
    "collateral_original_currency",
    "collateral_original_instrument_id",
    "collateral_substitute_amount",
    "collateral_substitute_currency",
    "collateral_substitute_instrument_id",
    "collateral_effective_date",
    "collateral_substitution_type",
    "collateral_haircut",
    "collateral_reason_code",
    "plan_execution_order",
    "plan_atomicity",
}
PERSISTED_CONTEXT_KEYS = PERSISTED_CONTEXT_TEXT_KEYS | PAYMENT_KEYS
PERSISTED_METADATA_KEYS = {
    "profile_id",
    "message_type",
    "business_service",
    "business_message_id",
    "uetr",
    "payload_hash",
    "reference_snapshot_id",
    "embedded_signature_detected",
}
PERSISTED_PARTIES_KEYS = {
    "originator_participant_id",
    "counterparty_participant_id",
    "admitting_participant_id",
    "admitting_operator_key",
    "originator_financial_id",
    "counterparty_financial_id",
    "pinned_profile_id",
    "pinned_signature_policy",
    "pinned_profile_policy_sha256",
}
PERSISTED_SIGNATURE_POLICIES = {
    "record_only",
    "reject_unsupported",
    "require_verified",
}
PERSISTED_HISTORY_KEYS = {
    "status",
    "pacs002_code",
    "updated_at_ms",
    "detail",
    "reason_code",
}
AUDIT_INDEX_RECORD_KEYS = {
    "admitting_participant_id",
    "message_id",
    "filename",
    "record_sha256",
    "state",
    "pacs002_code",
    "updated_at_ms",
    "settled_at_ms",
    "transaction_hash",
    "profile_id",
    "message_type",
    "business_message_id",
    "uetr",
    "payload_hash",
    "reference_snapshot_id",
}
ANCHOR_KEYS = {
    "version",
    INDEX_DIGEST_FIELD,
    "record_count",
    "store_dir",
    "audit_index",
    ANCHOR_DIGEST_FIELD,
}
SECRET_PREVIEW_MARKERS = (
    "authorization",
    "bearer ",
    "private_key",
    "private-key",
    "private key",
    "private.key",
    "privatekey",
    "password",
    "passphrase",
    "api_key",
    "api-key",
    "api key",
    "api.key",
    "apikey",
    "access_key",
    "access-key",
    "access key",
    "access.key",
    "accesskey",
    "session_key",
    "session-key",
    "session key",
    "session.key",
    "sessionkey",
    "client_secret",
    "client-secret",
    "client secret",
    "client.secret",
    "clientsecret",
    "cookie",
    "secret",
    "token",
    "x-iroha-signature",
    "x_iroha_signature",
    "x iroha signature",
    "x.iroha.signature",
    "xirohasignature",
)
SECRET_VALUE_PATTERNS = [
    re.compile(r"\bauthorization\s*:", re.IGNORECASE),
    re.compile(r"\bbearer\s+[A-Za-z0-9._~+/=-]+", re.IGNORECASE),
    re.compile(
        r"\b(?:token|secret|private[\s_./\\-]*key|password|passphrase|api[\s_./\\-]*key|access[\s_./\\-]*key|session[\s_./\\-]*key|client[\s_./\\-]*secret|cookie|set[\s_./\\-]*cookie)\s*[:=]\s*\S+",
        re.IGNORECASE,
    ),
    re.compile(r"\bx[\s_./\\-]*iroha[\s_./\\-]*signature\s*:", re.IGNORECASE),
]
REDACTED_RESPONSE_PREVIEW = "[redacted: sensitive response body]"
URL_TRANSPORT_ERROR = "endpoint transport failed"


class _NoRedirectHandler(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *_args: object, **_kwargs: object) -> None:
        return None


def _secret_scan_values(raw: str) -> tuple[str, ...]:
    values = [raw]
    decoded = raw
    for _ in range(4):
        if "%" not in decoded:
            break
        next_decoded = urllib.parse.unquote(decoded)
        if next_decoded == decoded:
            break
        values.append(next_decoded)
        decoded = next_decoded
    return tuple(values)


def _contains_secret_material(value: str) -> bool:
    return any(
        pattern.search(candidate)
        for raw_candidate in _secret_scan_values(value)
        for candidate in _secret_value_forms(raw_candidate)
        for pattern in SECRET_VALUE_PATTERNS
    )


def _secret_value_forms(value: str) -> tuple[str, ...]:
    return _secret_base_forms(value)


def _secret_base_forms(value: str) -> tuple[str, ...]:
    folded = value.casefold()
    forms: list[str] = []
    for candidate in (
        folded,
        unicodedata.normalize("NFKC", folded).casefold(),
        unicodedata.normalize("NFKD", folded).casefold(),
    ):
        without_obfuscation = "".join(
            ch for ch in candidate if not _is_secret_obfuscation_char(ch)
        )
        obfuscation_spaced = "".join(
            " " if _is_secret_obfuscation_char(ch) else ch for ch in candidate
        )
        forms.extend((candidate, without_obfuscation, obfuscation_spaced))
    return tuple(dict.fromkeys(forms))


def _is_secret_obfuscation_char(ch: str) -> bool:
    category = unicodedata.category(ch)
    return category == "Cf" or category.startswith("M")


def _secret_identifier_forms(value: str) -> tuple[str, ...]:
    forms: list[str] = []
    for candidate in _secret_base_forms(value):
        forms.extend(
            (
                candidate,
                re.sub(r"[\s_./\\-]+", " ", candidate).strip(),
                re.sub(r"[\s_./\\-]+", "", candidate),
            )
        )
    return tuple(dict.fromkeys(forms))


def _contains_secret_marker(value: str, markers: tuple[str, ...]) -> bool:
    candidate_forms = _secret_identifier_forms(value)
    return any(
        marker_form in candidate_form
        for marker in markers
        for marker_form in _secret_identifier_forms(marker)
        for candidate_form in candidate_forms
    )


def _contains_secret_identifier_material(value: str) -> bool:
    strong_markers = (
        "private_key",
        "private-key",
        "private key",
        "private.key",
        "privatekey",
        "password",
        "passphrase",
        "api_key",
        "api-key",
        "api key",
        "api.key",
        "apikey",
        "access_key",
        "access-key",
        "access key",
        "access.key",
        "accesskey",
        "session_key",
        "session-key",
        "session key",
        "session.key",
        "sessionkey",
        "client_secret",
        "client-secret",
        "client secret",
        "client.secret",
        "clientsecret",
        "set-cookie",
        "set cookie",
        "set.cookie",
        "setcookie",
        "x-iroha-signature",
        "x_iroha_signature",
        "x iroha signature",
        "x.iroha.signature",
        "xirohasignature",
    )
    paired_markers = ("authorization", "bearer", "token", "cookie")
    return any(
        _contains_secret_marker(candidate, strong_markers)
        or (
            _contains_secret_marker(candidate, ("secret",))
            and _contains_secret_marker(candidate, paired_markers)
        )
        for candidate in _secret_scan_values(value)
    )


NO_REDIRECT_OPENER = urllib.request.build_opener(_NoRedirectHandler)


class AdapterError(RuntimeError):
    """Raised when an audit preimage or publication response is invalid."""


def _plain_text(value: str, label: str) -> str:
    try:
        return str.__str__(value)
    except Exception:
        raise AdapterError(f"{label} must be valid text") from None


def _normalise_cli_argv(argv: list[str] | None) -> list[str]:
    if argv is None:
        raw_sys_argv = sys.argv
        if type(raw_sys_argv) is not list:
            raise AdapterError("sys.argv must be a plain argument list")
        raw_args = raw_sys_argv[1:]
    else:
        raw_args = argv
    if type(raw_args) is not list:
        raise AdapterError("argv must be a plain argument list")
    normalised: list[str] = []
    for index, value in enumerate(raw_args):
        if not isinstance(value, str):
            raise AdapterError(f"argv[{index}] must be a string")
        normalised.append(_plain_text(value, f"argv[{index}]"))
    return normalised


def _require_plain_namespace(args: argparse.Namespace) -> argparse.Namespace:
    if type(args) is not argparse.Namespace:
        raise AdapterError("args must be an argparse.Namespace")
    return args


def _require_positive_cli_int(value: int, label: str) -> int:
    if type(value) is not int or value <= 0:
        raise AdapterError(f"{label} must be a positive integer")
    return value


def _require_response_limit_bytes(value: int) -> int:
    parsed = _require_positive_cli_int(value, "--response-limit-bytes")
    if parsed > MAX_RESPONSE_LIMIT_BYTES:
        raise AdapterError(
            "--response-limit-bytes must be no more than "
            f"{MAX_RESPONSE_LIMIT_BYTES}"
        )
    return parsed


def _require_positive_finite_cli_number(value: float, label: str) -> float:
    if type(value) not in (int, float):
        raise AdapterError(f"{label} must be a positive finite number")
    parsed = float(value)
    if not math.isfinite(parsed) or parsed <= 0:
        raise AdapterError(f"{label} must be a positive finite number")
    return parsed


def _required_cli_bool(value: Any, label: str) -> bool:
    if not isinstance(value, bool):
        raise AdapterError(f"{label} must be a boolean")
    return value


def _optional_cli_path(value: Any, label: str) -> Path | None:
    if value is None:
        return None
    if isinstance(value, bytes):
        raise AdapterError(f"{label} must be a path")
    if isinstance(value, str):
        value = _plain_text(value, label)
        _reject_raw_output_path_smuggling(value, label)
        return Path(value)
    if type(value) is type(Path()):
        return Path(value)
    raise AdapterError(f"{label} must be a path")


def _require_policy_booleans(args: argparse.Namespace) -> None:
    for attr, label in (
        ("dry_run", "--dry-run"),
        ("all", "--all"),
        ("allow_insecure_http", "--allow-insecure-http"),
        ("allow_missing_record_sources", "--allow-missing-record-sources"),
    ):
        setattr(args, attr, _required_cli_bool(getattr(args, attr, None), label))


def _required_cli_string_sequence(value: Any, label: str) -> list[str]:
    if value is None:
        return []
    if isinstance(value, (str, bytes)) or type(value) not in (list, tuple):
        raise AdapterError(f"{label} must be a repeatable string list")
    if len(value) > MAX_ENDPOINT_INPUTS:
        raise AdapterError(f"{label} accepts at most {MAX_ENDPOINT_INPUTS} values")
    values: list[str] = []
    for offset, entry in enumerate(value):
        if not isinstance(entry, str):
            raise AdapterError(f"{label}[{offset}] must be a string")
        entry = _plain_text(entry, f"{label}[{offset}]")
        values.append(entry)
    return values


@dataclass(frozen=True)
class VerifiedAnchor:
    """Verified anchor bytes and selected metadata ready for publication."""

    path: Path
    payload: dict[str, Any]
    raw: bytes
    index_sha256: str
    anchor_sha256: str
    record_count: int
    missing_record_sources: bool


@dataclass(frozen=True)
class PublishResult:
    """Publication outcome for one endpoint."""

    endpoint: str
    status_code: int | None
    ok: bool
    response_body_sha256: str | None
    response_body_preview: str | None
    error: str | None = None


def _read_regular_file(
    path: Path,
    *,
    max_bytes: int | None = None,
    limit_label: str = "input",
    path_label: str | None = None,
) -> bytes:
    if max_bytes is not None and (
        type(max_bytes) is not int or max_bytes <= 0
    ):
        raise AdapterError("max file bytes must be a positive integer")
    display_path = path_label if path_label is not None else str(path)
    try:
        _reject_symlinked_existing_ancestors(path.parent)
    except AdapterError as error:
        if path_label is not None:
            raise AdapterError(f"{display_path} ancestor must not be a symlink") from error
        raise
    try:
        metadata = path.lstat()
    except FileNotFoundError as error:
        raise AdapterError(f"{display_path} does not exist") from error
    except OSError as error:
        detail = _safe_os_error_detail(error)
        raise AdapterError(f"cannot inspect {display_path}: {detail}") from error
    except (RuntimeError, TypeError, ValueError):
        raise AdapterError(f"cannot inspect {display_path}: I/O error") from None
    if stat.S_ISLNK(metadata.st_mode):
        raise AdapterError(f"{display_path} must not be a symlink")
    if not stat.S_ISREG(metadata.st_mode):
        raise AdapterError(f"{display_path} must be a regular file")
    if max_bytes is not None and metadata.st_size > max_bytes:
        raise AdapterError(f"{display_path} exceeds {max_bytes} byte {limit_label} limit")
    flags = os.O_RDONLY | getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
    fd = -1
    try:
        fd = os.open(path, flags)
        fd_metadata = os.fstat(fd)
        if not stat.S_ISREG(fd_metadata.st_mode):
            raise AdapterError(f"{display_path} must be a regular file")
        if max_bytes is not None and fd_metadata.st_size > max_bytes:
            raise AdapterError(f"{display_path} exceeds {max_bytes} byte {limit_label} limit")
        with os.fdopen(fd, "rb") as handle:
            fd = -1
            limit = max_bytes + 1 if max_bytes is not None else -1
            raw = handle.read(limit)
        if max_bytes is not None and len(raw) > max_bytes:
            raise AdapterError(f"{display_path} exceeds {max_bytes} byte {limit_label} limit")
        return raw
    except FileNotFoundError as error:
        raise AdapterError(f"{display_path} does not exist") from error
    except OSError as error:
        if error.errno == errno.ELOOP:
            raise AdapterError(f"{display_path} must not be a symlink") from error
        detail = _safe_os_error_detail(error)
        raise AdapterError(f"cannot open {display_path} for reading: {detail}") from error
    except (RuntimeError, TypeError, ValueError):
        raise AdapterError(
            f"cannot open {display_path} for reading: I/O error"
        ) from None
    finally:
        if fd >= 0:
            try:
                os.close(fd)
            except (OSError, RuntimeError, TypeError, ValueError):
                pass


def _ensure_input_directory(
    path: Path,
    label: str,
    *,
    display_path: bool = True,
) -> None:
    display = f"{label} {path}" if display_path else label
    _reject_symlinked_existing_ancestors(path.parent, display_label=display)
    try:
        metadata = path.lstat()
    except FileNotFoundError as error:
        raise AdapterError(f"{display} does not exist") from error
    except OSError as error:
        detail = _safe_os_error_detail(error)
        raise AdapterError(f"cannot inspect {display}: {detail}") from error
    except (RuntimeError, TypeError, ValueError):
        raise AdapterError(f"cannot inspect {display}: I/O error") from None
    if stat.S_ISLNK(metadata.st_mode):
        raise AdapterError(f"{display} must not be a symlink")
    if not stat.S_ISDIR(metadata.st_mode):
        raise AdapterError(f"{display} must be a directory")


def _reject_symlinked_existing_ancestors(
    path: Path, *, display_label: str | None = None
) -> None:
    current = Path(path.anchor) if path.is_absolute() else Path(".")
    parts = path.parts[1:] if path.is_absolute() else path.parts
    for part in parts:
        current = current / part
        try:
            mode = current.lstat().st_mode
        except FileNotFoundError:
            return
        except NotADirectoryError:
            raise
        except OSError as error:
            detail = _safe_os_error_detail(error)
            label = display_label if display_label is not None else str(current)
            raise AdapterError(
                f"cannot inspect {label} ancestors: {detail}"
            ) from error
        except (RuntimeError, TypeError, ValueError):
            label = display_label if display_label is not None else str(current)
            raise AdapterError(
                f"cannot inspect {label} ancestors: I/O error"
            ) from None
        if stat.S_ISLNK(mode):
            if path.is_absolute() and current.parent == Path(path.anchor):
                continue
            label = display_label if display_label is not None else str(current)
            raise AdapterError(f"{label} must not be a symlink")


def _reject_percent_encoded_path_smuggling(raw: str, label: str) -> None:
    index = 0
    while True:
        index = raw.find("%", index)
        if index == -1:
            return
        token = raw[index + 1 : index + 3]
        if len(token) != 2 or any(ch not in "0123456789abcdefABCDEF" for ch in token):
            raise AdapterError(f"{label} must not contain malformed percent escapes")
        byte = int(token, 16)
        if byte <= 0x20 or byte == 0x7F:
            raise AdapterError(
                f"{label} must not contain percent-encoded control or space characters"
            )
        if byte in {0x2E, 0x2F, 0x5C}:
            raise AdapterError(
                f"{label} must not contain encoded dot or separator characters"
            )
        if byte == 0x3B:
            raise AdapterError(f"{label} must not contain encoded semicolon parameters")
        if byte in {0x23, 0x3A, 0x3F, 0x40, 0x5B, 0x5D}:
            raise AdapterError(
                f"{label} must not contain encoded URL delimiter characters"
            )
        if byte == 0x25:
            raise AdapterError(f"{label} must not contain encoded percent characters")
        index += 3


def _reject_output_path_smuggling(
    path: Path, label: str, *, resolved_output: bool = False
) -> None:
    raw = path.as_posix()
    # The CLI has already checked the original spelling before Path construction.
    # The writer subsequently anchors its checked relative path under the local cwd.
    if (
        resolved_output
        and os.name == "nt"
        and re.fullmatch(r"[A-Za-z]:", path.drive)
        and path.is_absolute()
        and path.is_relative_to(Path.cwd())
    ):
        raw = raw.removeprefix(path.drive)
    if not raw or not path.name:
        raise AdapterError(f"{label} must be a non-empty path")
    if len(raw) > MAX_LOCAL_PATH_CHARS:
        raise AdapterError(f"{label} must be no longer than {MAX_LOCAL_PATH_CHARS} characters")
    if _contains_control_character(raw):
        raise AdapterError(f"{label} must not contain control characters")
    if raw != raw.strip():
        raise AdapterError(f"{label} must not have surrounding whitespace")
    if any(ch.isspace() for ch in raw):
        raise AdapterError(f"{label} must not contain whitespace")
    if raw.startswith("-"):
        raise AdapterError(f"{label} must not start with a dash")
    if "\\" in raw:
        raise AdapterError(f"{label} must use forward slashes")
    if ";" in raw:
        raise AdapterError(f"{label} must not contain semicolon path parameters")
    if ":" in raw:
        raise AdapterError(f"{label} must not contain URI or drive prefixes")
    if _contains_secret_material(raw) or _contains_secret_identifier_material(raw):
        raise AdapterError(f"{label} must not contain secret-looking material")
    _reject_percent_encoded_path_smuggling(raw, label)
    parts = path.parts[1:] if path.is_absolute() else path.parts
    if any(part.startswith("-") for part in parts if part):
        raise AdapterError(f"{label} must not contain leading-dash path segments")
    if any(part in {".", ".."} for part in parts):
        raise AdapterError(f"{label} must not contain dot or parent segments")


def _reject_raw_output_path_smuggling(raw: str, label: str) -> None:
    if not raw:
        raise AdapterError(f"{label} must be a non-empty path")
    if len(raw) > MAX_LOCAL_PATH_CHARS:
        raise AdapterError(f"{label} must be no longer than {MAX_LOCAL_PATH_CHARS} characters")
    if _contains_control_character(raw):
        raise AdapterError(f"{label} must not contain control characters")
    if raw != raw.strip():
        raise AdapterError(f"{label} must not have surrounding whitespace")
    if any(ch.isspace() for ch in raw):
        raise AdapterError(f"{label} must not contain whitespace")
    if raw.startswith("-"):
        raise AdapterError(f"{label} must not start with a dash")
    if "\\" in raw:
        raise AdapterError(f"{label} must use forward slashes")
    if ";" in raw:
        raise AdapterError(f"{label} must not contain semicolon path parameters")
    if ":" in raw:
        raise AdapterError(f"{label} must not contain URI or drive prefixes")
    if _contains_secret_material(raw) or _contains_secret_identifier_material(raw):
        raise AdapterError(f"{label} must not contain secret-looking material")
    _reject_percent_encoded_path_smuggling(raw, label)
    parts = raw.split("/")
    checked_parts = parts[1:] if raw.startswith("/") else parts
    if any(part == "" for part in checked_parts):
        raise AdapterError(f"{label} must not contain empty path segments")
    if any(part.startswith("-") for part in checked_parts):
        raise AdapterError(f"{label} must not contain leading-dash path segments")
    if any(part in {".", ".."} for part in checked_parts):
        raise AdapterError(f"{label} must not contain dot or parent segments")


def _preflight_raw_cli_secrets(argv: list[str] | None, value_flags: set[str]) -> None:
    raw_args = _normalise_cli_argv(argv)
    index = 0
    while index < len(raw_args):
        arg = raw_args[index]
        if arg == "--":
            raise AdapterError("argument terminator is not supported")
        if arg in value_flags:
            index += 2
            continue
        if any(arg.startswith(f"{flag}=") for flag in value_flags):
            index += 1
            continue
        if _contains_control_character(arg):
            raise AdapterError("CLI argument must not contain control characters")
        if any(ord(ch) > 0x7E for ch in arg):
            raise AdapterError("CLI argument must use printable ASCII")
        if _contains_secret_material(arg) or _contains_secret_identifier_material(arg):
            raise AdapterError("CLI argument must not contain secret-looking material")
        index += 1


def _preflight_boolean_cli_flags(argv: list[str] | None, flags: set[str]) -> None:
    raw_args = _normalise_cli_argv(argv)
    index = 0
    while index < len(raw_args):
        arg = raw_args[index]
        if arg == "--":
            raise AdapterError("argument terminator is not supported")
        flag, separator, _value = arg.partition("=")
        if separator and flag in flags:
            raise AdapterError(f"{flag} does not take a value")
        if (
            arg in flags
            and index + 1 < len(raw_args)
            and not raw_args[index + 1].startswith("--")
        ):
            raise AdapterError(f"{arg} does not take a value")
        index += 1


def _preflight_output_cli_paths(argv: list[str] | None, flags: set[str]) -> None:
    raw_args = _normalise_cli_argv(argv)
    index = 0
    while index < len(raw_args):
        arg = raw_args[index]
        if arg == "--":
            raise AdapterError("argument terminator is not supported")
        matched = False
        for flag in flags:
            if arg == flag:
                if index + 1 >= len(raw_args):
                    raise AdapterError(f"{flag} requires a path value")
                value = raw_args[index + 1]
                if not value or value.startswith("--"):
                    raise AdapterError(f"{flag} requires a path value")
                _reject_raw_output_path_smuggling(value, flag)
                index += 2
                matched = True
                break
            prefix = f"{flag}="
            if arg.startswith(prefix):
                value = arg[len(prefix) :]
                if not value or value.startswith("--"):
                    raise AdapterError(f"{flag} requires a path value")
                _reject_raw_output_path_smuggling(value, flag)
                index += 1
                matched = True
                break
        if not matched:
            index += 1


def _preflight_required_cli_values(
    argv: list[str] | None,
    flags: set[str],
    value_name: str,
) -> None:
    raw_args = _normalise_cli_argv(argv)
    index = 0
    while index < len(raw_args):
        arg = raw_args[index]
        if arg == "--":
            raise AdapterError("argument terminator is not supported")
        matched = False
        for flag in flags:
            if arg == flag:
                if index + 1 >= len(raw_args):
                    raise AdapterError(f"{flag} requires a {value_name} value")
                value = raw_args[index + 1]
                if not value or value.startswith("-"):
                    raise AdapterError(f"{flag} requires a {value_name} value")
                if value_name == "URL":
                    _reject_raw_url_cli_value(value, flag)
                index += 2
                matched = True
                break
            prefix = f"{flag}="
            if arg.startswith(prefix):
                value = arg[len(prefix) :]
                if not value or value.startswith("-"):
                    raise AdapterError(f"{flag} requires a {value_name} value")
                if value_name == "URL":
                    _reject_raw_url_cli_value(value, flag)
                index += 1
                matched = True
                break
        if not matched:
            index += 1


def _reject_raw_url_cli_value(raw: str, flag: str) -> None:
    if _contains_control_character(raw):
        raise AdapterError(f"{flag} URL must not contain control characters")
    if raw != raw.strip():
        raise AdapterError(f"{flag} URL must not have surrounding whitespace")
    if any(ord(ch) > 0x7E for ch in raw):
        raise AdapterError(f"{flag} URL must use printable ASCII")
    if not raw.lower().startswith(("http://", "https://")) and (
        _contains_secret_material(raw) or _contains_secret_identifier_material(raw)
    ):
        raise AdapterError(f"{flag} URL must not contain secret-looking material")


def _reject_raw_numeric_cli_value(raw: str, flag: str, *, integer: bool) -> None:
    if raw != raw.strip() or _contains_control_character(raw):
        raise AdapterError(f"{flag} must be a numeric value")
    if any(ord(ch) > 0x7E for ch in raw):
        raise AdapterError(f"{flag} must use printable ASCII")
    if integer:
        canonical = CLI_CANONICAL_INT_RE.fullmatch(raw) is not None
    else:
        canonical = (
            raw.lower() in CLI_NONFINITE_NUMBER_TEXTS
            or CLI_CANONICAL_NUMBER_RE.fullmatch(raw) is not None
        )
    if not canonical or _is_negative_zero_number_text(raw):
        raise AdapterError(f"{flag} must be a numeric value")
    try:
        parsed = int(raw, 10) if integer else float(raw)
    except ValueError as error:
        raise AdapterError(f"{flag} must be a numeric value") from error
    if (
        not integer
        and raw.lower() not in CLI_NONFINITE_NUMBER_TEXTS
        and not math.isfinite(parsed)
    ):
        raise AdapterError(f"{flag} must be a numeric value")


def _preflight_numeric_cli_values(
    argv: list[str] | None,
    *,
    integer_flags: set[str],
    number_flags: set[str],
) -> None:
    raw_args = _normalise_cli_argv(argv)
    flags = integer_flags | number_flags
    index = 0
    while index < len(raw_args):
        arg = raw_args[index]
        if arg == "--":
            raise AdapterError("argument terminator is not supported")
        matched = False
        for flag in flags:
            if arg == flag:
                if index + 1 >= len(raw_args):
                    raise AdapterError(f"{flag} requires a numeric value")
                value = raw_args[index + 1]
                if not value or value.startswith("--"):
                    raise AdapterError(f"{flag} requires a numeric value")
                _reject_raw_numeric_cli_value(value, flag, integer=flag in integer_flags)
                index += 2
                matched = True
                break
            prefix = f"{flag}="
            if arg.startswith(prefix):
                value = arg[len(prefix) :]
                if not value or value.startswith("--"):
                    raise AdapterError(f"{flag} requires a numeric value")
                _reject_raw_numeric_cli_value(value, flag, integer=flag in integer_flags)
                index += 1
                matched = True
                break
        if not matched:
            index += 1


def _ensure_output_directory(
    path: Path,
    label: str,
    *,
    create: bool = True,
    check_leaf: bool = True,
) -> None:
    _reject_output_path_smuggling(path, label, resolved_output=True)
    if _path_is_repository_iso_fixture(path.as_posix()):
        raise AdapterError(
            f"{label} must not point to checked-in ISO fixture artifacts"
        )
    try:
        _reject_symlinked_existing_ancestors(path, display_label=label)
    except NotADirectoryError as error:
        raise AdapterError(f"{label} must be a directory") from error
    try:
        directory_exists = path.exists() or path.is_symlink()
    except OSError as error:
        detail = _safe_os_error_detail(error)
        raise AdapterError(f"cannot inspect {label}: {detail}") from error
    except (RuntimeError, TypeError, ValueError):
        raise AdapterError(f"cannot inspect {label}: I/O error") from None
    if directory_exists:
        try:
            mode = path.lstat().st_mode
        except OSError as error:
            detail = _safe_os_error_detail(error)
            raise AdapterError(f"cannot inspect {label}: {detail}") from error
        except (RuntimeError, TypeError, ValueError):
            raise AdapterError(f"cannot inspect {label}: I/O error") from None
        if stat.S_ISLNK(mode):
            raise AdapterError(f"{label} must not be a symlink")
        if not stat.S_ISDIR(mode):
            if not check_leaf:
                return
            raise AdapterError(f"{label} must be a directory")
        return
    if not create:
        return
    try:
        path.mkdir(parents=True, exist_ok=True)
    except FileExistsError as error:
        raise AdapterError(f"{label} must be a directory") from error
    except OSError as error:
        detail = _safe_os_error_detail(error)
        raise AdapterError(f"cannot create {label}: {detail}") from error
    except (RuntimeError, TypeError, ValueError):
        raise AdapterError(f"cannot create {label}: I/O error") from None
    try:
        mode = path.lstat().st_mode
    except OSError as error:
        detail = _safe_os_error_detail(error)
        raise AdapterError(f"cannot inspect {label}: {detail}") from error
    except (RuntimeError, TypeError, ValueError):
        raise AdapterError(f"cannot inspect {label}: I/O error") from None
    if stat.S_ISLNK(mode):
        raise AdapterError(f"{label} must not be a symlink")
    if not stat.S_ISDIR(mode):
        raise AdapterError(f"{label} must be a directory")


def _ensure_output_file_target(path: Path, *, display_label: str | None = None) -> None:
    label = display_label if display_label is not None else str(path)
    try:
        target_exists = path.exists() or path.is_symlink()
    except OSError as error:
        detail = _safe_os_error_detail(error)
        raise AdapterError(f"cannot inspect {label} leaf: {detail}") from error
    except (RuntimeError, TypeError, ValueError):
        raise AdapterError(f"cannot inspect {label} leaf: I/O error") from None
    if target_exists:
        try:
            metadata = path.lstat()
        except OSError as error:
            detail = _safe_os_error_detail(error)
            raise AdapterError(f"cannot inspect {label} leaf: {detail}") from error
        except (RuntimeError, TypeError, ValueError):
            raise AdapterError(f"cannot inspect {label} leaf: I/O error") from None
        if stat.S_ISLNK(metadata.st_mode) or (
            os.name == "nt" and metadata.st_file_attributes & stat.FILE_ATTRIBUTE_REPARSE_POINT
        ):
            raise AdapterError(f"{label} must not be a symlink")
        if not stat.S_ISREG(metadata.st_mode):
            raise AdapterError(f"{label} must be a regular file")
        if metadata.st_nlink > 1:
            raise AdapterError(f"{label} must not be hard-linked")


def _write_windows_receipt(path: Path, text: str, label: str) -> None:
    """Publish the retained private creator under pinned, local NTFS ancestors."""
    import ctypes
    import msvcrt

    if __package__:
        from . import release_artifact_windows as windows
    elif __name__ == "__main__":
        import release_artifact_windows as windows
    else:
        from scripts import release_artifact_windows as windows

    path = windows._local(path)
    user = windows._current_user()
    data = text.encode("utf-8")
    with windows._parents(path.parent, root=path.parent, publication=True) as parent:
        stage = path.with_name(f".iso-{secrets.token_hex(16)}.tmp")
        fd = windows._new_output(stage, user, 0o600)
        handle = msvcrt.get_osfhandle(fd)
        published = False
        try:
            before = windows.native._snapshot(handle)
            windows._check_access(before, user, private=True)
            if before[6] != 1 or before[7] or before[8] or not any(before[0][1]):
                raise AdapterError(f"{label} requires a private regular file")
            with os.fdopen(fd, "wb", closefd=False) as stream:
                stream.write(data)
                stream.flush()
                os.fsync(fd)
            parent.revalidate()
            _ensure_output_file_target(path, display_label=label)
            if path.exists():
                # FileRenameInfo replaces an existing receipt by the original handle.
                name = str(path).encode("utf-16-le")
                info = ctypes.create_string_buffer(ctypes.sizeof(windows._RenameInfo) + len(name))
                rename = windows._RenameInfo.from_buffer(info)
                rename.replace = True
                rename.length = len(name)
                ctypes.memmove(
                    ctypes.addressof(info) + windows._RenameInfo.name.offset, name, len(name)
                )
                if not windows._set_info(handle, 3, info, ctypes.sizeof(info)):
                    raise windows.native._error()
            else:
                windows._publish_original(handle, path)
            published = True
            windows._sync_parent(parent)
            after = windows.native._snapshot(handle)
            with windows._metadata(path, 0) as named:
                if (
                    windows.native._snapshot(named) != after
                    or after[0] != before[0]
                    or after[5] != len(data)
                    or after[6] != 1
                    or after[7]
                    or after[8]
                    or after[9] != before[9]
                ):
                    raise AdapterError(f"{label} identity or security changed")
        finally:
            try:
                if not published:
                    windows._discard(handle)
            finally:
                os.close(fd)


def _write_text_output(path: Path, text: str, *, display_label: str | None = None) -> None:
    label = display_label if display_label is not None else "output path"
    _reject_output_path_smuggling(path, label, resolved_output=True)
    if _path_is_repository_iso_fixture(path.as_posix()):
        raise AdapterError(
            f"{label} must not point to checked-in ISO fixture artifacts"
        )
    _reject_symlinked_existing_ancestors(path.parent, display_label=label)
    try:
        path.parent.mkdir(parents=True, exist_ok=True)
    except FileExistsError as error:
        raise AdapterError(f"{label} must be a directory") from error
    except OSError as error:
        detail = _safe_os_error_detail(error)
        raise AdapterError(f"cannot create {label} parent: {detail}") from error
    except (RuntimeError, TypeError, ValueError):
        raise AdapterError(f"cannot create {label} parent: I/O error") from None
    try:
        parent_mode = path.parent.lstat().st_mode
    except OSError as error:
        detail = _safe_os_error_detail(error)
        raise AdapterError(f"cannot inspect {label} parent: {detail}") from error
    except (RuntimeError, TypeError, ValueError):
        raise AdapterError(f"cannot inspect {label} parent: I/O error") from None
    if stat.S_ISLNK(parent_mode):
        raise AdapterError(f"{label} must not be a symlink")
    if not stat.S_ISDIR(parent_mode):
        raise AdapterError(f"{label} must be a directory")
    _ensure_output_file_target(path, display_label=label)
    if os.name == "nt":
        try:
            _write_windows_receipt(path, text, label)
        except AdapterError:
            raise
        except OSError as error:
            detail = _safe_os_error_detail(error)
            raise AdapterError(f"cannot publish {label}: {detail}") from error
        except (ImportError, RuntimeError, TypeError, ValueError):
            raise AdapterError(f"cannot publish {label}: native output unavailable") from None
        return
    parent_flags = os.O_RDONLY | getattr(os, "O_DIRECTORY", 0) | getattr(os, "O_CLOEXEC", 0)
    nofollow = getattr(os, "O_NOFOLLOW", 0)
    try:
        parent_fd = os.open(path.parent, parent_flags | nofollow)
    except OSError as error:
        if error.errno == errno.ELOOP:
            raise AdapterError(f"{label} must not be a symlink") from error
        raise AdapterError(f"{label} must be a directory") from error

    fd = -1
    leaf_digest = hashlib.sha256(path.name.encode("utf-8", "surrogatepass")).hexdigest()
    tmp_name = f".iso-{leaf_digest[:16]}.{os.getpid()}.{secrets.token_hex(8)}.tmp"
    tmp_created = False
    try:
        flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_CLOEXEC", 0)
        try:
            fd = os.open(tmp_name, flags | nofollow, 0o600, dir_fd=parent_fd)
            tmp_created = True
        except OSError as error:
            if error.errno == errno.ELOOP:
                raise AdapterError(f"{label} temp file must not be a symlink") from error
            detail = _safe_os_error_detail(error)
            raise AdapterError(
                f"cannot open temporary output for {label}: {detail}"
            ) from error
        opened = os.fstat(fd)
        if not stat.S_ISREG(opened.st_mode):
            raise AdapterError(f"{label} temp file must be a regular file")
        if opened.st_nlink > 1:
            raise AdapterError(f"{label} temp file must not be hard-linked")
        try:
            with os.fdopen(fd, "w", encoding="utf-8") as handle:
                fd = -1
                handle.write(text)
                handle.flush()
                os.fsync(handle.fileno())
        except OSError as error:
            detail = _safe_os_error_detail(error)
            raise AdapterError(
                f"cannot write temporary output for {label}: {detail}"
            ) from error
        except (RuntimeError, TypeError, ValueError):
            raise AdapterError(
                f"cannot write temporary output for {label}: I/O error"
            ) from None
        try:
            os.replace(tmp_name, path.name, src_dir_fd=parent_fd, dst_dir_fd=parent_fd)
        except OSError as error:
            detail = _safe_os_error_detail(error)
            raise AdapterError(f"cannot replace {label}: {detail}") from error
        except (RuntimeError, TypeError, ValueError):
            raise AdapterError(f"cannot replace {label}: I/O error") from None
        tmp_created = False
        try:
            os.fsync(parent_fd)
        except (OSError, RuntimeError, TypeError, ValueError):
            pass
    finally:
        if fd >= 0:
            try:
                os.close(fd)
            except (OSError, RuntimeError, TypeError, ValueError):
                pass
        if tmp_created:
            try:
                os.unlink(tmp_name, dir_fd=parent_fd)
            except (OSError, RuntimeError, TypeError, ValueError):
                pass
        try:
            os.close(parent_fd)
        except (OSError, RuntimeError, TypeError, ValueError):
            pass


def _absolute_path_without_resolving_leaf(path: Path) -> Path:
    return path if path.is_absolute() else Path.cwd() / path


def _same_existing_path(left: Path, right: Path) -> bool:
    try:
        left_stat = left.stat()
        right_stat = right.stat()
    except FileNotFoundError:
        return False
    except (OSError, RuntimeError, TypeError, ValueError):
        return False
    return os.path.samestat(left_stat, right_stat)


def _path_resolve(path: Path, label: str) -> Path:
    try:
        return path.resolve()
    except OSError as error:
        detail = _safe_os_error_detail(error)
        raise AdapterError(f"cannot resolve {label}: {detail}") from error
    except (RuntimeError, TypeError, ValueError):
        raise AdapterError(f"cannot resolve {label}: I/O error") from None


def _reject_receipt_dir_input_alias(
    receipt_dir: Path,
    input_dir: Path,
    input_label: str,
) -> None:
    if str(receipt_dir) == str(input_dir) or _same_existing_path(receipt_dir, input_dir):
        raise AdapterError(f"receipt_dir must not reuse {input_label} path")


def _reject_receipt_dir_source_overlap(
    receipt_dir: Path,
    source_path: Path,
    source_label: str,
) -> None:
    receipt_root = _path_resolve(receipt_dir, "receipt_dir")
    source_root = _path_resolve(source_path, source_label)
    if (
        receipt_root == source_root
        or source_root in receipt_root.parents
        or receipt_root in source_root.parents
    ):
        raise AdapterError(f"receipt_dir must not overlap {source_label}")


def _reject_path_overlap(
    left: Path,
    left_label: str,
    right: Path,
    right_label: str,
) -> None:
    left_root = _path_resolve(left, left_label)
    right_root = _path_resolve(right, right_label)
    if (
        left_root == right_root
        or right_root in left_root.parents
        or left_root in right_root.parents
    ):
        raise AdapterError(f"{left_label} must not overlap {right_label} path")


def _reject_receipt_dir_notary_source_overlap(
    receipt_dir: Path,
    export_dir: Path,
) -> None:
    for source_label, source_path in (
        ("export_dir.latest_anchor", export_dir / LATEST_ANCHOR_FILE),
        ("export_dir.anchors", export_dir / ANCHOR_DIR),
        ("export_dir.index", export_dir / INDEX_FILE),
    ):
        _reject_receipt_dir_source_overlap(receipt_dir, source_path, source_label)


def _load_json(
    path: Path,
    *,
    max_bytes: int | None = None,
    display_label: str | None = None,
) -> Any:
    if max_bytes is None:
        max_bytes = MAX_AUDIT_EXPORT_JSON_BYTES
    label = display_label if display_label is not None else str(path)
    raw = _read_regular_file(
        path,
        max_bytes=max_bytes,
        limit_label="JSON",
        path_label=display_label,
    )
    try:
        value = json.loads(
            raw.decode("utf-8"),
            object_pairs_hook=_reject_duplicate_json_keys,
            parse_int=_parse_canonical_json_int,
            parse_float=_parse_canonical_json_float,
            parse_constant=_reject_json_constant,
        )
    except UnicodeDecodeError as error:
        raise AdapterError(f"{label} is not UTF-8 JSON") from error
    except json.JSONDecodeError as error:
        raise AdapterError(f"{label} is not valid JSON") from error
    except RecursionError as error:
        raise AdapterError(
            f"JSON nesting depth must be at most {MAX_JSON_NESTING_DEPTH} levels"
        ) from error
    _reject_json_surrogates(value)
    return value


def _reject_duplicate_json_keys(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
    if len(pairs) > MAX_JSON_OBJECT_MEMBERS:
        raise AdapterError(
            f"JSON object must contain at most {MAX_JSON_OBJECT_MEMBERS} members"
        )
    seen: set[str] = set()
    result: dict[str, Any] = {}
    for key, value in pairs:
        if key in seen:
            raise AdapterError("JSON object contains duplicate key")
        seen.add(key)
        result[key] = value
    return result


def _reject_json_constant(value: str) -> None:
    raise AdapterError("JSON contains non-finite numeric constant")


def _parse_canonical_json_int(value: str) -> int:
    if JSON_CANONICAL_INT_RE.fullmatch(value) is None:
        raise AdapterError("JSON contains non-canonical numeric value")
    return int(value, 10)


def _parse_canonical_json_float(value: str) -> float:
    if CLI_CANONICAL_NUMBER_RE.fullmatch(value) is None:
        raise AdapterError("JSON contains non-canonical numeric value")
    parsed = float(value)
    if parsed == float("inf") or parsed == float("-inf"):
        raise AdapterError("JSON contains non-finite numeric constant")
    if parsed == 0.0 and value.startswith("-"):
        raise AdapterError("JSON contains non-canonical numeric value")
    return parsed


def _reject_json_surrogates(value: Any, *, _depth: int = 0) -> None:
    if _depth > MAX_JSON_NESTING_DEPTH:
        raise AdapterError(
            f"JSON nesting depth must be at most {MAX_JSON_NESTING_DEPTH} levels"
        )
    if isinstance(value, str):
        value = _plain_text(value, "JSON string")
        if any(0xD800 <= ord(ch) <= 0xDFFF for ch in value):
            raise AdapterError("JSON contains invalid Unicode surrogate")
    elif isinstance(value, list):
        if type(value) is not list:
            raise AdapterError("JSON array must be a plain array")
        if len(value) > MAX_JSON_LIST_ITEMS:
            raise AdapterError(
                f"JSON array must contain at most {MAX_JSON_LIST_ITEMS} items"
            )
        for item in value:
            _reject_json_surrogates(item, _depth=_depth + 1)
    elif isinstance(value, dict):
        if type(value) is not dict:
            raise AdapterError("JSON object must be a plain object")
        if len(value) > MAX_JSON_OBJECT_MEMBERS:
            raise AdapterError(
                f"JSON object must contain at most {MAX_JSON_OBJECT_MEMBERS} members"
            )
        for key, item in value.items():
            _reject_json_surrogates(key, _depth=_depth + 1)
            _reject_json_surrogates(item, _depth=_depth + 1)


def _reject_unknown_keys(value: dict[str, Any], allowed: set[str], label: str) -> set[str]:
    if type(value) is not dict:
        raise AdapterError(f"{label} contains unknown keys")
    present: set[str] = set()
    for key in value:
        if not isinstance(key, str):
            raise AdapterError(f"{label} contains unknown keys")
        present.add(_plain_text(key, f"{label} field"))
    if present - allowed:
        raise AdapterError(f"{label} contains unknown keys")
    return present


def _require_exact_keys(value: dict[str, Any], required: set[str], label: str) -> None:
    present = _reject_unknown_keys(value, required, label)
    missing = sorted(required - present)
    if missing:
        raise AdapterError(f"{label} is missing required keys: {', '.join(missing)}")


def _require_json_array(value: Any, label: str) -> list[Any]:
    if type(value) is not list:
        raise AdapterError(f"{label} must be an array")
    if len(value) > MAX_JSON_LIST_ITEMS:
        raise AdapterError(f"{label} must contain at most {MAX_JSON_LIST_ITEMS} items")
    return value


def _is_secret_looking_key(value: Any) -> bool:
    markers = (
        "authorization",
        "bearer",
        "token",
        "secret",
        "private_key",
        "private-key",
        "private key",
        "private.key",
        "privatekey",
        "password",
        "passphrase",
        "api_key",
        "api-key",
        "api key",
        "api.key",
        "apikey",
        "access_key",
        "access-key",
        "access key",
        "access.key",
        "accesskey",
        "session_key",
        "session-key",
        "session key",
        "session.key",
        "sessionkey",
        "client_secret",
        "client-secret",
        "client secret",
        "client.secret",
        "clientsecret",
        "cookie",
        "set-cookie",
        "set cookie",
        "set.cookie",
        "setcookie",
        "x-iroha-signature",
        "x_iroha_signature",
        "x iroha signature",
        "x.iroha.signature",
        "xirohasignature",
    )
    return any(
        _contains_secret_marker(candidate, markers)
        for candidate in _secret_scan_values(str(value))
    )


def _is_control_bearing_key(value: Any) -> bool:
    return _contains_control_character(str(value))


def _contains_control_character(value: str) -> bool:
    return any(
        ord(ch) < 0x20 or ord(ch) == 0x7F or unicodedata.category(ch) == "Cf"
        for ch in value
    )


def _reject_secret_looking_identifier(value: str, label: str) -> None:
    if _contains_secret_material(value) or _is_secret_looking_key(value):
        raise AdapterError(f"{label} must not contain secret-looking material")


def _load_json_bytes(
    path: Path,
    *,
    display_label: str | None = None,
) -> tuple[Any, bytes]:
    label = display_label if display_label is not None else str(path)
    raw = _read_regular_file(
        path,
        max_bytes=MAX_AUDIT_EXPORT_JSON_BYTES,
        path_label=display_label,
    )
    try:
        value = json.loads(
            raw.decode("utf-8"),
            object_pairs_hook=_reject_duplicate_json_keys,
            parse_int=_parse_canonical_json_int,
            parse_float=_parse_canonical_json_float,
            parse_constant=_reject_json_constant,
        )
    except UnicodeDecodeError as error:
        raise AdapterError(f"{label} is not UTF-8 JSON") from error
    except json.JSONDecodeError as error:
        raise AdapterError(f"{label} is not valid JSON") from error
    except RecursionError as error:
        raise AdapterError(
            f"JSON nesting depth must be at most {MAX_JSON_NESTING_DEPTH} levels"
        ) from error
    _reject_json_surrogates(value)
    return value, raw


def _canonical_json_bytes(value: Any) -> bytes:
    return json.dumps(
        value,
        allow_nan=False,
        ensure_ascii=False,
        separators=(",", ":"),
    ).encode("utf-8")


def _safe_os_error_detail(error: OSError) -> str:
    try:
        detail = getattr(error, "strerror", None)
    except Exception:
        return "I/O error"
    if not isinstance(detail, str) or not detail.strip():
        return "I/O error"
    if len(detail) > 128 or not detail.isascii() or _contains_control_character(detail):
        return "I/O error"
    lowered = detail.casefold()
    secret_markers = (
        "authorization",
        "bearer",
        "token",
        "secret",
        "private",
        "password",
        "passphrase",
        "api key",
        "access key",
        "session key",
        "client secret",
        "cookie",
        "x-iroha-signature",
    )
    if "\\" in detail or "/" in detail or "file:" in lowered:
        return "I/O error"
    if any(marker in lowered for marker in secret_markers):
        return "I/O error"
    return detail


def _path_exists(path: Path, label: str) -> bool:
    try:
        return path.exists()
    except OSError as error:
        detail = _safe_os_error_detail(error)
        raise AdapterError(f"cannot inspect {label}: {detail}") from error
    except (RuntimeError, TypeError, ValueError):
        raise AdapterError(f"cannot inspect {label}: I/O error") from None


def _path_is_symlink(path: Path, label: str) -> bool:
    try:
        return path.is_symlink()
    except OSError as error:
        detail = _safe_os_error_detail(error)
        raise AdapterError(f"cannot inspect {label}: {detail}") from error
    except (RuntimeError, TypeError, ValueError):
        raise AdapterError(f"cannot inspect {label}: I/O error") from None


def sha256_hex(data: bytes) -> str:
    """Return a lowercase SHA-256 hex digest."""

    return hashlib.sha256(data).hexdigest()


def _is_lower_hex_sha256(value: Any) -> bool:
    return (
        isinstance(value, str)
        and len(value) == 64
        and all(ch in "0123456789abcdef" for ch in value)
    )


def _is_all_zero_sha256(value: str) -> bool:
    return all(ch == "0" for ch in value)


def _reject_all_zero_sha256(value: str, label: str) -> None:
    if _is_all_zero_sha256(value):
        raise AdapterError(f"{label} must not be all zero")


def digest_without_field(obj: dict[str, Any], digest_field: str) -> str:
    """Compute the same JSON-object digest shape used by Torii export code."""

    if digest_field not in obj:
        raise AdapterError(f"missing {digest_field}")
    body = dict(obj)
    body.pop(digest_field)
    return sha256_hex(_canonical_json_bytes(body))


def require_digest_matches(obj: dict[str, Any], digest_field: str, label: str) -> str:
    """Validate and return an embedded digest field."""

    expected = obj.get(digest_field)
    if not _is_lower_hex_sha256(expected):
        raise AdapterError(f"{label} has missing or non-canonical {digest_field}")
    _reject_all_zero_sha256(expected, f"{label}.{digest_field}")
    actual = digest_without_field(obj, digest_field)
    if actual != expected:
        raise AdapterError(f"{label} {digest_field} mismatch")
    return expected


def _require_clean_string(value: Any, label: str) -> str:
    if not isinstance(value, str):
        raise AdapterError(f"{label} must be a non-empty string")
    value = _plain_text(value, label)
    if not value.strip():
        raise AdapterError(f"{label} must be a non-empty string")
    if len(value) > MAX_CLEAN_STRING_CHARS:
        raise AdapterError(f"{label} must be no longer than {MAX_CLEAN_STRING_CHARS} characters")
    if _contains_control_character(value):
        raise AdapterError(f"{label} must not contain control characters")
    if value != value.strip():
        raise AdapterError(f"{label} must not have surrounding whitespace")
    return value


def _require_nonsecret_clean_string(value: Any, label: str) -> str:
    text = _require_clean_string(value, label)
    if _contains_secret_material(text) or _contains_secret_identifier_material(text):
        raise AdapterError(f"{label} must not contain secret-looking material")
    return text


def _require_clean_path_string(value: Any, label: str) -> str:
    path = _require_clean_string(value, label)
    if len(path) > MAX_LOCAL_PATH_CHARS:
        raise AdapterError(f"{label} must be no longer than {MAX_LOCAL_PATH_CHARS} characters")
    if any(ch.isspace() for ch in path):
        raise AdapterError(f"{label} must not contain whitespace")
    if path.startswith("-"):
        raise AdapterError(f"{label} must not start with a dash")
    if "\\" in path:
        raise AdapterError(f"{label} must use forward slashes")
    if ";" in path:
        raise AdapterError(f"{label} must not contain semicolon path parameters")
    if ":" in path:
        raise AdapterError(f"{label} must not contain URI or drive prefixes")
    if _contains_secret_material(path) or _contains_secret_identifier_material(path):
        raise AdapterError(f"{label} must not contain secret-looking material")
    _reject_percent_encoded_path_smuggling(path, label)
    parts = path.split("/")
    checked_parts = parts[1:] if path.startswith("/") else parts
    if any(part == "" for part in checked_parts):
        raise AdapterError(f"{label} must not contain empty path segments")
    if any(part.startswith("-") for part in checked_parts):
        raise AdapterError(f"{label} must not contain leading-dash path segments")
    if any(part in {".", ".."} for part in parts):
        raise AdapterError(f"{label} must not contain dot or parent segments")
    return path


def _path_contains_component_sequence(raw: str, components: tuple[str, ...]) -> bool:
    parts = [part.casefold() for part in raw.split("/") if part]
    target = [part.casefold() for part in components]
    if len(parts) < len(target):
        return False
    last_start = len(parts) - len(target)
    return any(
        parts[offset : offset + len(target)] == target
        for offset in range(last_start + 1)
    )


def _path_is_repository_iso_fixture(raw: str) -> bool:
    return _path_contains_component_sequence(raw, REPOSITORY_XML_FIXTURE_PARTS)


def _require_optional_clean_string(value: Any, label: str) -> str | None:
    if value is None:
        return None
    return _require_clean_string(value, label)


def _require_optional_nonsecret_clean_string(value: Any, label: str) -> str | None:
    if value is None:
        return None
    return _require_nonsecret_clean_string(value, label)


def _require_nonnegative_int(value: Any, label: str) -> int:
    if type(value) is not int or value < 0:
        raise AdapterError(f"{label} must be a non-negative integer")
    return value


def _require_optional_nonnegative_int(value: Any, label: str) -> int | None:
    if value is None:
        return None
    return _require_nonnegative_int(value, label)


def _require_bool(value: Any, label: str) -> bool:
    if not isinstance(value, bool):
        raise AdapterError(f"{label} must be a boolean")
    return value


def _expected_message_filename(sender: str, message_id: str) -> str:
    """Name the durable file of a message, whose id is unique per sender."""

    key = f"{len(sender.encode('utf-8'))}:{sender}{message_id}"
    return f"{sha256_hex(key.encode('utf-8'))}.json"


def _require_pacs002_code(value: Any, label: str) -> str:
    code = _require_clean_string(value, label)
    if code not in PACS002_CODES:
        raise AdapterError(f"{label} must be a supported pacs.002 status code")
    return code


def _require_record_state(value: Any, label: str) -> str:
    state = _require_clean_string(value, label)
    if state not in ISO_RECORD_STATES:
        raise AdapterError(f"{label} must be Pending, Accepted, or Rejected")
    return state


def _require_status_code_consistency(
    state: str,
    code: str,
    label: str,
    *,
    noun: str,
) -> None:
    allowed = {
        "Pending": {"ACTC", "ACSP", "ACWC", "PDNG"},
        "Accepted": {"ACSP", "ACSC"},
        "Rejected": {"RJCT"},
    }[state]
    if code not in allowed:
        raise AdapterError(
            f"{label}.pacs002_code is not valid for {state} {noun}"
        )


def _require_audit_record_status_consistency(record: dict[str, Any], label: str) -> None:
    state = _require_record_state(record.get("state"), f"{label}.state")
    code = _require_pacs002_code(record.get("pacs002_code"), f"{label}.pacs002_code")
    _require_status_code_consistency(state, code, label, noun="state")


def _derived_pacs002_code(record: dict[str, Any], label: str) -> str:
    state = _require_record_state(record.get("state"), f"{label}.state")
    if state == "Rejected":
        return "RJCT"
    if state == "Accepted":
        return "ACSC" if record.get("settled_at_ms") is not None else "ACSP"
    if record.get("hold_reason_code") is not None:
        return "PDNG"
    change_reason_codes = record.get("change_reason_codes")
    if type(change_reason_codes) is list and len(change_reason_codes) > 0:
        return "ACWC"
    if record.get("ledger_tx_queued"):
        return "ACSP"
    return "ACTC"


def _verify_optional_clean_string_fields(
    value: dict[str, Any], keys: set[str], label: str
) -> None:
    for key in keys:
        _require_optional_nonsecret_clean_string(value.get(key), f"{label}.{key}")


def _verify_persisted_context(value: Any, label: str) -> None:
    if type(value) is not dict:
        raise AdapterError(f"{label} must be an object")
    _require_exact_keys(value, PERSISTED_CONTEXT_KEYS, label)
    _verify_optional_clean_string_fields(value, PERSISTED_CONTEXT_TEXT_KEYS, label)


def _verify_persisted_metadata(
    value: Any, label: str, index_record: dict[str, Any]
) -> None:
    if type(value) is not dict:
        raise AdapterError(f"{label} must be an object")
    _require_exact_keys(value, PERSISTED_METADATA_KEYS, label)
    _verify_optional_clean_string_fields(
        value,
        PERSISTED_METADATA_KEYS - {"embedded_signature_detected"},
        label,
    )
    _require_bool(
        value.get("embedded_signature_detected"),
        f"{label}.embedded_signature_detected",
    )
    payload_hash = value.get("payload_hash")
    if payload_hash is not None and not _is_lower_hex_sha256(payload_hash):
        raise AdapterError(f"{label}.payload_hash must be a canonical SHA-256")
    if payload_hash is not None:
        _reject_all_zero_sha256(payload_hash, f"{label}.payload_hash")
    for key in (
        "profile_id",
        "message_type",
        "business_message_id",
        "uetr",
        "payload_hash",
        "reference_snapshot_id",
    ):
        if value.get(key) != index_record.get(key):
            raise AdapterError(f"{label}.{key} does not match audit index record")


def _verify_persisted_parties(
    value: Any,
    label: str,
    metadata: dict[str, Any],
) -> None:
    if type(value) is not dict:
        raise AdapterError(f"{label} must be an object")
    _require_exact_keys(value, PERSISTED_PARTIES_KEYS, label)
    for key in PERSISTED_PARTIES_KEYS:
        _require_nonsecret_clean_string(value.get(key), f"{label}.{key}")
    policy = value.get("pinned_signature_policy")
    if policy not in PERSISTED_SIGNATURE_POLICIES:
        raise AdapterError(
            f"{label}.pinned_signature_policy must be record_only, "
            "reject_unsupported, or require_verified"
        )
    profile_id = metadata.get("profile_id")
    if profile_id is not None and value.get("pinned_profile_id") != profile_id:
        raise AdapterError(f"{label}.pinned_profile_id does not match metadata.profile_id")
    policy_sha256 = value.get("pinned_profile_policy_sha256")
    if not _is_lower_hex_sha256(policy_sha256):
        raise AdapterError(
            f"{label}.pinned_profile_policy_sha256 must be a canonical SHA-256"
        )
    _reject_all_zero_sha256(
        policy_sha256,
        f"{label}.pinned_profile_policy_sha256",
    )


def _verify_persisted_history_entry(value: Any, label: str) -> tuple[str, str, int]:
    if type(value) is not dict:
        raise AdapterError(f"{label} must be an object")
    _require_exact_keys(value, PERSISTED_HISTORY_KEYS, label)
    status = _require_record_state(value.get("status"), f"{label}.status")
    code = _require_pacs002_code(value.get("pacs002_code"), f"{label}.pacs002_code")
    _require_status_code_consistency(status, code, label, noun="status")
    updated_at_ms = _require_nonnegative_int(
        value.get("updated_at_ms"),
        f"{label}.updated_at_ms",
    )
    _require_optional_nonsecret_clean_string(value.get("detail"), f"{label}.detail")
    _require_optional_nonsecret_clean_string(value.get("reason_code"), f"{label}.reason_code")
    return status, code, updated_at_ms


def _verify_persisted_record_source(
    index_record: dict[str, Any],
    path: Path,
    label: str,
) -> dict[str, Any]:
    value = _load_json(
        path,
        max_bytes=MAX_PERSISTED_RECORD_JSON_BYTES,
        display_label=label,
    )
    if type(value) is not dict:
        raise AdapterError(f"{label} must contain a JSON object")
    _require_exact_keys(value, PERSISTED_RECORD_KEYS, label)
    version = value.get("version")
    if type(version) is not int or version != PERSISTED_RECORD_VERSION:
        raise AdapterError(f"{label} has unsupported persisted record version")
    source_digest = require_digest_matches(value, PERSISTED_RECORD_DIGEST_FIELD, label)
    if source_digest != index_record.get(PERSISTED_RECORD_DIGEST_FIELD):
        raise AdapterError(f"{label} record_sha256 does not match audit index record")
    if value.get("message_id") != index_record.get("message_id"):
        raise AdapterError(f"{label}.message_id does not match audit index record")
    if value.get("state") != index_record.get("state"):
        raise AdapterError(f"{label}.state does not match audit index record")
    updated_at_ms = _require_nonnegative_int(
        value.get("updated_at_ms"),
        f"{label}.updated_at_ms",
    )
    if updated_at_ms != index_record.get("updated_at_ms"):
        raise AdapterError(f"{label}.updated_at_ms does not match audit index record")
    _require_optional_nonnegative_int(value.get("settled_at_ms"), f"{label}.settled_at_ms")
    if value.get("settled_at_ms") != index_record.get("settled_at_ms"):
        raise AdapterError(f"{label}.settled_at_ms does not match audit index record")
    for key in (
        "transaction_hash",
        "detail",
        "hold_reason_code",
        "rejection_reason_code",
    ):
        _require_optional_nonsecret_clean_string(value.get(key), f"{label}.{key}")
    if value.get("transaction_hash") != index_record.get("transaction_hash"):
        raise AdapterError(f"{label}.transaction_hash does not match audit index record")
    _require_bool(value.get("ledger_tx_queued"), f"{label}.ledger_tx_queued")
    change_reason_codes = _require_json_array(
        value.get("change_reason_codes"),
        f"{label}.change_reason_codes",
    )
    for offset, code in enumerate(change_reason_codes):
        _require_nonsecret_clean_string(code, f"{label}.change_reason_codes[{offset}]")
    _verify_persisted_metadata(
        value.get("metadata"),
        f"{label}.metadata",
        index_record,
    )
    _verify_persisted_context(value["context"], f"{label}.context")
    try:
        verify_payment_context(value, f"{label}.context", _require_nonsecret_clean_string)
    except ValueError as error:
        raise AdapterError(str(error)) from error
    _verify_persisted_parties(
        value.get("parties"),
        f"{label}.parties",
        value["metadata"],
    )
    sender = value["parties"]["admitting_participant_id"]
    if sender != index_record.get("admitting_participant_id"):
        raise AdapterError(
            f"{label}.parties.admitting_participant_id does not match audit index record"
        )
    _require_nonnegative_int(
        value.get("replay_expires_at_ms"),
        f"{label}.replay_expires_at_ms",
    )
    history = _require_json_array(value.get("status_history"), f"{label}.status_history")
    if not history:
        raise AdapterError(f"{label}.status_history must be a non-empty array")
    last_status = None
    last_code = None
    last_updated_at_ms = None
    previous_updated_at_ms = None
    for offset, entry in enumerate(history):
        last_status, last_code, last_updated_at_ms = _verify_persisted_history_entry(
            entry,
            f"{label}.status_history[{offset}]",
        )
        if (
            previous_updated_at_ms is not None
            and last_updated_at_ms < previous_updated_at_ms
        ):
            raise AdapterError(
                f"{label}.status_history[{offset}].updated_at_ms must not move backwards"
            )
        previous_updated_at_ms = last_updated_at_ms
    derived_code = _derived_pacs002_code(value, label)
    if derived_code != index_record.get("pacs002_code"):
        raise AdapterError(f"{label}.pacs002_code does not match persisted state")
    if last_status != value.get("state") or last_code != derived_code:
        raise AdapterError(f"{label}.status_history does not end with current status")
    last_entry = history[-1]
    if (
        last_entry["detail"] != value["detail"]
        or last_entry["reason_code"] != value["rejection_reason_code"]
    ):
        raise AdapterError(f"{label}.status_history does not end with the current detail and reason")
    # Updating the payment context can advance the record without a status transition.
    if last_updated_at_ms > updated_at_ms:
        raise AdapterError(f"{label}.status_history extends beyond the record updated_at_ms")
    return value


def _record_store_dir(anchor: dict[str, Any], label: str) -> Path | None:
    store_dir = anchor.get("store_dir")
    if store_dir is None:
        return None
    return Path(_require_clean_path_string(store_dir, f"{label}.store_dir"))


def _verify_persisted_record_sources(
    audit_index: dict[str, Any],
    store_dir: Path | None,
    label: str,
    *,
    allow_missing_record_sources: bool,
) -> bool:
    records = _require_json_array(audit_index.get("records"), f"{label}.records")
    if store_dir is None:
        if not allow_missing_record_sources and records:
            raise AdapterError(f"{label}.store_dir is required to verify audit records")
        return bool(records)
    if not _path_exists(store_dir, f"{label}.store_dir"):
        if not allow_missing_record_sources:
            raise AdapterError(f"{label}.store_dir does not exist")
        return bool(records)
    _ensure_input_directory(store_dir, f"{label}.store_dir", display_path=False)
    messages_dir = store_dir / RECORDS_DIR
    if not _path_exists(messages_dir, f"{label}.store_dir/{RECORDS_DIR}"):
        if not allow_missing_record_sources:
            raise AdapterError(f"{label}.store_dir/{RECORDS_DIR} does not exist")
        return bool(records)
    _ensure_input_directory(
        messages_dir,
        f"{label}.store_dir/{RECORDS_DIR}",
        display_path=False,
    )

    def read_source(row: dict[str, Any], source_label: str) -> dict[str, Any] | None:
        path = messages_dir / row["filename"]
        if not _path_exists(path, source_label) and allow_missing_record_sources:
            return None
        return _verify_persisted_record_source(row, path, source_label)

    try:
        return verify_payment_sources(records, label, read_source)
    except ValueError as error:
        raise AdapterError(str(error)) from error


def _verify_audit_index_record(record: Any, label: str) -> None:
    if type(record) is not dict:
        raise AdapterError(f"{label} must be an object")
    _require_exact_keys(record, AUDIT_INDEX_RECORD_KEYS, label)
    sender = _require_nonsecret_clean_string(
        record.get("admitting_participant_id"),
        f"{label}.admitting_participant_id",
    )
    message_id = _require_nonsecret_clean_string(
        record.get("message_id"),
        f"{label}.message_id",
    )
    filename = _require_nonsecret_clean_string(record.get("filename"), f"{label}.filename")
    expected_filename = _expected_message_filename(sender, message_id)
    if filename != expected_filename:
        raise AdapterError(
            f"{label}.filename must be digest-addressed as {expected_filename}"
        )
    if not _is_lower_hex_sha256(record.get("record_sha256")):
        raise AdapterError(f"{label}.record_sha256 must be a canonical SHA-256")
    _reject_all_zero_sha256(record["record_sha256"], f"{label}.record_sha256")
    _require_audit_record_status_consistency(record, label)
    _require_nonnegative_int(record.get("updated_at_ms"), f"{label}.updated_at_ms")
    _require_optional_nonnegative_int(record.get("settled_at_ms"), f"{label}.settled_at_ms")
    _require_optional_nonsecret_clean_string(
        record.get("transaction_hash"),
        f"{label}.transaction_hash",
    )
    _require_optional_nonsecret_clean_string(record.get("profile_id"), f"{label}.profile_id")
    _require_optional_nonsecret_clean_string(
        record.get("message_type"),
        f"{label}.message_type",
    )
    _require_optional_nonsecret_clean_string(
        record.get("business_message_id"),
        f"{label}.business_message_id",
    )
    _require_optional_nonsecret_clean_string(record.get("uetr"), f"{label}.uetr")
    payload_hash = _require_optional_nonsecret_clean_string(
        record.get("payload_hash"),
        f"{label}.payload_hash",
    )
    if payload_hash is not None and not _is_lower_hex_sha256(payload_hash):
        raise AdapterError(f"{label}.payload_hash must be a canonical SHA-256")
    if payload_hash is not None:
        _reject_all_zero_sha256(payload_hash, f"{label}.payload_hash")
    _require_optional_nonsecret_clean_string(
        record.get("reference_snapshot_id"),
        f"{label}.reference_snapshot_id",
    )


def _reject_duplicate_audit_index_records(records: list[Any], label: str) -> None:
    # The file name binds the sender and the message id, which may repeat across senders.
    seen: dict[str, dict[str, int]] = {
        "filename": {},
        PERSISTED_RECORD_DIGEST_FIELD: {},
    }
    for offset, record in enumerate(records):
        for field, field_seen in seen.items():
            value = record[field]
            if value in field_seen:
                raise AdapterError(
                    f"{label} records[{offset}].{field} duplicates "
                    f"{label} records[{field_seen[value]}].{field}"
                )
            field_seen[value] = offset


def verify_audit_index(index: Any) -> dict[str, Any]:
    """Verify the exported audit index digest and basic record-count shape."""

    if type(index) is not dict:
        raise AdapterError("audit index must be a JSON object")
    _reject_unknown_keys(index, AUDIT_INDEX_KEYS, "audit index")
    version = index.get("version")
    if type(version) is not int or version != INDEX_VERSION:
        raise AdapterError(f"audit index version must be {INDEX_VERSION}")
    require_digest_matches(index, INDEX_DIGEST_FIELD, "audit index")
    record_count = index.get("record_count")
    records = index.get("records")
    if type(record_count) is not int or record_count < 0:
        raise AdapterError("audit index record_count must be a non-negative integer")
    if record_count == 0:
        raise AdapterError("audit index record_count must be positive before notary publication")
    records = _require_json_array(records, "audit index records")
    if len(records) != record_count:
        raise AdapterError(
            f"audit index record_count {record_count} does not match records length {len(records)}"
        )
    for offset, record in enumerate(records):
        _verify_audit_index_record(record, f"audit index records[{offset}]")
    _reject_duplicate_audit_index_records(records, "audit index")
    return index


def verify_anchor_file(
    export_dir: Path,
    anchor_path: Path,
    *,
    allow_missing_record_sources: bool = False,
) -> VerifiedAnchor:
    """Verify one notary anchor against the export directory index file."""

    anchor_label = "anchor source"
    exported_index_label = "exported audit index"
    _reject_raw_output_path_smuggling(anchor_path.as_posix(), "anchor path")
    if _path_is_repository_iso_fixture(anchor_path.as_posix()):
        raise AdapterError(
            f"{anchor_label} must not point to checked-in ISO fixture artifacts"
        )
    anchor_value, raw = _load_json_bytes(anchor_path, display_label=anchor_label)
    if type(anchor_value) is not dict:
        raise AdapterError(f"{anchor_label} must contain a JSON object")
    _reject_unknown_keys(anchor_value, ANCHOR_KEYS, anchor_label)
    version = anchor_value.get("version")
    if type(version) is not int or version != ANCHOR_VERSION:
        raise AdapterError(f"{anchor_label} has unsupported anchor version")
    anchor_sha256 = require_digest_matches(anchor_value, ANCHOR_DIGEST_FIELD, anchor_label)

    audit_index = verify_audit_index(anchor_value.get("audit_index"))
    index_sha256 = anchor_value.get(INDEX_DIGEST_FIELD)
    embedded_index_sha256 = audit_index.get(INDEX_DIGEST_FIELD)
    if index_sha256 != embedded_index_sha256:
        raise AdapterError(
            f"{anchor_label} index_sha256 does not match embedded audit index digest"
        )
    anchor_record_count = anchor_value.get("record_count")
    if type(anchor_record_count) is not int or anchor_record_count < 0:
        raise AdapterError(f"{anchor_label} record_count must be a non-negative integer")
    if anchor_record_count != audit_index.get("record_count"):
        raise AdapterError(f"{anchor_label} record_count does not match embedded audit index")
    store_dir = _record_store_dir(anchor_value, anchor_label)
    if store_dir is not None and _path_is_repository_iso_fixture(store_dir.as_posix()):
        raise AdapterError(
            f"{anchor_label}.store_dir must not point to checked-in ISO fixture artifacts"
        )
    missing_record_sources = _verify_persisted_record_sources(
        audit_index,
        store_dir,
        f"{anchor_label}.audit_index",
        allow_missing_record_sources=allow_missing_record_sources,
    )

    index_file = export_dir / INDEX_FILE
    exported_index = verify_audit_index(
        _load_json(index_file, display_label=exported_index_label)
    )
    if exported_index != audit_index:
        raise AdapterError(
            f"{anchor_label} embedded audit index differs from exported audit index"
        )

    anchors_dir = export_dir / ANCHOR_DIR
    try:
        relative_anchor = _path_resolve(anchor_path, anchor_label).relative_to(
            _path_resolve(anchors_dir, f"{anchor_label} anchors directory")
        )
    except ValueError:
        relative_anchor = None
    if relative_anchor is not None:
        expected_name = f"{index_sha256}.notary.json"
        if relative_anchor.name != expected_name:
            raise AdapterError(
                f"{anchor_label} filename must be digest-addressed as {expected_name}"
            )

    latest = export_dir / LATEST_ANCHOR_FILE
    if _path_resolve(anchor_path, anchor_label) == _path_resolve(
        latest,
        f"{anchor_label} latest anchor",
    ):
        digest_anchor = anchors_dir / f"{index_sha256}.notary.json"
        digest_anchor_label = f"{anchor_label} digest-addressed peer"
        if _path_is_symlink(digest_anchor, digest_anchor_label):
            raise AdapterError(f"{digest_anchor_label} must not be a symlink")
        if not _path_exists(digest_anchor, digest_anchor_label):
            raise AdapterError(f"{anchor_label} latest anchor has no digest-addressed peer")
        if _read_regular_file(
            digest_anchor,
            max_bytes=MAX_AUDIT_EXPORT_JSON_BYTES,
            path_label=digest_anchor_label,
        ) != raw:
            raise AdapterError(f"{anchor_label} latest anchor differs from digest-addressed peer")

    return VerifiedAnchor(
        path=anchor_path,
        payload=anchor_value,
        raw=raw,
        index_sha256=index_sha256,
        anchor_sha256=anchor_sha256,
        record_count=anchor_record_count,
        missing_record_sources=missing_record_sources,
    )


def discover_anchor_paths(
    export_dir: Path, all_anchors: bool, *, display_label: str | None = None
) -> list[Path]:
    """Return anchor paths to publish in deterministic order."""

    if all_anchors:
        anchors = sorted((export_dir / ANCHOR_DIR).glob("*.notary.json"))
        if not anchors:
            label = display_label or "export_dir.anchors"
            raise AdapterError(f"{label} has no *.notary.json anchors")
        return anchors
    return [export_dir / LATEST_ANCHOR_FILE]


def _endpoint_sha256(endpoint: str) -> str:
    return sha256_hex(endpoint.encode("utf-8"))


def _reject_url_control_chars(url: str, label: str) -> None:
    if _contains_control_character(url):
        raise AdapterError(f"{label} must not contain control characters")


def _reject_url_percent_encoding_smuggling(url: str, label: str) -> None:
    index = 0
    while True:
        index = url.find("%", index)
        if index == -1:
            return
        token = url[index + 1 : index + 3]
        if len(token) != 2 or any(ch not in "0123456789abcdefABCDEF" for ch in token):
            raise AdapterError(f"{label} must not contain malformed percent escapes")
        byte = int(token, 16)
        if byte <= 0x20 or byte == 0x7F:
            raise AdapterError(
                f"{label} must not contain percent-encoded control or space characters"
            )
        index += 3


def _validate_url_port(parsed: urllib.parse.ParseResult, label: str) -> None:
    try:
        port = parsed.port
    except ValueError as error:
        raise AdapterError(f"{label} has invalid port") from error
    port_text = _raw_url_port_text(parsed)
    if port_text == "":
        raise AdapterError(f"{label} must not include an empty port")
    if port_text is not None:
        if len(port_text) > 1 and port_text.startswith("0"):
            raise AdapterError(f"{label} port must not contain leading zeros")
        if port == 0:
            raise AdapterError(f"{label} port must be positive")
    if (parsed.scheme == "https" and port == 443) or (
        parsed.scheme == "http" and port == 80
    ):
        raise AdapterError(f"{label} must not explicitly specify the default port")


def _raw_url_host(parsed: urllib.parse.ParseResult) -> str:
    netloc = parsed.netloc.rsplit("@", 1)[-1]
    if netloc.startswith("["):
        bracket = netloc.find("]")
        if bracket != -1:
            return netloc[1:bracket]
    return netloc.rsplit(":", 1)[0]


def _raw_url_port_text(parsed: urllib.parse.ParseResult) -> str | None:
    netloc = parsed.netloc.rsplit("@", 1)[-1]
    if netloc.startswith("["):
        bracket = netloc.find("]")
        if bracket == -1:
            return None
        remainder = netloc[bracket + 1 :]
        if remainder.startswith(":"):
            return remainder[1:]
        return None
    if ":" in netloc:
        return netloc.rsplit(":", 1)[1]
    return None


def _validate_url_host(parsed: urllib.parse.ParseResult, label: str) -> None:
    raw_host = _raw_url_host(parsed)
    if "%" in raw_host:
        raise AdapterError(f"{label} host must not contain percent escapes")
    if raw_host != raw_host.lower():
        raise AdapterError(f"{label} host must be lowercase")
    if raw_host.endswith("."):
        raise AdapterError(f"{label} host must not end with a dot")
    if any(ord(ch) > 0x7E for ch in raw_host):
        raise AdapterError(f"{label} host must use printable ASCII")
    _reject_secret_looking_identifier(raw_host, f"{label} host")
    if len(raw_host) > 253:
        raise AdapterError(f"{label} host must be at most 253 characters")
    try:
        ipaddress.ip_address(raw_host)
        return
    except ValueError:
        pass
    if ":" in raw_host:
        raise AdapterError(f"{label} host must be a valid IP address")
    _reject_legacy_ipv4_host_notation(raw_host, label)
    labels = raw_host.split(".")
    if any(not part for part in labels):
        raise AdapterError(f"{label} host must not contain empty labels")
    if all(part.isdigit() for part in labels):
        raise AdapterError(f"{label} numeric host labels must be a valid IP address")
    for part in labels:
        if len(part) > 63:
            raise AdapterError(f"{label} host labels must be at most 63 characters")
        if part.startswith("-") or part.endswith("-"):
            raise AdapterError(f"{label} host labels must not start or end with hyphen")
        if not all(("a" <= ch <= "z") or ch.isdigit() or ch == "-" for ch in part):
            raise AdapterError(
                f"{label} host labels must use lowercase ASCII letters, digits, or hyphens"
            )


def _reject_legacy_ipv4_host_notation(raw_host: str, label: str) -> None:
    parts = raw_host.split(".")
    if len(parts) > 4:
        return
    saw_hex_part = False
    for part in parts:
        if part.startswith("0x"):
            digits = part[2:]
            if not digits or any(ch not in "0123456789abcdef" for ch in digits):
                return
            saw_hex_part = True
        elif not part.isdigit():
            return
    if saw_hex_part:
        raise AdapterError(f"{label} host must not use legacy IPv4 numeric notation")


def _reject_local_url_host(
    parsed: urllib.parse.ParseResult,
    label: str,
    *,
    allow_insecure_http: bool,
) -> None:
    if allow_insecure_http:
        return
    hostname = (parsed.hostname or "").strip().lower()
    if hostname == "localhost" or hostname.endswith(".localhost"):
        raise AdapterError(f"{label} must not use localhost")
    if _host_uses_rebinding_suffix(hostname):
        raise AdapterError(f"{label} must not use local/private rebinding hostnames")
    try:
        address = ipaddress.ip_address(hostname)
    except ValueError:
        return
    if not address.is_global:
        raise AdapterError(f"{label} must not use local, private, or reserved IP addresses")
    if _address_embeds_non_global_ipv4(address):
        raise AdapterError(f"{label} must not embed local, private, or reserved IPv4 addresses")


def _url_requires_insecure_http_override(parsed: urllib.parse.ParseResult) -> bool:
    if parsed.scheme == "http":
        return True
    hostname = (parsed.hostname or "").strip().lower()
    if hostname == "localhost" or hostname.endswith(".localhost"):
        return True
    if _host_uses_rebinding_suffix(hostname):
        return True
    try:
        address = ipaddress.ip_address(hostname)
    except ValueError:
        return False
    return (not address.is_global) or _address_embeds_non_global_ipv4(address)


def _host_uses_rebinding_suffix(hostname: str) -> bool:
    return hostname in LOCAL_REBINDING_HOST_SUFFIXES or any(
        hostname.endswith("." + suffix) for suffix in LOCAL_REBINDING_HOST_SUFFIXES
    )


def _host_uses_reserved_placeholder_suffix(hostname: str) -> bool:
    return hostname in RESERVED_PLACEHOLDER_HOST_SUFFIXES or any(
        hostname.endswith("." + suffix) for suffix in RESERVED_PLACEHOLDER_HOST_SUFFIXES
    )


def _host_uses_template_canary_suffix(hostname: str) -> bool:
    return hostname in TEMPLATE_CANARY_ENDPOINT_HOSTS or any(
        hostname.endswith("." + suffix) for suffix in TEMPLATE_CANARY_ENDPOINT_HOSTS
    )


def _reject_reserved_placeholder_url_host(
    parsed: urllib.parse.ParseResult,
    label: str,
) -> None:
    hostname = (parsed.hostname or "").strip().lower()
    if _host_uses_reserved_placeholder_suffix(hostname):
        raise AdapterError(f"{label} must not use reserved placeholder hostnames")


def _reject_template_canary_url_host(
    parsed: urllib.parse.ParseResult,
    label: str,
) -> None:
    hostname = (parsed.hostname or "").strip().lower()
    if _host_uses_template_canary_suffix(hostname):
        raise AdapterError(f"{label} must not use template canary hostnames")


def _address_embeds_non_global_ipv4(address: ipaddress.IPv4Address | ipaddress.IPv6Address) -> bool:
    embedded: ipaddress.IPv4Address | None = None
    if isinstance(address, ipaddress.IPv6Address):
        if address.ipv4_mapped is not None:
            embedded = address.ipv4_mapped
        elif address in NAT64_WELL_KNOWN_PREFIX or address in IPV4_COMPATIBLE_IPV6_PREFIX:
            embedded = ipaddress.IPv4Address(int(address) & 0xFFFF_FFFF)
        elif address.sixtofour is not None:
            embedded = address.sixtofour
        elif address.teredo is not None:
            embedded = address.teredo[1]
    return embedded is not None and not embedded.is_global


def _validate_url_path(parsed: urllib.parse.ParseResult, label: str) -> None:
    path = parsed.path
    if any(ord(ch) > 0x7E for ch in path):
        raise AdapterError(f"{label} path must use printable ASCII")
    if "\\" in path:
        raise AdapterError(f"{label} path must use forward slashes")
    if ";" in path:
        raise AdapterError(f"{label} path must not contain semicolon parameters")
    if any(token in path for token in (":", "@", "[", "]")):
        raise AdapterError(f"{label} path must not contain URL delimiter characters")
    segments = path.split("/")
    checked_segments = segments[1:] if path.startswith("/") else segments
    if any(segment == "" for segment in checked_segments[:-1]):
        raise AdapterError(f"{label} path must not contain empty segments")
    if any(segment in {".", ".."} for segment in segments):
        raise AdapterError(f"{label} path must not contain dot segments")
    if _contains_secret_material(path) or _contains_secret_identifier_material(path):
        raise AdapterError(f"{label} path must not contain secret-looking material")
    lowered = path.lower()
    if any(token in lowered for token in ("%2e", "%2f", "%5c")):
        raise AdapterError(f"{label} path must not contain encoded dot or separator characters")
    if "%3b" in lowered:
        raise AdapterError(f"{label} path must not contain encoded semicolon parameters")
    if any(token in lowered for token in ("%23", "%3a", "%3f", "%40", "%5b", "%5d")):
        raise AdapterError(f"{label} path must not contain encoded URL delimiter characters")
    if "%25" in lowered:
        raise AdapterError(f"{label} path must not contain encoded percent characters")
    if re.search(r"%[89a-f][0-9a-f]", lowered):
        raise AdapterError(f"{label} path must not contain percent-encoded non-ASCII bytes")


def _validate_endpoint(endpoint: str, allow_insecure_http: bool) -> None:
    label = "endpoint"
    if len(endpoint) > MAX_HTTP_URL_CHARS:
        raise AdapterError(f"{label} must be no longer than {MAX_HTTP_URL_CHARS} characters")
    _reject_url_control_chars(endpoint, label)
    _reject_url_percent_encoding_smuggling(endpoint, label)
    if endpoint != endpoint.strip():
        raise AdapterError(f"{label} must not have surrounding whitespace")
    if any(ch.isspace() for ch in endpoint):
        raise AdapterError(f"{label} must not contain whitespace")
    try:
        parsed = urllib.parse.urlparse(endpoint)
        hostname = parsed.hostname
    except ValueError as error:
        raise AdapterError(f"{label} is not a valid URL") from error
    if parsed.scheme != "https" and not (
        parsed.scheme == "http" and allow_insecure_http
    ):
        if parsed.scheme == "http":
            raise AdapterError(
                f"refusing insecure HTTP {label}; pass --allow-insecure-http for local tests"
            )
        raise AdapterError(f"{label} must use http or https")
    _validate_url_port(parsed, label)
    if not parsed.netloc or hostname is None or not hostname.strip():
        raise AdapterError(f"{label} must include a host")
    if parsed.username is not None or parsed.password is not None:
        raise AdapterError(f"{label} must not contain credentials")
    _validate_url_host(parsed, label)
    _reject_local_url_host(
        parsed,
        label,
        allow_insecure_http=allow_insecure_http,
    )
    if parsed.params or parsed.query or parsed.fragment:
        raise AdapterError(f"{label} must not contain params, query, or fragment")
    _validate_url_path(parsed, label)
    _reject_reserved_placeholder_url_host(parsed, label)
    _reject_template_canary_url_host(parsed, label)


def _reject_duplicate_endpoints(endpoints: list[str]) -> None:
    seen: dict[str, int] = {}
    for offset, endpoint in enumerate(endpoints):
        if endpoint in seen:
            raise AdapterError(
                f"--endpoint[{offset}] duplicates --endpoint[{seen[endpoint]}]"
            )
        seen[endpoint] = offset


def _reject_unused_local_overrides(
    args: argparse.Namespace,
    *,
    endpoints: list[str],
) -> None:
    if args.allow_insecure_http and not any(
        _url_requires_insecure_http_override(urllib.parse.urlparse(endpoint))
        for endpoint in endpoints
    ):
        raise AdapterError(
            "--allow-insecure-http requires at least one http:// or local/private endpoint"
        )


def _reject_unused_anchor_overrides(
    args: argparse.Namespace,
    *,
    anchors: list[VerifiedAnchor],
) -> None:
    if args.allow_missing_record_sources and not any(
        anchor.missing_record_sources for anchor in anchors
    ):
        raise AdapterError(
            "--allow-missing-record-sources requires at least one anchor with missing record sources"
        )


def _load_bearer_token(path: Path | None) -> str | None:
    if path is None:
        return None
    label = "bearer token file"
    raw = _read_regular_file(
        path,
        max_bytes=MAX_BEARER_TOKEN_BYTES,
        limit_label="bearer token",
        path_label=label,
    )
    try:
        token = raw.decode("utf-8")
    except UnicodeDecodeError as error:
        raise AdapterError(f"{label} is not UTF-8") from error
    if not token:
        raise AdapterError(f"{label} is empty")
    if token != token.strip():
        raise AdapterError(f"{label} must not have surrounding whitespace")
    if _contains_control_character(token):
        raise AdapterError(f"{label} must not contain control characters")
    if any(ch.isspace() for ch in token):
        raise AdapterError(f"{label} must not contain whitespace")
    return token


def publish_anchor(
    anchor: VerifiedAnchor,
    endpoint: str,
    *,
    timeout_secs: float,
    response_limit_bytes: int,
    bearer_token: str | None,
) -> PublishResult:
    """POST a verified anchor preimage and return a bounded outcome."""

    headers = {
        "Content-Type": "application/json",
        "X-Iroha-Iso-Anchor-Sha256": anchor.anchor_sha256,
        "X-Iroha-Iso-Index-Sha256": anchor.index_sha256,
    }
    if bearer_token is not None:
        headers["Authorization"] = f"Bearer {bearer_token}"
    request = urllib.request.Request(endpoint, data=anchor.raw, headers=headers, method="POST")
    try:
        try:
            response = NO_REDIRECT_OPENER.open(request, timeout=timeout_secs)
        except (urllib.error.HTTPError, urllib.error.URLError):
            raise
        except Exception:
            return _transport_open_failure_result(endpoint)
        try:
            status_code = _response_status_code(response)
            if status_code is None or not _is_http_status_code(status_code):
                return _invalid_http_status_result(endpoint, status_code)
            try:
                body = response.read(response_limit_bytes + 1)
            except Exception:
                return _transport_read_failure_result(
                    endpoint,
                    "endpoint response could not be read",
                )
            bounded_body = _bounded_response_body(body, response_limit_bytes)
            if bounded_body is None:
                return _transport_read_failure_result(
                    endpoint,
                    "endpoint response body was not bytes",
                )
            body, body_overflow = bounded_body
            if body_overflow:
                raise AdapterError(
                    f"endpoint response exceeded {response_limit_bytes} byte limit"
                )
            if 200 <= status_code <= 299 and _response_body_looks_secret(body):
                raise AdapterError("endpoint response body contains secret-looking material")
            if 200 <= status_code <= 299 and _response_body_has_unsafe_control(body):
                raise AdapterError("endpoint response body contains unsafe control characters")
            if 200 <= status_code <= 299 and _response_body_has_non_ascii_preview_text(
                body
            ):
                raise AdapterError("endpoint response body contains non-ASCII text")
        finally:
            _close_response(response)
    except urllib.error.HTTPError as error:
        status_code = _error_status_code(error)
        if status_code is None or not _is_http_status_code(status_code):
            _close_http_error(error)
            return _invalid_http_status_result(endpoint, status_code)
        try:
            try:
                body = error.read(response_limit_bytes + 1)
            except Exception:
                return _transport_read_failure_result(
                    endpoint,
                    "endpoint error response could not be read",
                )
        finally:
            _close_http_error(error)
        bounded_body = _bounded_response_body(body, response_limit_bytes)
        if bounded_body is None:
            return _transport_read_failure_result(
                endpoint,
                "endpoint error response body was not bytes",
            )
        body, body_overflow = bounded_body
        if body_overflow:
            raise AdapterError(
                f"endpoint error response exceeded {response_limit_bytes} byte limit"
            )
        return PublishResult(
            endpoint=endpoint,
            status_code=status_code,
            ok=False,
            response_body_sha256=sha256_hex(body),
            response_body_preview=_response_preview(body),
            error=f"HTTP {status_code}",
        )
    except urllib.error.URLError as error:
        return PublishResult(
            endpoint=endpoint,
            status_code=None,
            ok=False,
            response_body_sha256=None,
            response_body_preview=None,
            error=_url_error_receipt_error(error),
        )
    except OSError:
        return _transport_open_failure_result(endpoint)

    ok = 200 <= status_code <= 299
    return PublishResult(
        endpoint=endpoint,
        status_code=status_code,
        ok=ok,
        response_body_sha256=sha256_hex(body),
        response_body_preview=_response_preview(body),
        error=None if ok else f"HTTP {status_code}",
    )


def _is_http_status_code(status_code: int) -> bool:
    return not isinstance(status_code, bool) and 100 <= status_code <= 599


def _response_status_code(response: Any) -> int | None:
    try:
        return _parse_http_status_code(response.status)
    except Exception:
        return None


def _error_status_code(error: urllib.error.HTTPError) -> int | None:
    try:
        return _parse_http_status_code(error.code)
    except Exception:
        return None


def _parse_http_status_code(value: Any) -> int | None:
    if type(value) is not int:
        return None
    if 0 <= value <= 999:
        return value
    return None


def _invalid_http_status_result(endpoint: str, status_code: int | None) -> PublishResult:
    return PublishResult(
        endpoint=endpoint,
        status_code=None,
        ok=False,
        response_body_sha256=None,
        response_body_preview=None,
        error="invalid HTTP status",
    )


def _transport_read_failure_result(endpoint: str, error: str) -> PublishResult:
    return PublishResult(
        endpoint=endpoint,
        status_code=None,
        ok=False,
        response_body_sha256=None,
        response_body_preview=None,
        error=error,
    )


def _transport_open_failure_result(endpoint: str) -> PublishResult:
    return PublishResult(
        endpoint=endpoint,
        status_code=None,
        ok=False,
        response_body_sha256=None,
        response_body_preview=None,
        error="endpoint transport could not be opened",
    )


def _bounded_response_body(
    body: Any,
    response_limit_bytes: int,
) -> tuple[bytes, bool] | None:
    capture_limit = response_limit_bytes + 1
    if type(body) is bytes:
        return body[:capture_limit], len(body) > response_limit_bytes
    if type(body) is bytearray:
        return bytes(body[:capture_limit]), len(body) > response_limit_bytes
    if type(body) is memoryview:
        try:
            byte_body = body.cast("B")
        except (TypeError, ValueError):
            return None
        return (
            byte_body[:capture_limit].tobytes(),
            byte_body.nbytes > response_limit_bytes,
        )
    return None


def _close_http_error(error: urllib.error.HTTPError) -> None:
    _close_response(error)


def _close_response(response: Any) -> None:
    try:
        close = getattr(response, "close", None)
    except Exception:
        return
    if close is None:
        return
    try:
        close()
    except Exception:
        return


def _response_preview(body: bytes) -> str:
    preview = body[:4096].decode("utf-8", errors="replace")
    if _response_preview_looks_secret(preview) or _contains_unsafe_preview_control(
        preview
    ) or _contains_non_ascii_preview_text(
        preview
    ):
        return REDACTED_RESPONSE_PREVIEW
    return _single_line_response_preview(preview)


def _single_line_response_preview(value: str) -> str:
    return re.sub(r"[\n\t]+", " ", value).strip()


def _response_body_looks_secret(body: bytes) -> bool:
    return _response_preview_looks_secret(body.decode("utf-8", errors="replace"))


def _response_body_has_unsafe_control(body: bytes) -> bool:
    return _contains_unsafe_preview_control(body.decode("utf-8", errors="replace"))


def _response_body_has_non_ascii_preview_text(body: bytes) -> bool:
    return _contains_non_ascii_preview_text(body.decode("utf-8", errors="replace"))


def _response_preview_looks_secret(preview: str) -> bool:
    return _contains_secret_material(preview) or any(
        _contains_secret_marker(candidate, SECRET_PREVIEW_MARKERS)
        for candidate in _secret_scan_values(preview)
    )


def _url_error_receipt_error(_error: urllib.error.URLError) -> str:
    return URL_TRANSPORT_ERROR


def _contains_unsafe_preview_control(value: str) -> bool:
    return any(
        (ord(ch) < 0x20 and ch not in {"\n", "\t"})
        or ord(ch) == 0x7F
        or unicodedata.category(ch) == "Cf"
        for ch in value
    )


def _contains_non_ascii_preview_text(value: str) -> bool:
    return any(ord(ch) > 0x7E for ch in value)


def receipt_value(anchor: VerifiedAnchor, result: PublishResult) -> dict[str, Any]:
    """Build a receipt JSON object for one publication attempt."""

    receipt: dict[str, Any] = {
        "version": RECEIPT_VERSION,
        "receipt_kind": "iso-audit-notary",
        "published_at": dt.datetime.now(dt.UTC).replace(microsecond=0).isoformat(),
        "endpoint": result.endpoint,
        "endpoint_sha256": _endpoint_sha256(result.endpoint),
        "anchor_path": anchor.path.as_posix(),
        "anchor_sha256": anchor.anchor_sha256,
        "index_sha256": anchor.index_sha256,
        "record_count": anchor.record_count,
        "status_code": result.status_code,
        "ok": result.ok,
        "response_body_sha256": result.response_body_sha256,
        "response_body_preview": result.response_body_preview,
        "error": result.error,
    }
    receipt[RECEIPT_DIGEST_FIELD] = sha256_hex(_canonical_json_bytes(receipt))
    return receipt


def write_receipt(receipt_dir: Path, anchor: VerifiedAnchor, result: PublishResult) -> Path:
    """Write one receipt and return its path."""

    _ensure_output_directory(receipt_dir, "receipt_dir")
    receipt = receipt_value(anchor, result)
    path = receipt_output_path(receipt_dir, anchor, result.endpoint)
    _write_text_output(
        path,
        json.dumps(receipt, allow_nan=False, indent=2, sort_keys=False) + "\n",
        display_label="receipt output",
    )
    return path


def receipt_output_path(receipt_dir: Path, anchor: VerifiedAnchor, endpoint: str) -> Path:
    """Return the receipt path for one anchor and endpoint."""

    return receipt_dir / (
        f"{anchor.index_sha256}.{_endpoint_sha256(endpoint)}.receipt.json"
    )


def run(args: argparse.Namespace) -> int:
    args = _require_plain_namespace(args)
    if getattr(args, "export_dir", None) is None:
        raise AdapterError("provide --export-dir")
    args.export_dir = _optional_cli_path(args.export_dir, "export_dir")
    args.receipt_dir = _optional_cli_path(getattr(args, "receipt_dir", None), "receipt_dir")
    args.bearer_token_file = _optional_cli_path(
        getattr(args, "bearer_token_file", None),
        "bearer_token_file",
    )
    _reject_output_path_smuggling(args.export_dir, "export_dir")
    if args.bearer_token_file is not None:
        _reject_output_path_smuggling(args.bearer_token_file, "bearer_token_file")
    receipt_dir_source = args.receipt_dir or args.export_dir / "receipts"
    _reject_output_path_smuggling(receipt_dir_source, "receipt_dir")
    receipt_dir = _absolute_path_without_resolving_leaf(
        receipt_dir_source
    )
    if _path_is_repository_iso_fixture(receipt_dir.as_posix()):
        raise AdapterError(
            "receipt_dir must not point to checked-in ISO fixture artifacts"
        )
    if _path_is_repository_iso_fixture(args.export_dir.as_posix()):
        raise AdapterError(
            "export_dir must not point to checked-in ISO fixture artifacts"
        )
    _reject_receipt_dir_input_alias(receipt_dir, args.export_dir, "export_dir")
    if args.bearer_token_file is not None:
        _reject_receipt_dir_source_overlap(
            receipt_dir,
            args.bearer_token_file,
            "bearer_token_file path",
        )
        _reject_path_overlap(
            args.bearer_token_file,
            "bearer_token_file",
            args.export_dir,
            "export_dir",
        )
    _reject_receipt_dir_notary_source_overlap(receipt_dir, args.export_dir)
    _require_policy_booleans(args)
    timeout_secs = _require_positive_finite_cli_number(
        getattr(args, "timeout_secs", None), "--timeout-secs"
    )
    response_limit_bytes = _require_response_limit_bytes(
        getattr(args, "response_limit_bytes", None)
    )
    endpoints = _required_cli_string_sequence(getattr(args, "endpoint", None), "--endpoint")
    for endpoint in endpoints:
        _validate_endpoint(endpoint, args.allow_insecure_http)
    _reject_duplicate_endpoints(endpoints)
    if not args.dry_run:
        if not endpoints:
            raise AdapterError("at least one --endpoint is required unless --dry-run is set")
        if args.receipt_dir is not None:
            _ensure_output_directory(
                receipt_dir, "receipt_dir", create=False, check_leaf=False
            )
    _ensure_input_directory(args.export_dir, "export_dir", display_path=False)
    export_dir = args.export_dir
    _reject_unused_local_overrides(args, endpoints=endpoints)
    bearer_token = _load_bearer_token(args.bearer_token_file)

    anchors = [
        verify_anchor_file(
            export_dir,
            anchor_path,
            allow_missing_record_sources=args.allow_missing_record_sources,
        )
        for anchor_path in discover_anchor_paths(
            export_dir, args.all, display_label="export_dir.anchors"
        )
    ]
    _reject_unused_anchor_overrides(args, anchors=anchors)
    if args.dry_run:
        summary = {
            "validated_anchors": len(anchors),
            "index_sha256": [anchor.index_sha256 for anchor in anchors],
            "record_count": [anchor.record_count for anchor in anchors],
            "dry_run": True,
        }
        print(json.dumps(summary, allow_nan=False, indent=2, sort_keys=True))
        return 0
    _ensure_output_directory(receipt_dir, "receipt_dir")
    receipt_offset = 0
    for anchor in anchors:
        for endpoint in endpoints:
            _ensure_output_file_target(
                receipt_output_path(receipt_dir, anchor, endpoint),
                display_label=f"receipt_output[{receipt_offset}]",
            )
            receipt_offset += 1

    failures = 0
    receipts: list[str] = []
    for anchor in anchors:
        for endpoint in endpoints:
            result = publish_anchor(
                anchor,
                endpoint,
                timeout_secs=timeout_secs,
                response_limit_bytes=response_limit_bytes,
                bearer_token=bearer_token,
            )
            written = write_receipt(receipt_dir, anchor, result)
            if os.name == "nt":
                # A returned path must be usable as the verifier's --receipt argument.
                written = receipt_dir_source / written.name
            receipts.append(written.as_posix())
            if not result.ok:
                failures += 1

    summary = {
        "published_anchors": len(anchors),
        "endpoint_count": len(endpoints),
        "receipts": receipts,
        "failures": failures,
    }
    print(json.dumps(summary, allow_nan=False, indent=2, sort_keys=True))
    return 1 if failures else 0


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog=Path(__file__).name,
        description="Verify and publish ISO 20022 audit_export_dir notary anchors.",
        allow_abbrev=False,
    )
    parser.add_argument(
        "--export-dir",
        required=True,
        type=Path,
        help="Torii iso_bridge.audit_export_dir containing messages.index.json and anchors/.",
    )
    parser.add_argument(
        "--endpoint",
        action="append",
        default=[],
        help="HTTPS archival/notary endpoint to POST each verified anchor to; repeatable.",
    )
    parser.add_argument(
        "--receipt-dir",
        type=Path,
        help="Directory for local publication receipts (default: <export-dir>/receipts).",
    )
    parser.add_argument(
        "--all",
        action="store_true",
        help="Publish all digest-addressed anchors instead of latest.notary.json.",
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="Only verify preimages and print a validation summary; do not publish.",
    )
    parser.add_argument(
        "--allow-insecure-http",
        action="store_true",
        help="Allow http:// endpoints for local tests; production endpoints should use HTTPS.",
    )
    parser.add_argument(
        "--allow-missing-record-sources",
        action="store_true",
        help=(
            "Allow non-empty notary anchors without local store_dir/messages record "
            "sources for local anchor-only diagnostics; production publication "
            "should keep the default fail-closed behavior."
        ),
    )
    parser.add_argument(
        "--bearer-token-file",
        type=Path,
        help="Runtime-only file containing a bearer token for endpoint Authorization.",
    )
    parser.add_argument(
        "--timeout-secs",
        type=float,
        default=10.0,
        help="HTTP timeout in seconds per publication attempt.",
    )
    parser.add_argument(
        "--response-limit-bytes",
        type=int,
        default=DEFAULT_RESPONSE_LIMIT_BYTES,
        help=(
            "Maximum response body bytes retained in a receipt "
            f"(max {MAX_RESPONSE_LIMIT_BYTES})."
        ),
    )
    return parser


def main(argv: list[str] | None = None) -> int:
    try:
        normalised_argv = _normalise_cli_argv(argv)
        parser = build_parser()
        _preflight_raw_cli_secrets(
            normalised_argv,
            {
                "--bearer-token-file",
                "--endpoint",
                "--export-dir",
                "--receipt-dir",
                "--response-limit-bytes",
                "--timeout-secs",
            },
        )
        _preflight_boolean_cli_flags(
            normalised_argv,
            {
                "--all",
                "--allow-insecure-http",
                "--allow-missing-record-sources",
                "--dry-run",
            },
        )
        _preflight_required_cli_values(normalised_argv, {"--endpoint"}, "URL")
        _preflight_numeric_cli_values(
            normalised_argv,
            integer_flags={"--response-limit-bytes"},
            number_flags={"--timeout-secs"},
        )
        _preflight_output_cli_paths(
            normalised_argv,
            {"--bearer-token-file", "--export-dir", "--receipt-dir"},
        )
        args = parser.parse_args(normalised_argv)
        return run(args)
    except AdapterError as error:
        print(f"error: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
