"""Shared JSON and mirror checks for Norito RPC transaction fixtures.

The SDK checkers supply the paths and enforce their own executable, fee and
blob policies. These helpers use only the Python standard library.
"""

from __future__ import annotations

import binascii
import hashlib
import json
import re
from collections.abc import Mapping
from pathlib import Path

PAYLOADS_FILE = Path("transaction_payloads.json")
MANIFEST_FILE = Path("transaction_fixtures.manifest.json")

# The descriptor body, its outer entry and the manifest all bind these fields.
_TRANSACTION_FIELDS = frozenset(
    {"authority", "creation_time_ms", "network_id", "nonce", "time_to_live_ms"}
)
PAYLOAD_FIELDS = _TRANSACTION_FIELDS | {"executable", "fee_payment", "metadata"}
_FIXTURE_FIELDS = _TRANSACTION_FIELDS | {
    "name",
    "payload_base64",
    "payload_hash",
    "signed_base64",
    "signed_hash",
}
PAYLOAD_ENTRY_FIELDS = _FIXTURE_FIELDS | {"payload"}
MANIFEST_ENTRY_FIELDS = _FIXTURE_FIELDS | {"encoded_file", "encoded_len", "signed_len"}
MANIFEST_FIELDS = frozenset({"fixtures"})
EXECUTABLE_VARIANTS = frozenset({"Batch", "ContractCall", "Instructions", "Ivm"})
INSTRUCTION_FIELDS = frozenset({"payload_base64", "wire_name"})
CONTRACT_CALL_FIELDS = frozenset(
    {"arguments", "contract_address", "entrypoint", "expected_code_hash"}
)

MAX_TRANSACTION_NONCE = 0xFFFF_FFFF
MAX_U64 = 0xFFFF_FFFF_FFFF_FFFF
MAX_QUANTITY_SCALE = 28
MAX_QUANTITY_TEXT_LENGTH = 155
MAX_QUANTITY_MANTISSA = (1 << 511) - 1
NETWORK_ID_LITERAL = re.compile(r"hash:([0-9A-F]{64})#([0-9A-F]{4})")
QUANTITY_LITERAL = re.compile(r"(0|[1-9][0-9]*)(?:\.([0-9]*[1-9]))?")
FEE_CHARGE_KIND_ORDER = {"nexus": 0, "pipeline_gas": 1}


class DuplicateJsonKeyError(ValueError):
    """Raised before a last-wins JSON decoder can hide duplicate fields."""


def _reject_duplicate_json_keys(pairs: list[tuple[str, object]]) -> dict:
    result: dict = {}
    for key, value in pairs:
        if key in result:
            raise DuplicateJsonKeyError(f"duplicate JSON object key {key!r}")
        result[key] = value
    return result


def parse_json_strict(raw: str, context: str) -> object:
    """Reject repeated object keys, including nested and escaped duplicates."""
    try:
        return json.loads(raw, object_pairs_hook=_reject_duplicate_json_keys)
    except (DuplicateJsonKeyError, json.JSONDecodeError) as exc:
        raise ValueError(f"invalid JSON in {context}: {exc}") from exc


def load_json_strict(path: Path) -> object:
    """Load a UTF-8 fixture descriptor with its path in parse errors."""
    return parse_json_strict(path.read_text(encoding="utf-8"), str(path))


def require_exact_fields(
    record: Mapping[str, object], expected: frozenset[str], context: str
) -> None:
    """Reject both missing and unrecognized fields in a fixture record."""
    actual = set(record)
    missing = sorted(expected - actual)
    unexpected = sorted(actual - expected)
    if missing or unexpected:
        raise ValueError(
            f"{context} has invalid fields: missing={missing}, unexpected={unexpected}"
        )


def validate_network_id(value: object, context: str) -> str:
    """Require the exact canonical hash literal used by ``NetworkId``."""
    if not isinstance(value, str):
        raise ValueError(f"{context} has invalid network_id")
    matched = NETWORK_ID_LITERAL.fullmatch(value)
    if matched is None:
        raise ValueError(f"{context} has invalid canonical network_id")
    body, checksum = matched.groups()
    # CRC-16/CCITT-FALSE includes the literal hash prefix.
    expected_checksum = binascii.crc_hqx(f"hash:{body}".encode("ascii"), 0xFFFF)
    if checksum != f"{expected_checksum:04X}":
        raise ValueError(f"{context} has invalid canonical network_id checksum")
    if bytes.fromhex(body)[-1] & 1 != 1:
        raise ValueError(f"{context} has unmarked network_id hash")
    return value


def _validate_positive_quantity(value: object, context: str) -> None:
    """Enforce Numeric V1 spelling, scale and positive signed-512-bit range."""
    error = f"{context} must be a positive canonical Quantity string"
    if not isinstance(value, str) or len(value) > MAX_QUANTITY_TEXT_LENGTH:
        raise ValueError(error)
    match = QUANTITY_LITERAL.fullmatch(value)
    if match is None:
        raise ValueError(error)
    fraction = match.group(2) or ""
    # Only ASCII digits from the length-bounded literal reach int().
    mantissa = int(match.group(1) + fraction)
    if len(fraction) > MAX_QUANTITY_SCALE or not 0 < mantissa <= MAX_QUANTITY_MANTISSA:
        raise ValueError(error)


def validate_charge_limits(value: object, context: str) -> None:
    """Validate the canonical authority fee limits shared with Rust."""
    if not isinstance(value, list):
        raise ValueError(f"{context} must be an array")
    seen_kinds: set[str] = set()
    previous_kind_order: int | None = None
    for index, limit in enumerate(value):
        limit_context = f"{context}[{index}]"
        if not isinstance(limit, dict):
            raise ValueError(f"{limit_context} must be an object")
        require_exact_fields(
            limit,
            frozenset({"asset_definition_id", "kind", "max_amount"}),
            limit_context,
        )
        asset_definition_id = limit["asset_definition_id"]
        if not isinstance(asset_definition_id, str) or not asset_definition_id.strip():
            raise ValueError(
                f"{limit_context}.asset_definition_id must be a non-empty string"
            )
        _validate_positive_quantity(limit["max_amount"], f"{limit_context}.max_amount")
        kind = limit["kind"]
        if not isinstance(kind, dict):
            raise ValueError(f"{limit_context}.kind must be an object")
        require_exact_fields(
            kind, frozenset({"kind", "value"}), f"{limit_context}.kind"
        )
        kind_name = kind["kind"]
        if (
            not isinstance(kind_name, str)
            or kind_name not in FEE_CHARGE_KIND_ORDER
            or kind["value"] is not None
        ):
            raise ValueError(
                f"{limit_context}.kind must be exactly nexus/null or pipeline_gas/null"
            )
        if kind_name in seen_kinds:
            raise ValueError(f"{context} contains duplicate kind {kind_name!r}")
        kind_order = FEE_CHARGE_KIND_ORDER[kind_name]
        if previous_kind_order is not None and kind_order < previous_kind_order:
            raise ValueError(f"{context} is not in canonical fee-component order")
        seen_kinds.add(kind_name)
        previous_kind_order = kind_order


def validate_authority_fee_value(value: object, context: str) -> int | None:
    """Validate shared authority fee terms and return the nullable gas limit."""
    if not isinstance(value, dict):
        raise ValueError(f"{context} must be an object")
    require_exact_fields(value, frozenset({"charge_limits", "gas_limit"}), context)
    validate_charge_limits(value["charge_limits"], f"{context}.charge_limits")
    gas_limit = value["gas_limit"]
    if gas_limit is not None and (
        not isinstance(gas_limit, int)
        or isinstance(gas_limit, bool)
        or not 1 <= gas_limit <= MAX_U64
    ):
        raise ValueError(
            f"{context}.gas_limit must be null or an integer in 1..={MAX_U64}"
        )
    return gas_limit


def sha256_file(path: Path) -> str:
    """Fingerprint the exact file bytes, including whitespace."""
    return hashlib.sha256(path.read_bytes()).hexdigest()


def collect_descriptor_pairs(
    source: Path, target: Path
) -> tuple[list[Path], list[tuple[Path, Path]]]:
    """Locate descriptor mirrors without reading them before source validation."""
    for root in (source, target):
        if not root.is_dir():
            raise FileNotFoundError(f"missing directory: {root}")

    missing = []
    pairs = []
    for relative in (PAYLOADS_FILE, MANIFEST_FILE):
        original = source / relative
        mirror = target / relative
        if not original.is_file():
            raise FileNotFoundError(f"missing canonical fixture: {original}")
        if not mirror.is_file():
            missing.append(relative)
        else:
            pairs.append((original, mirror))
    return sorted(missing), pairs


def changed_descriptors(pairs: list[tuple[Path, Path]]) -> list[tuple[Path, Path]]:
    """Return byte-different descriptors in canonical file order."""
    return [(src, dst) for src, dst in pairs if sha256_file(src) != sha256_file(dst)]


def print_mirror_drift(
    target: Path, missing: list[Path], extra: list[Path], diffs: list[tuple[Path, Path]]
) -> None:
    """Report file differences in the order used by the SDK checkers."""
    for label, paths in (("missing", missing), ("unexpected", extra)):
        if paths:
            print(f"[error] {label} files in target:")
            for relative in paths:
                print(f"    {relative}")
    if diffs:
        print("[error] content mismatches:")
        for src, dst in diffs:
            print(f"    {dst.relative_to(target)} (source={src}, target={dst})")
