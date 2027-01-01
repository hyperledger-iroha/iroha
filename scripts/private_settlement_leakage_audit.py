#!/usr/bin/env python3
"""Scan atomic-private-settlement evidence for planted secret canaries.

The scanner is deliberately format-agnostic so it can cover Torii/P2P packet
captures, Kura artifacts, snapshots, logs, metrics, and query responses with
one manifest. It also compares paired public captures and rejects changes in
file inventory, byte length, JSON structure, or packet/message/record counts when only
secrets were varied.
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import importlib.util
import json
import os
import re
import stat
import struct
import sys
from collections import Counter
from collections.abc import Callable, Iterable, Iterator, Sequence
from dataclasses import dataclass
from functools import lru_cache
from pathlib import Path, PurePosixPath
from typing import Any
from urllib.parse import quote

SCRIPT_DIR = Path(__file__).resolve().parent
if str(SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPT_DIR))

import private_settlement_capture_split as capture_split

REPORT_VERSION = 1
DEFAULT_CHUNK_BYTES = 1024 * 1024
DEFAULT_MAX_FILE_BYTES = 2 * 1024 * 1024 * 1024
DEFAULT_MAX_TOTAL_BYTES = 32 * 1024 * 1024 * 1024
MAX_MANIFEST_BYTES = 16 * 1024 * 1024
MAX_ARTIFACT_FILES = 1_000_000
ASSET_ADDRESS_ALPHABET = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"
REQUIRED_COUNT_CHANNELS = (
    "torii_request_packets",
    "torii_response_packets",
    "public_p2p_packets",
    "restricted_p2p_packets",
    "block_messages",
    "query_responses",
    "event_records",
    "log_records",
    "telemetry_records",
)
RESTRICTED_DIFFERENTIAL_SIZE_EXEMPT = frozenset(
    {"restricted-audit-sources.bin", "raw-loopback.pcap"}
)
RESTRICTED_SOURCE_DOMAIN_V2 = b"APSRAW2\0"
RESTRICTED_FIXED_SHAPE_GROUPS = frozenset(
    {
        "block_wire_capture",
        "event_capture",
        "kura_artifact",
        "merge_artifact",
        "query_capture",
        "snapshot_artifact",
    }
)
STRUCTURE_REPORT_VERSION = 1
STRUCTURE_MISMATCH_EXAMPLES = 8
STORAGE_INVENTORY_SURFACE = "storage_inventory"
STORAGE_INVENTORY_FIELDS = frozenset(
    {"version", "peer_index", "participant_committee_member", "roots", "files", "components"}
)
STORAGE_ROOT_FIELDS = frozenset({"id", "config_key", "kind", "path", "present"})
STORAGE_FILE_FIELDS = frozenset(
    {
        "root",
        "path",
        "peer_path",
        "component",
        "group",
        "class",
        "disposition",
        "bytes",
        "sha256",
        "archive_path",
    }
)
STORAGE_COMPONENT_FIELDS = frozenset(
    {"id", "group", "class", "requirement", "files", "exported"}
)
STORAGE_DISPOSITIONS = ("empty", "exported", "withheld_secret")
# Bound on the colour refinements one validator's digest-name grouping comparison may spend.
STORAGE_GROUPING_REFINEMENT_BUDGET = 10_000


class AuditInputError(ValueError):
    """Raised when an audit manifest or artifact set is malformed."""


@dataclass(frozen=True)
class EncodedCanary:
    """One byte representation of a named planted secret."""

    name: str
    encoding: str
    value: bytes


def _strict_json_loads(raw: bytes, label: str) -> Any:
    """Decode UTF-8 JSON while rejecting duplicate keys and non-finite values."""

    def object_from_pairs(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
        result: dict[str, Any] = {}
        for key, value in pairs:
            if key in result:
                raise AuditInputError(f"{label} contains duplicate key {key!r}")
            result[key] = value
        return result

    def reject_constant(value: str) -> Any:
        raise AuditInputError(f"{label} contains non-JSON constant {value}")

    try:
        text = raw.decode("utf-8")
    except UnicodeError as error:
        raise AuditInputError(f"{label} is not UTF-8: {error}") from error
    try:
        return json.loads(
            text,
            object_pairs_hook=object_from_pairs,
            parse_constant=reject_constant,
        )
    except json.JSONDecodeError as error:
        raise AuditInputError(f"{label} is not valid JSON: {error}") from error


def _open_regular_nofollow(path: Path, label: str) -> tuple[int, os.stat_result]:
    flags = os.O_RDONLY | getattr(os, "O_CLOEXEC", 0)
    if hasattr(os, "O_NOFOLLOW"):
        flags |= os.O_NOFOLLOW
    try:
        descriptor = os.open(path, flags)
    except OSError as error:
        raise AuditInputError(
            f"{label} must be a readable regular non-symlink file"
        ) from error
    metadata = os.fstat(descriptor)
    if not stat.S_ISREG(metadata.st_mode):
        os.close(descriptor)
        raise AuditInputError(f"{label} must be a regular file")
    return descriptor, metadata


def _stable_metadata(before: os.stat_result, after: os.stat_result) -> bool:
    fields = ("st_dev", "st_ino", "st_size", "st_mtime_ns", "st_ctime_ns")
    return all(getattr(before, field) == getattr(after, field) for field in fields)


def _read_regular_file(path: Path, label: str, limit: int) -> bytes:
    descriptor, before = _open_regular_nofollow(path, label)
    if before.st_size > limit:
        os.close(descriptor)
        raise AuditInputError(f"{label} exceeds the bounded file size")
    try:
        with os.fdopen(descriptor, "rb", closefd=False) as stream:
            raw = stream.read(limit + 1)
        after = os.fstat(descriptor)
    finally:
        os.close(descriptor)
    if len(raw) > limit or len(raw) != before.st_size:
        raise AuditInputError(f"{label} exceeds or changed across its bounded read")
    if not _stable_metadata(before, after):
        raise AuditInputError(f"{label} changed while it was read")
    return raw


@lru_cache(maxsize=1)
def _account_id_decoder() -> Any | None:
    """Load the dependency-free canonical-I105 codec without importing the SDK."""

    module_path = (
        Path(__file__).resolve().parents[1]
        / "python"
        / "iroha_torii_client"
        / "account_id_commitment.py"
    )
    if not module_path.is_file() or module_path.is_symlink():
        return None
    spec = importlib.util.spec_from_file_location(
        "_private_settlement_leakage_account_id", module_path
    )
    if spec is None or spec.loader is None:
        return None
    module = importlib.util.module_from_spec(spec)
    sys.modules.setdefault(spec.name, module)
    spec.loader.exec_module(module)
    return lambda text: module.AccountIdBytes.from_i105(text)[1].bytes


def _decode_base58(value: str) -> bytes:
    number = 0
    try:
        for character in value:
            number = number * 58 + ASSET_ADDRESS_ALPHABET.index(character)
    except ValueError as error:
        raise AuditInputError("asset identifier canary is not Base58") from error
    payload = b"" if number == 0 else number.to_bytes((number.bit_length() + 7) // 8, "big")
    leading = len(value) - len(value.lstrip("1"))
    return b"\x00" * leading + payload


def _encode_base58(value: bytes) -> str:
    """Encode bytes with the canonical Bitcoin Base58 alphabet."""

    number = int.from_bytes(value, "big")
    encoded = ""
    while number:
        number, remainder = divmod(number, 58)
        encoded = ASSET_ADDRESS_ALPHABET[remainder] + encoded
    leading = len(value) - len(value.lstrip(b"\x00"))
    return "1" * leading + encoded


def _protocol_identifier_variants(name: str, value: str) -> list[EncodedCanary]:
    """Expand canonical identifiers into the binary forms persisted by Norito."""

    variants: list[EncodedCanary] = []
    if name.startswith("account_id"):
        decoder = _account_id_decoder()
        if decoder is None:
            raise AuditInputError(
                "canonical AccountId decoder is unavailable for an account_id canary"
            )
        try:
            canonical = decoder(value)
        except (TypeError, ValueError) as error:
            raise AuditInputError(
                f"account identifier canary {name!r} is not canonical I105"
            ) from error
        if not canonical:
            raise AuditInputError(
                f"account identifier canary {name!r} decoded to an empty payload"
            )
        variants.append(EncodedCanary(name, "canonical_account_bytes", canonical))
        # JSON and text surfaces print the same bytes as `0x`-prefixed lowercase hex
        # (`AccountAddress::canonical_hex`).
        variants.append(
            EncodedCanary(
                name,
                "canonical_account_hex",
                b"0x" + canonical.hex().encode("ascii"),
            )
        )
    if name.startswith("asset_id"):
        try:
            payload = _decode_base58(value)
        except AuditInputError as error:
            raise AuditInputError(
                f"asset identifier canary {name!r} is not canonical Base58"
            ) from error
        # AssetDefinitionId addresses are version || UUIDv4 || checksum. Norito
        # stores the UUID bytes while text and packet boundaries may retain the
        # complete address payload. The Rust request builder performs the full
        # BLAKE3 checksum check before a campaign starts; this dependency-free
        # scanner independently enforces the wire length, version, canonical
        # Base58 spelling, and UUIDv4 version/variant bits.
        uuid = payload[1:17] if len(payload) == 21 else b""
        if (
            len(payload) != 21
            or payload[0] != 1
            or _encode_base58(payload) != value
            or not uuid
            or uuid[6] >> 4 != 0b0100
            or uuid[8] & 0b1100_0000 != 0b1000_0000
        ):
            raise AuditInputError(
                f"asset identifier canary {name!r} is not a canonical V1 UUIDv4 address"
            )
        variants.extend(
            (
                EncodedCanary(name, "asset_address_payload", payload),
                EncodedCanary(name, "asset_uuid_bytes", uuid),
            )
        )
    return variants


def _leb128(value: int) -> bytes:
    encoded = bytearray()
    while True:
        byte = value & 0x7F
        value >>= 7
        if value:
            encoded.append(byte | 0x80)
        else:
            encoded.append(byte)
            return bytes(encoded)


def _text_variants(name: str, value: str) -> list[EncodedCanary]:
    raw = value.encode("utf-8")
    variants = {
        "utf8": raw,
        "utf16le": value.encode("utf-16le"),
        "utf16be": value.encode("utf-16be"),
        "hex_lower": raw.hex().encode("ascii"),
        "hex_upper": raw.hex().upper().encode("ascii"),
        "base64": base64.b64encode(raw),
        "base64url": base64.urlsafe_b64encode(raw).rstrip(b"="),
        "url_percent": quote(value, safe="").encode("ascii"),
        "json_string": json.dumps(value, ensure_ascii=True).encode("ascii"),
    }
    result = [
        EncodedCanary(name, encoding, encoded)
        for encoding, encoded in variants.items()
        if encoded
    ]
    result.extend(_protocol_identifier_variants(name, value))
    return result


def _integer_variants(name: str, value: int) -> list[EncodedCanary]:
    if value < 0:
        raise AuditInputError(f"integer canary {name!r} must be non-negative")
    variants: dict[str, bytes] = {
        "decimal": str(value).encode("ascii"),
        "decimal_json_string": json.dumps(str(value)).encode("ascii"),
        "hex_lower": format(value, "x").encode("ascii"),
        "hex_upper": format(value, "X").encode("ascii"),
        "leb128": _leb128(value),
    }
    for width in (2, 4, 8, 16, 32):
        if value < 1 << (width * 8):
            variants[f"u{width * 8}_le"] = value.to_bytes(width, "little")
            variants[f"u{width * 8}_be"] = value.to_bytes(width, "big")
    return [
        EncodedCanary(name, encoding, encoded) for encoding, encoded in variants.items()
    ]


def _binary_variants(name: str, value: bytes) -> list[EncodedCanary]:
    if not value:
        raise AuditInputError(f"binary canary {name!r} must not be empty")
    return [
        EncodedCanary(name, "raw", value),
        EncodedCanary(name, "hex_lower", value.hex().encode("ascii")),
        EncodedCanary(name, "hex_upper", value.hex().upper().encode("ascii")),
        EncodedCanary(name, "base64", base64.b64encode(value)),
        EncodedCanary(name, "base64url", base64.urlsafe_b64encode(value).rstrip(b"=")),
    ]


def load_canaries(path: Path) -> list[EncodedCanary]:
    """Load and expand the versioned canary manifest."""

    document = _strict_json_loads(
        _read_regular_file(path, "canary manifest", MAX_MANIFEST_BYTES),
        "canary manifest",
    )
    if not isinstance(document, dict) or document.get("version") != REPORT_VERSION:
        raise AuditInputError("canary manifest version must be 1")
    entries = document.get("canaries")
    if not isinstance(entries, list) or not entries:
        raise AuditInputError("canary manifest must contain a non-empty canaries list")
    names: set[str] = set()
    expanded: list[EncodedCanary] = []
    for index, entry in enumerate(entries):
        if not isinstance(entry, dict):
            raise AuditInputError(f"canaries[{index}] must be an object")
        name = entry.get("name")
        kind = entry.get("kind")
        value = entry.get("value")
        if not isinstance(name, str) or not name or name in names:
            raise AuditInputError(
                f"canaries[{index}].name must be unique and non-empty"
            )
        names.add(name)
        if kind == "text" and isinstance(value, str) and value:
            expanded.extend(_text_variants(name, value))
        elif (
            kind == "integer" and isinstance(value, int) and not isinstance(value, bool)
        ):
            expanded.extend(_integer_variants(name, value))
        elif kind == "binary_base64" and isinstance(value, str):
            try:
                decoded = base64.b64decode(value, validate=True)
            except ValueError as error:
                raise AuditInputError(
                    f"canaries[{index}].value is not canonical base64"
                ) from error
            expanded.extend(_binary_variants(name, decoded))
        else:
            raise AuditInputError(
                f"canaries[{index}] must use text, integer, or binary_base64"
            )
    return expanded


def iter_artifact_files(paths: Sequence[Path]) -> Iterator[Path]:
    """Yield explicit regular files without following symlinks."""

    seen: set[Path] = set()
    for supplied in paths:
        try:
            supplied_metadata = os.lstat(supplied)
        except OSError as error:
            raise AuditInputError(f"artifact path does not exist: {supplied}") from error
        if stat.S_ISLNK(supplied_metadata.st_mode):
            raise AuditInputError(f"artifact path must not be a symlink: {supplied}")
        if stat.S_ISREG(supplied_metadata.st_mode):
            candidates: Iterable[Path] = (supplied,)
        elif stat.S_ISDIR(supplied_metadata.st_mode):
            discovered: list[Path] = []
            for path in supplied.rglob("*"):
                metadata = os.lstat(path)
                if stat.S_ISLNK(metadata.st_mode):
                    raise AuditInputError(f"artifact tree contains a symlink: {path}")
                if stat.S_ISREG(metadata.st_mode):
                    discovered.append(path)
                elif not stat.S_ISDIR(metadata.st_mode):
                    raise AuditInputError(f"artifact tree contains a special file: {path}")
                if len(discovered) > MAX_ARTIFACT_FILES:
                    raise AuditInputError("artifact tree exceeds the file-count bound")
            candidates = discovered
        else:
            raise AuditInputError(
                f"artifact path is not a regular file or directory: {supplied}"
            )
        for candidate in sorted(candidates):
            resolved = candidate.resolve(strict=True)
            if resolved not in seen:
                seen.add(resolved)
                yield resolved


def _artifact_binding(path: Path) -> dict[str, Any]:
    binding, _ = _inspect_file(
        path,
        (),
        chunk_bytes=DEFAULT_CHUNK_BYTES,
        maximum_bytes=DEFAULT_MAX_FILE_BYTES,
    )
    return binding


def _inspect_file(
    path: Path,
    canaries: Sequence[EncodedCanary],
    *,
    chunk_bytes: int,
    maximum_bytes: int,
) -> tuple[dict[str, Any], list[dict[str, Any]]]:
    """Hash and scan one stable descriptor in a single bounded pass."""

    if chunk_bytes <= 0 or maximum_bytes <= 0:
        raise AuditInputError("scan bounds must be positive")
    descriptor, before = _open_regular_nofollow(path, f"artifact {path}")
    if before.st_size > maximum_bytes:
        os.close(descriptor)
        raise AuditInputError(f"artifact exceeds max-file-bytes: {path}")
    max_pattern = max((len(canary.value) for canary in canaries), default=1)
    overlap = max(0, max_pattern - 1)
    tail = b""
    absolute = 0
    digest = hashlib.sha256()
    hits: set[tuple[str, str, int]] = set()
    try:
        with os.fdopen(descriptor, "rb", closefd=False) as stream:
            while chunk := stream.read(chunk_bytes):
                absolute += len(chunk)
                if absolute > maximum_bytes:
                    raise AuditInputError(f"artifact exceeds max-file-bytes: {path}")
                digest.update(chunk)
                window = tail + chunk
                window_start = absolute - len(chunk) - len(tail)
                for canary in canaries:
                    offset = window.find(canary.value)
                    while offset >= 0:
                        absolute_offset = window_start + offset
                        if absolute_offset >= 0:
                            hits.add(
                                (canary.name, canary.encoding, absolute_offset)
                            )
                        offset = window.find(canary.value, offset + 1)
                tail = window[-overlap:] if overlap else b""
        after = os.fstat(descriptor)
    finally:
        os.close(descriptor)
    if absolute != before.st_size or not _stable_metadata(before, after):
        raise AuditInputError(f"artifact changed while it was scanned: {path}")
    return {
        "bytes": absolute,
        "sha256": digest.hexdigest(),
    }, [
        {"canary": name, "encoding": encoding, "offset": offset}
        for name, encoding, offset in sorted(
            hits, key=lambda item: (item[2], item[0], item[1])
        )
    ]


def scan_file(
    path: Path,
    canaries: Sequence[EncodedCanary],
    *,
    chunk_bytes: int = DEFAULT_CHUNK_BYTES,
) -> list[dict[str, Any]]:
    """Return redacted canary hits with stable byte offsets."""

    _, hits = _inspect_file(
        path,
        canaries,
        chunk_bytes=chunk_bytes,
        maximum_bytes=DEFAULT_MAX_FILE_BYTES,
    )
    return hits


def _json_shape(value: Any) -> Any:
    if isinstance(value, dict):
        return {key: _json_shape(value[key]) for key in sorted(value)}
    if isinstance(value, list):
        return [_json_shape(item) for item in value]
    if value is None:
        return "null"
    if isinstance(value, bool):
        return "boolean"
    if isinstance(value, int):
        return "integer"
    if isinstance(value, float):
        return "number"
    if isinstance(value, str):
        return "string"
    raise AuditInputError(f"unsupported JSON value type: {type(value).__name__}")


def _relative_inventory(root: Path) -> dict[str, Path]:
    if root.is_symlink() or not root.is_dir():
        raise AuditInputError(f"differential root must be a real directory: {root}")
    inventory: dict[str, Path] = {}
    for path in root.rglob("*"):
        metadata = os.lstat(path)
        if stat.S_ISLNK(metadata.st_mode):
            raise AuditInputError(f"differential root contains a symlink: {path}")
        if stat.S_ISREG(metadata.st_mode):
            inventory[path.relative_to(root).as_posix()] = path
        elif not stat.S_ISDIR(metadata.st_mode):
            raise AuditInputError(f"differential root contains a special file: {path}")
        if len(inventory) > MAX_ARTIFACT_FILES:
            raise AuditInputError("differential root exceeds the file-count bound")
    return inventory


def compare_capture_roots(
    left: Path, right: Path, max_file_bytes: int
) -> dict[str, Any]:
    """Compare public artifact inventory, byte sizes, and JSON structure."""

    left_files = _relative_inventory(left)
    right_files = _relative_inventory(right)
    left_names = set(left_files)
    right_names = set(right_files)
    common = sorted(left_names & right_names)
    size_mismatches: list[dict[str, Any]] = []
    json_shape_mismatches: list[str] = []
    packet_length_mismatches: list[dict[str, Any]] = []
    for relative in common:
        left_path = left_files[relative]
        right_path = right_files[relative]
        left_size = left_path.stat().st_size
        right_size = right_path.stat().st_size
        if (
            left_size != right_size
            and relative not in RESTRICTED_DIFFERENTIAL_SIZE_EXEMPT
        ):
            size_mismatches.append(
                {"path": relative, "left_bytes": left_size, "right_bytes": right_size}
            )
        if relative.lower().endswith(".json"):
            if left_size > max_file_bytes or right_size > max_file_bytes:
                raise AuditInputError(
                    f"JSON differential file exceeds max-file-bytes: {relative}"
                )
            try:
                left_json = _strict_json_loads(
                    _read_regular_file(left_path, relative, max_file_bytes),
                    f"left differential {relative}",
                )
                right_json = _strict_json_loads(
                    _read_regular_file(right_path, relative, max_file_bytes),
                    f"right differential {relative}",
                )
            except AuditInputError as error:
                raise AuditInputError(
                    f"cannot parse differential JSON file {relative}: {error}"
                ) from error
            if _json_shape(left_json) != _json_shape(right_json):
                json_shape_mismatches.append(relative)
        if relative.lower().endswith(".pcapng"):
            try:
                left_link, left_packets = capture_split._pcapng_packets(left_path)
                right_link, right_packets = capture_split._pcapng_packets(right_path)
            except (
                capture_split.CaptureSplitError,
                capture_split.pcapng.CaptureFormatError,
                OSError,
            ) as error:
                raise AuditInputError(
                    f"cannot replay differential packet capture {relative}: {error}"
                ) from error
            left_lengths = [len(packet) for packet in left_packets]
            right_lengths = [len(packet) for packet in right_packets]
            if left_link != right_link or left_lengths != right_lengths:
                packet_length_mismatches.append(
                    {
                        "path": relative,
                        "left_link_type": left_link,
                        "right_link_type": right_link,
                        "left_packet_lengths": left_lengths,
                        "right_packet_lengths": right_lengths,
                    }
                )
        if relative == "restricted-audit-sources.bin":
            left_rows = restricted_source_archive_shape(left_path)
            right_rows = restricted_source_archive_shape(right_path)
            left_identities = [(surface, path) for surface, path, _size in left_rows]
            right_identities = [(surface, path) for surface, path, _size in right_rows]
            if left_identities != right_identities:
                json_shape_mismatches.append(relative)
            else:
                for (surface, path, left_bytes), (_, _, right_bytes) in zip(
                    left_rows, right_rows
                ):
                    if (
                        surface in RESTRICTED_FIXED_SHAPE_GROUPS
                        and left_bytes != right_bytes
                    ):
                        json_shape_mismatches.append(
                            f"{relative}:{surface}:{path}"
                        )
    return {
        "left_only": sorted(left_names - right_names),
        "right_only": sorted(right_names - left_names),
        "size_mismatches": size_mismatches,
        "json_shape_mismatches": json_shape_mismatches,
        "packet_length_mismatches": packet_length_mismatches,
    }


def restricted_source_archive_shape(path: Path) -> list[tuple[str, str, int]]:
    """Read only canonical source identities and lengths from a restricted archive."""

    rows, _contents = read_restricted_source_archive(path, lambda _surface, _path: False)
    return rows


def read_restricted_source_archive(
    path: Path,
    wanted: Callable[[str, str], bool],
    max_row_bytes: int = DEFAULT_MAX_FILE_BYTES,
) -> tuple[list[tuple[str, str, int]], dict[tuple[str, str], bytes]]:
    """Replay a restricted archive's canonical rows and return the bytes of wanted rows."""

    descriptor, before = _open_regular_nofollow(path, "restricted source archive")
    if before.st_size > DEFAULT_MAX_FILE_BYTES:
        os.close(descriptor)
        raise AuditInputError("restricted source archive exceeds its file-size bound")

    def read_exact(stream: Any, size: int, label: str) -> bytes:
        value = stream.read(size)
        if len(value) != size:
            raise AuditInputError(f"restricted source archive has a truncated {label}")
        return value

    rows: list[tuple[str, str, int]] = []
    contents: dict[tuple[str, str], bytes] = {}
    try:
        with os.fdopen(descriptor, "rb", closefd=False) as stream:
            if read_exact(stream, len(RESTRICTED_SOURCE_DOMAIN_V2), "domain") != RESTRICTED_SOURCE_DOMAIN_V2:
                raise AuditInputError("restricted source archive has the wrong domain")
            count = struct.unpack("<I", read_exact(stream, 4, "count"))[0]
            if count == 0 or count > MAX_ARTIFACT_FILES:
                raise AuditInputError("restricted source archive count is outside its bound")
            previous: tuple[str, str] | None = None
            total = 0
            for index in range(count):
                ordinal, surface_length = struct.unpack(
                    "<IH", read_exact(stream, 6, f"row {index} header")
                )
                if ordinal != index or surface_length == 0 or surface_length > 64:
                    raise AuditInputError("restricted source archive row header is invalid")
                try:
                    surface = read_exact(
                        stream, surface_length, f"row {index} surface"
                    ).decode("ascii")
                except UnicodeError as error:
                    raise AuditInputError("restricted source surface is not ASCII") from error
                if any(not (character.islower() or character == "_") for character in surface):
                    raise AuditInputError("restricted source surface is non-canonical")
                path_length = struct.unpack(
                    "<I", read_exact(stream, 4, f"row {index} path length")
                )[0]
                if path_length == 0 or path_length > 4_096:
                    raise AuditInputError("restricted source path length is outside its bound")
                try:
                    relative = read_exact(
                        stream, path_length, f"row {index} path"
                    ).decode("utf-8")
                except UnicodeError as error:
                    raise AuditInputError("restricted source path is not UTF-8") from error
                parsed = PurePosixPath(relative)
                if (
                    parsed.is_absolute()
                    or parsed.as_posix() != relative
                    or any(part in ("", ".", "..") for part in relative.split("/"))
                ):
                    raise AuditInputError("restricted source path is non-canonical")
                source_bytes = struct.unpack(
                    "<Q", read_exact(stream, 8, f"row {index} source length")
                )[0]
                identity = (surface, relative)
                if source_bytes == 0 or (previous is not None and identity <= previous):
                    raise AuditInputError("restricted source row is empty or out of order")
                previous = identity
                total += source_bytes
                if total > DEFAULT_MAX_TOTAL_BYTES:
                    raise AuditInputError("restricted source archive exceeds its total bound")
                if wanted(surface, relative):
                    if source_bytes > max_row_bytes:
                        raise AuditInputError(
                            f"restricted source row {surface}:{relative} exceeds its read bound"
                        )
                    contents[identity] = read_exact(
                        stream, source_bytes, f"row {index} source"
                    )
                elif stream.seek(source_bytes, os.SEEK_CUR) > before.st_size:
                    raise AuditInputError("restricted source row escapes its archive")
                rows.append((surface, relative, source_bytes))
            if stream.read(1):
                raise AuditInputError("restricted source archive has trailing bytes")
            after = os.fstat(stream.fileno())
    finally:
        os.close(descriptor)
    if not _stable_metadata(before, after):
        raise AuditInputError("restricted source archive changed during shape replay")
    return rows, contents


def _release_runner() -> Any:
    """The release runner, imported lazily: it imports this module at its own load."""

    import private_settlement_release_runner as runner

    return runner


def _storage_path_slots(
    root: str, component: str, path: str, label: str
) -> tuple[str, tuple[str, ...]]:
    slots = _release_runner().leakage_storage_path_slots(root, component, path)
    if slots is None:
        raise AuditInputError(f"{label}.path does not follow its component's declared grammar")
    return slots


def _exact_object(value: Any, fields: frozenset[str], label: str) -> dict[str, Any]:
    if not isinstance(value, dict) or set(value) != fields:
        raise AuditInputError(f"{label} does not hold exactly its declared fields")
    return value


def _typed(value: Any, kinds: tuple[type, ...], label: str) -> Any:
    if isinstance(value, bool) and bool not in kinds:
        raise AuditInputError(f"{label} has the wrong type")
    if not isinstance(value, kinds):
        raise AuditInputError(f"{label} has the wrong type")
    return value


def storage_inventory_structure(raw: bytes, label: str) -> dict[str, Any]:
    """The structural view of one validator's restricted storage inventory.

    Configured root paths compare literally. Each file path must classify under exactly its
    declared component; its writer-defined `{hex64}` slots are separated from a skeleton
    that keeps every other part literally, together with the path's length and its final
    name's length. The slot values are kept only to compare which slots hold equal names
    (`compare_inventory_structure`), never to compare names between runs. Empty, withheld
    and exported files are all counted, and any field outside the declared record fails.
    """

    document = _exact_object(_strict_json_loads(raw, label), STORAGE_INVENTORY_FIELDS, label)
    roots = []
    root_paths: dict[str, tuple[str, str | None]] = {}
    for index, item in enumerate(_typed(document["roots"], (list,), f"{label}.roots")):
        root_label = f"{label}.roots[{index}]"
        root = _exact_object(item, STORAGE_ROOT_FIELDS, root_label)
        path = root["path"]
        if path is not None:
            _typed(path, (str,), f"{root_label}.path")
        entry = (
            _typed(root["id"], (str,), f"{root_label}.id"),
            _typed(root["config_key"], (str,), f"{root_label}.config_key"),
            _typed(root["kind"], (str,), f"{root_label}.kind"),
            path,
            _typed(root["present"], (bool,), f"{root_label}.present"),
        )
        if root_paths.setdefault(entry[0], (entry[2], path)) != (entry[2], path):
            raise AuditInputError(f"{root_label} repeats a storage root")
        roots.append(entry)
    files: Counter[tuple[Any, ...]] = Counter()
    named_files: list[tuple[tuple[Any, ...], tuple[str, ...]]] = []
    dispositions: Counter[tuple[str, str]] = Counter()
    for index, item in enumerate(_typed(document["files"], (list,), f"{label}.files")):
        file_label = f"{label}.files[{index}]"
        record = _exact_object(item, STORAGE_FILE_FIELDS, file_label)
        for field in ("root", "path", "peer_path", "component", "group", "class", "disposition"):
            _typed(record[field], (str,), f"{file_label}.{field}")
        size = _typed(record["bytes"], (int,), f"{file_label}.bytes")
        disposition = record["disposition"]
        if disposition not in STORAGE_DISPOSITIONS or size < 0:
            raise AuditInputError(f"{file_label} has an unknown disposition or size")
        exported = disposition == "exported"
        for field in ("sha256", "archive_path"):
            if (record[field] is None) == exported:
                raise AuditInputError(f"{file_label}.{field} does not follow its disposition")
            if exported:
                _typed(record[field], (str,), f"{file_label}.{field}")
        path = record["path"]
        root_kind, root_path = root_paths.get(record["root"], (None, None))
        if root_path is None:
            raise AuditInputError(f"{file_label} lies below an unlisted or absent root")
        if root_kind == "file" and path.startswith("@file"):
            peer_path = root_path + path[len("@file") :]
        else:
            peer_path = f"{root_path}/{path}"
        if record["peer_path"] != peer_path:
            raise AuditInputError(f"{file_label}.peer_path does not follow from its root")
        skeleton, digests = _storage_path_slots(
            record["root"], record["component"], path, file_label
        )
        attributes = (
            record["root"],
            record["component"],
            record["group"],
            record["class"],
            disposition,
            skeleton,
            len(path.encode("utf-8")),
            len(path.rsplit("/", 1)[-1].encode("utf-8")),
            # Exported sizes are the raw rule's; empty and withheld files keep theirs here.
            None if exported else size,
        )
        files[attributes] += 1
        named_files.append((attributes, digests))
        dispositions[(record["component"], disposition)] += 1
    components = []
    for index, item in enumerate(
        _typed(document["components"], (list,), f"{label}.components")
    ):
        entry = _exact_object(item, STORAGE_COMPONENT_FIELDS, f"{label}.components[{index}]")
        for field in ("id", "group", "class", "requirement"):
            _typed(entry[field], (str,), f"{label}.components[{index}].{field}")
        for field in ("files", "exported"):
            _typed(entry[field], (int,), f"{label}.components[{index}].{field}")
        components.append(tuple(entry[field] for field in sorted(STORAGE_COMPONENT_FIELDS)))
    return {
        "header": (
            _typed(document["version"], (int,), f"{label}.version"),
            _typed(document["peer_index"], (int,), f"{label}.peer_index"),
            _typed(
                document["participant_committee_member"],
                (bool,),
                f"{label}.participant_committee_member",
            ),
        ),
        "roots": roots,
        "files": files,
        "named_files": named_files,
        "dispositions": dispositions,
        "components": components,
    }


def _multiset_examples(counter: Counter[Any]) -> list[Any]:
    return [list(item) for item in sorted(counter.elements(), key=repr)][
        :STRUCTURE_MISMATCH_EXAMPLES
    ]


class _DigestNameGraph:
    """Which digest slots of one validator's files hold the same name.

    A name that fills exactly one slot carries no equality and stays in its file's label;
    every repeated name is a vertex joined to each slot it fills.
    """

    def __init__(self, named_files: Sequence[tuple[tuple[Any, ...], tuple[str, ...]]]) -> None:
        counts = Counter(name for _attributes, names in named_files for name in names)
        self.names = sorted(name for name, count in counts.items() if count > 1)
        index = {name: position for position, name in enumerate(self.names)}
        self.file_labels: list[tuple[Any, ...]] = []
        self.file_slots: list[tuple[tuple[int, int], ...]] = []
        self.name_slots: list[list[tuple[int, int]]] = [[] for _ in self.names]
        for position, (attributes, names) in enumerate(named_files):
            repeated = tuple(
                (slot, index[name]) for slot, name in enumerate(names) if name in index
            )
            for slot, vertex in repeated:
                self.name_slots[vertex].append((slot, position))
            self.file_labels.append(
                (attributes, tuple(name in index for name in names))
            )
            self.file_slots.append(repeated)


def _refine_digest_colours(
    graphs: tuple[_DigestNameGraph, _DigestNameGraph],
    file_colours: list[list[int]],
    name_colours: list[list[int]],
) -> tuple[list[list[int]], list[list[int]]]:
    """Joint colour refinement of both validators' graphs to its stable partition."""

    classes = len({*file_colours[0], *file_colours[1]})
    classes += len({*name_colours[0], *name_colours[1]})
    while True:
        palette: dict[tuple[Any, ...], int] = {}
        next_files = [
            [
                palette.setdefault(
                    (
                        "file",
                        colours[position],
                        tuple((slot, names[vertex]) for slot, vertex in slots),
                    ),
                    len(palette),
                )
                for position, slots in enumerate(graph.file_slots)
            ]
            for graph, colours, names in zip(graphs, file_colours, name_colours)
        ]
        next_names = [
            [
                palette.setdefault(
                    (
                        "name",
                        names[vertex],
                        tuple(sorted((slot, colours[position]) for slot, position in slots)),
                    ),
                    len(palette),
                )
                for vertex, slots in enumerate(graph.name_slots)
            ]
            for graph, colours, names in zip(graphs, file_colours, name_colours)
        ]
        file_colours, name_colours = next_files, next_names
        if len(palette) == classes:
            return file_colours, name_colours
        classes = len(palette)


def digest_name_grouping_matches(
    left: Sequence[tuple[tuple[Any, ...], tuple[str, ...]]],
    right: Sequence[tuple[tuple[Any, ...], tuple[str, ...]]],
    budget: int = STORAGE_GROUPING_REFINEMENT_BUDGET,
) -> bool | None:
    """Whether one bijection of digest names maps the left files exactly onto the right files.

    Each argument lists one validator's files as (value-free attributes, digest-slot names in
    slot order). The renaming is one bijection over all of the validator's slots, so equal
    names within a role, across roles and within one file are all compared, while no name is
    compared between the two runs. Colour refinement with individualization searches for the
    bijection; a bijection that is found is verified exactly. Returns None when `budget`
    refinements did not decide.
    """

    graphs = (_DigestNameGraph(left), _DigestNameGraph(right))
    palette: dict[Any, int] = {}
    file_colours = [
        [palette.setdefault(("file", label), len(palette)) for label in graph.file_labels]
        for graph in graphs
    ]
    name_colours = [
        [palette.setdefault(("name",), len(palette)) for _ in graph.names] for graph in graphs
    ]
    remaining = [budget]

    def verify(name_colours: list[list[int]]) -> bool:
        right_by_colour = {colour: vertex for vertex, colour in enumerate(name_colours[1])}
        renaming = [right_by_colour[colour] for colour in name_colours[0]]
        mapped = Counter(
            (label, tuple((slot, renaming[vertex]) for slot, vertex in slots))
            for label, slots in zip(graphs[0].file_labels, graphs[0].file_slots)
        )
        return mapped == Counter(zip(graphs[1].file_labels, graphs[1].file_slots))

    def search(file_colours: list[list[int]], name_colours: list[list[int]]) -> bool | None:
        if remaining[0] <= 0:
            return None
        remaining[0] -= 1
        file_colours, name_colours = _refine_digest_colours(graphs, file_colours, name_colours)
        if Counter(file_colours[0]) != Counter(file_colours[1]) or Counter(
            name_colours[0]
        ) != Counter(name_colours[1]):
            return False
        members: dict[int, tuple[list[int], list[int]]] = {}
        for side in (0, 1):
            for vertex, colour in enumerate(name_colours[side]):
                members.setdefault(colour, ([], []))[side].append(vertex)
        ambiguous = sorted(
            (len(left_members), colour)
            for colour, (left_members, _right_members) in members.items()
            if len(left_members) > 1
        )
        if not ambiguous:
            return verify(name_colours)
        left_members, right_members = members[ambiguous[0][1]]
        fresh = 1 + max([*file_colours[0], *file_colours[1], *name_colours[0], *name_colours[1]])
        undecided = False
        for candidate in right_members:
            individualized = [list(name_colours[0]), list(name_colours[1])]
            individualized[0][left_members[0]] = fresh
            individualized[1][candidate] = fresh
            outcome = search(file_colours, individualized)
            if outcome:
                return True
            undecided = undecided or outcome is None
        return None if undecided else False

    return search(file_colours, name_colours)


def _digest_role_multiplicities(
    named_files: Sequence[tuple[tuple[Any, ...], tuple[str, ...]]],
) -> dict[tuple[Any, ...], list[int]]:
    """Per role (root, component, skeleton, slot), how many slots each distinct name fills."""

    roles: dict[tuple[Any, ...], Counter[str]] = {}
    for attributes, names in named_files:
        for slot, name in enumerate(names):
            role = (attributes[0], attributes[1], attributes[5], slot)
            roles.setdefault(role, Counter())[name] += 1
    return {role: sorted(counter.values()) for role, counter in roles.items()}


def compare_inventory_structure(
    left: dict[str, bytes], right: dict[str, bytes]
) -> dict[str, Any]:
    """Decision 2(ii): compare the validators' storage inventories structurally.

    Per validator: header, literal roots, component summaries and dispositions; the multiset
    of value-free file attributes; and, when those agree, the equality partition of the
    writer-defined digest names up to one consistent renaming.
    """

    mismatches: list[dict[str, Any]] = []
    if sorted(left) != sorted(right) or not left:
        mismatches.append(
            {
                "part": "peers",
                "left": sorted(left),
                "right": sorted(right),
            }
        )
    for peer in sorted(set(left) & set(right)):
        left_view = storage_inventory_structure(left[peer], f"left {peer}")
        right_view = storage_inventory_structure(right[peer], f"right {peer}")
        for part in ("header", "roots", "components"):
            if left_view[part] != right_view[part]:
                mismatches.append({"peer": peer, "part": part})
        if left_view["dispositions"] != right_view["dispositions"]:
            mismatches.append(
                {
                    "peer": peer,
                    "part": "disposition_counts",
                    "left_only": _multiset_examples(
                        left_view["dispositions"] - right_view["dispositions"]
                    ),
                    "right_only": _multiset_examples(
                        right_view["dispositions"] - left_view["dispositions"]
                    ),
                }
            )
        if left_view["files"] != right_view["files"]:
            left_only = left_view["files"] - right_view["files"]
            right_only = right_view["files"] - left_view["files"]
            mismatches.append(
                {
                    "peer": peer,
                    "part": "files",
                    "left_only_count": sum(left_only.values()),
                    "right_only_count": sum(right_only.values()),
                    "left_only": _multiset_examples(left_only),
                    "right_only": _multiset_examples(right_only),
                }
            )
            continue
        grouping = digest_name_grouping_matches(
            left_view["named_files"], right_view["named_files"]
        )
        if grouping is not True:
            left_roles = _digest_role_multiplicities(left_view["named_files"])
            right_roles = _digest_role_multiplicities(right_view["named_files"])
            roles = sorted(
                (role for role in set(left_roles) | set(right_roles)
                 if left_roles.get(role) != right_roles.get(role)),
                key=repr,
            )
            mismatches.append(
                {
                    "peer": peer,
                    "part": "name_grouping",
                    "decided": grouping is not None,
                    "roles": [
                        {
                            "role": list(role),
                            "left_multiplicities": left_roles.get(role, []),
                            "right_multiplicities": right_roles.get(role, []),
                        }
                        for role in roles[:STRUCTURE_MISMATCH_EXAMPLES]
                    ],
                }
            )
    return {"passed": not mismatches, "mismatches": mismatches}


# Decision 2(i): the settlement carrier's shape. The harness records the carrier's encoded
# lengths, fixed slots, signer counts and position in the restricted `carrier_shape` row; the
# public block wire gives the carrier block's transaction count and each transaction's
# schema-checked field lengths.
CARRIER_SHAPE_SURFACE = "carrier_shape"
BLOCK_WIRE_MAGIC = b"APSBLK1\0"
BLOCK_WIRE_VERSION = 1
NORITO_HEADER_MAGIC = b"NRT0"
NORITO_HEADER_BYTES = 40
# The canonical block wire's Norito header: version 0.0, no compression, and only the
# compact-length layout flag.
NORITO_COMPACT_LEN_FLAGS = 0x02
_OPAQUE = "opaque"


def _fixed_field(width: int) -> tuple[str, int]:
    return ("fixed", width)


def _option_field(inner: Any) -> tuple[str, Any]:
    return ("option", inner)


def _struct_fields(*fields: tuple[str, Any]) -> tuple[str, tuple[tuple[str, Any], ...]]:
    return ("struct", fields)


# `SignedTransaction` as an external entrypoint of the block wire carries it
# (`crates/iroha_data_model/src/transaction/signed.rs`). Every struct field is length-prefixed;
# an `Option` is one tag byte, followed for `Some` by one length-prefixed body. Opaque fields
# are checked only for their framing and keep their lengths.
CARRIER_TRANSACTION_LAYOUT = _struct_fields(
    ("signature", _struct_fields(("signature", _OPAQUE))),
    (
        "payload",
        _struct_fields(
            ("domain", _OPAQUE),
            ("authority", _OPAQUE),
            ("creation_time_ms", _fixed_field(8)),
            ("instructions", _OPAQUE),
            ("time_to_live_ms", _option_field(_fixed_field(8))),
            ("nonce", _option_field(_fixed_field(4))),
            ("fee_payment", _OPAQUE),
            ("metadata", _OPAQUE),
            ("attachments", _option_field(_OPAQUE)),
        ),
    ),
    ("multisig_signatures", _option_field(_OPAQUE)),
    # SignedTransaction carries this field outside the signed payload. The
    # structural comparison covers its framing and length (Decision 2(i)).
    ("authority_witness", _OPAQUE),
)


def _leb128_at(data: bytes, offset: int, end: int) -> tuple[int, int]:
    value = 0
    shift = 0
    while True:
        if offset >= end or shift > 63:
            raise AuditInputError("block wire has a truncated or oversized length prefix")
        byte = data[offset]
        offset += 1
        value |= (byte & 0x7F) << shift
        shift += 7
        if byte < 0x80:
            return value, offset


def _norito_fields(data: bytes, start: int, end: int) -> list[tuple[int, int]]:
    """Length-prefixed struct fields filling exactly `data[start:end]`."""

    fields = []
    offset = start
    while offset < end:
        length, body = _leb128_at(data, offset, end)
        if body + length > end:
            raise AuditInputError("block wire field escapes its record")
        fields.append((body, length))
        offset = body + length
    return fields


def _carrier_layout_shape(
    data: bytes, start: int, end: int, layout: Any, path: str
) -> list[int]:
    """Check `data[start:end]` against one layout node; return its nested shape.

    A struct's shape is its field lengths and an option's is its tag followed, for `Some`,
    by its body's length. Opaque and fixed fields have no nested shape. Anything that does
    not decode as its layout fails.
    """

    if layout == _OPAQUE:
        return []
    kind = layout[0]
    if kind == "fixed":
        if end - start != layout[1]:
            raise AuditInputError(f"carrier transaction {path} is not {layout[1]} bytes")
        return []
    if kind == "option":
        if end <= start or data[start] not in (0, 1):
            raise AuditInputError(f"carrier transaction {path} has no option tag")
        if data[start] == 0:
            if end - start != 1:
                raise AuditInputError(f"carrier transaction {path} is None with a body")
            return [0]
        fields = _norito_fields(data, start + 1, end)
        if len(fields) != 1:
            raise AuditInputError(f"carrier transaction {path} is not one optional body")
        body_at, body_length = fields[0]
        _carrier_layout_shape(data, body_at, body_at + body_length, layout[1], path)
        return [1, body_length]
    fields = _norito_fields(data, start, end)
    if len(fields) != len(layout[1]):
        raise AuditInputError(
            f"carrier transaction {path} does not hold exactly its {len(layout[1])} fields"
        )
    for (name, node), (at, length) in zip(layout[1], fields):
        _carrier_layout_shape(data, at, at + length, node, f"{path}.{name}")
    return [length for _at, length in fields]


def carrier_block_wire_shape(path: Path) -> dict[str, Any]:
    """Transaction count and per-transaction field lengths of the public carrier block."""

    raw = _read_regular_file(path, "carrier block wire", DEFAULT_MAX_FILE_BYTES)
    if len(raw) < 20 or raw[:8] != BLOCK_WIRE_MAGIC or int.from_bytes(raw[8:12], "little") != 1:
        raise AuditInputError("carrier block wire has the wrong frame")
    wire = raw[20:]
    if len(wire) != int.from_bytes(raw[12:20], "little") or len(wire) < 1 + NORITO_HEADER_BYTES:
        raise AuditInputError("carrier block wire frame length is false")
    header = wire[1 : 1 + NORITO_HEADER_BYTES]
    payload = wire[1 + NORITO_HEADER_BYTES :]
    if (
        wire[0] != BLOCK_WIRE_VERSION
        or header[:4] != NORITO_HEADER_MAGIC
        or header[4:6] != b"\0\0"
        or header[22] != 0
        or header[39] != NORITO_COMPACT_LEN_FLAGS
        or int.from_bytes(header[23:31], "little") != len(payload)
    ):
        raise AuditInputError("carrier block wire has a false version or Norito header")
    top = _norito_fields(payload, 0, len(payload))
    if len(top) != 4:
        raise AuditInputError("carrier block is not a four-field signed block")
    signatures_at, signatures_length = top[0]
    if signatures_length < 8:
        raise AuditInputError("carrier block signatures are truncated")
    body_at, body_length = top[1]
    body = _norito_fields(payload, body_at, body_at + body_length)
    if len(body) < 2 or body[1][1] < 8:
        raise AuditInputError("carrier block payload has no entrypoint list")
    entry_at, entry_length = body[1]
    entrypoint_count = int.from_bytes(payload[entry_at : entry_at + 8], "little")
    entrypoints = _norito_fields(payload, entry_at + 8, entry_at + entry_length)
    if len(entrypoints) != entrypoint_count:
        raise AuditInputError("carrier block entrypoint count is false")
    transactions = []
    for at, length in entrypoints:
        if length < 5 or payload[at : at + 4] != b"\0\0\0\0":
            raise AuditInputError("carrier block entrypoint is not an external transaction")
        transaction_length, transaction_at = _leb128_at(payload, at + 4, at + length)
        if transaction_at + transaction_length != at + length:
            raise AuditInputError("carrier block transaction does not fill its entrypoint")
        fields = _norito_fields(payload, transaction_at, transaction_at + transaction_length)
        _carrier_layout_shape(
            payload,
            transaction_at,
            transaction_at + transaction_length,
            CARRIER_TRANSACTION_LAYOUT,
            "transaction",
        )
        transactions.append(
            {
                "entrypoint_bytes": length,
                "transaction_bytes": transaction_length,
                "field_bytes": [size for _at, size in fields],
                "nested_field_bytes": [
                    _carrier_layout_shape(payload, field_at, field_at + size, node, name)
                    for (name, node), (field_at, size) in zip(
                        CARRIER_TRANSACTION_LAYOUT[1], fields
                    )
                ],
            }
        )
    return {
        "block_signature_count": int.from_bytes(
            payload[signatures_at : signatures_at + 8], "little"
        ),
        "block_transaction_count": entrypoint_count,
        "transactions": transactions,
    }


def _json_leaf_paths(value: Any, path: str = "$") -> dict[str, Any]:
    if isinstance(value, dict):
        leaves = {f"{path}": ("object", sorted(value))}
        for key in sorted(value):
            leaves.update(_json_leaf_paths(value[key], f"{path}.{key}"))
        return leaves
    if isinstance(value, list):
        leaves = {f"{path}": ("list", len(value))}
        for index, item in enumerate(value):
            leaves.update(_json_leaf_paths(item, f"{path}[{index}]"))
        return leaves
    return {path: value}


def _differing_paths(left: Any, right: Any) -> list[str]:
    left_leaves = _json_leaf_paths(left)
    right_leaves = _json_leaf_paths(right)
    return sorted(
        path
        for path in set(left_leaves) | set(right_leaves)
        if left_leaves.get(path) != right_leaves.get(path)
    )


def _validated_carrier_record(raw: bytes | None, side: str) -> dict[str, Any]:
    """One side's carrier-shape record under the release runner's exact typed layout."""

    if raw is None:
        raise AuditInputError(f"{side} side has no carrier shape record")
    runner = _release_runner()
    try:
        return runner.validate_leakage_carrier_shape_record(raw, runner.PRIMARY_PARTICIPANTS)
    except runner.RunnerError as error:
        raise AuditInputError(f"{side} carrier shape record is malformed: {error}") from error


def compare_carrier_shape(
    left_record: bytes | None,
    right_record: bytes | None,
    left_wire: dict[str, Any],
    right_wire: dict[str, Any],
) -> dict[str, Any]:
    """Decision 2(i): equal carrier encodings, slots, signer counts and block transaction count.

    Each record must hold the release runner's exact layout, and its transaction count and
    carrier transaction size must agree with its own side's wire at the recorded ordinal.
    """

    mismatches: list[dict[str, Any]] = []
    records = [
        _validated_carrier_record(left_record, "left"),
        _validated_carrier_record(right_record, "right"),
    ]
    differing = _differing_paths(records[0], records[1])
    if differing:
        mismatches.append({"part": "recorded", "fields": differing})
    differing = _differing_paths(left_wire, right_wire)
    if differing:
        mismatches.append({"part": "block_wire", "fields": differing})
    for side, record, wire in (
        ("left", records[0], left_wire),
        ("right", records[1], right_wire),
    ):
        fields = []
        if record["block_transaction_count"] != wire["block_transaction_count"]:
            fields.append("block_transaction_count")
        ordinal = record["carrier_transaction_ordinal"]
        if ordinal >= len(wire["transactions"]):
            fields.append("carrier_transaction_ordinal")
        elif wire["transactions"][ordinal]["transaction_bytes"] != record[
            "transaction_encoded_bytes"
        ]:
            fields.append("transaction_encoded_bytes")
        if fields:
            mismatches.append({"part": "consistency", "side": side, "fields": fields})
    return {"passed": not mismatches, "block_wire": left_wire, "mismatches": mismatches}


# Decision 2(iii): the four settlement subtrees of every snapshot generation, decoded by an
# explicit schema. Fixed-width fields must hold their canonical absolute width and form
# (digest newtypes, BLS signatures and keys, hash literals, tree hexes); variable strings
# compare by UTF-8 length, integers by decimal length, variable byte lists and lists by
# count; anything outside the schema fails.
SETTLEMENT_STATE_SUBTREES = (
    "private_settlement_pools",
    "private_settlement_outputs",
    "private_settlement_staged_locks",
    "private_settlement_receipts",
)
# The other four of today's eight settlement tables (`crates/iroha_core/src/state/tiered.rs`,
# `tiered_segment_table!`) have raw-only content coverage: only the raw size rule and the
# inventory structure cover them. A world holding any other settlement table fails, so a
# future table cannot acquire coverage by implication.
SETTLEMENT_STATE_RAW_ONLY_TABLES = (
    "private_settlement_governance",
    "private_settlement_roots",
    "private_settlement_nullifiers",
    "private_settlement_aborts",
)
# The governed successor `iroha.private_settlement.padding.v1` installs one more table. Its
# comparison is named before a campaign and requires all nine tables; the baseline still
# requires exactly eight. Neither schema accepts the other's snapshots.
SETTLEMENT_PADDING_TABLE = "private_settlement_padding"
SETTLEMENT_STATE_BASELINE = "baseline-v1"
SETTLEMENT_STATE_PADDING = "padding-v1"
SETTLEMENT_STATE_SCHEMAS = {
    SETTLEMENT_STATE_BASELINE: frozenset(
        {*SETTLEMENT_STATE_SUBTREES, *SETTLEMENT_STATE_RAW_ONLY_TABLES}
    ),
    SETTLEMENT_STATE_PADDING: frozenset(
        {*SETTLEMENT_STATE_SUBTREES, *SETTLEMENT_STATE_RAW_ONLY_TABLES, SETTLEMENT_PADDING_TABLE}
    ),
}
_STR, _INT, _NULL, _BYTES = "str", "int", "null", "bytes"
# `PRIVATE_SETTLEMENT_BLS_BYTES_V1` (`crates/iroha_data_model/src/nexus/private_settlement.rs`).
PRIVATE_SETTLEMENT_BLS_BYTES = 96
_CANONICAL_STRINGS = {
    # A checksummed Iroha hash literal.
    "hash_literal": re.compile(r"hash:[0-9A-F]{64}#[0-9A-F]{4}"),
    # A frontier node of the pool's note tree.
    "tree_hex": re.compile(r"[0-9A-F]{64}"),
    # A BLS-normal validator public key as its multihash string.
    "bls_public_key": re.compile(r"ea0130[0-9A-F]{96}"),
}


def _list_of(item: Any) -> tuple[str, Any]:
    return ("list", item)


def _optional(item: Any) -> tuple[str, Any]:
    return ("optional", item)


def _fixed_bytes(width: int) -> tuple[str, int]:
    return ("fixed_bytes", width)


def _exactly(count: int, item: Any) -> tuple[str, int, Any]:
    return ("exactly", count, item)


def _canonical(form: str) -> tuple[str, str]:
    return ("canonical", form)


_HASH = _canonical("hash_literal")
_TREE_HEX = _canonical("tree_hex")
_BLS = _fixed_bytes(PRIVATE_SETTLEMENT_BLS_BYTES)
_ROUTE = {"dataspace_id": _INT, "lane_id": _INT, "lane_incarnation": _HASH}
# A 32-byte privacy digest newtype (`define_privacy_digest!`): one byte array in a list.
_FIXED = _exactly(1, _fixed_bytes(32))
_ENCRYPTED_OUTPUT = {
    "recipient": _FIXED,
    "ephemeral_public_key": _FIXED,
    "commitment": _FIXED,
    "ciphertext": _STR,
}
_DELTA = {
    "account_batch_digest": _optional(_HASH),
    "version": _INT,
    "bundle_id": _HASH,
    "leg_ordinal": _INT,
    "route": _ROUTE,
    "pool_id": _FIXED,
    "asset_binding_commitment": _HASH,
    "anchor_root": _FIXED,
    "anchor_epoch": _INT,
    "nullifiers": _list_of(_FIXED),
    "output_commitments": _list_of(_FIXED),
    "encrypted_outputs": _list_of(_ENCRYPTED_OUTPUT),
    "statement_digest": _HASH,
    "proof_digest": _HASH,
    "capsule_digest": _HASH,
    "audit_policy_digest": _HASH,
    "audit_key_epoch": _INT,
}
_CERTIFICATE = {
    "body": {
        "phase": {"phase": _STR, "value": _NULL},
        "network_id": _HASH,
        "bundle_id": _HASH,
        "manifest_digest": _HASH,
        "prepared_bundle_digest": _HASH,
        "delta_digest": _HASH,
        "authority_digest": _HASH,
        "leg_ordinal": _INT,
        "route": _ROUTE,
        "authority_context_height": _INT,
        "expiry_height": _INT,
    },
    "authority_catalog_index": _INT,
    "signers_bitmap": _INT,
    "aggregate_signature": _BLS,
}
_CATALOG = {
    "rosters": _list_of(
        {
            "validator_set_hash": _HASH,
            "validators": _list_of(_canonical("bls_public_key")),
            "validator_pops": _list_of(_BLS),
        }
    ),
    "leg_roster_indices": _BYTES,
}
_MANIFEST = {
    "version": _INT,
    "network_id": _HASH,
    "bundle_id": _HASH,
    "authority_context_height": _INT,
    "expiry_height": _INT,
    "sponsor": _STR,
    # The pinned leakage workload's proof_manifest uses the single-key
    # ALICE_ID. Norito requires an explicit null for this sponsor in both
    # the registered Prepare barrier and the final receipt.
    "sponsor_policy": _NULL,
    "legs": _list_of(
        {
            "ordinal": _INT,
            "route": _ROUTE,
            "pool_id": _FIXED,
            "asset_binding_commitment": _HASH,
            "audit_policy_digest": _HASH,
            "availability_certificate_digest": _HASH,
            "delta_digest": _HASH,
            "payload_digest": _HASH,
        }
    ),
    "public_fee_intent": {
        "payer": _STR,
        "value": {
            "charge_limits": _list_of(
                {
                    "asset_definition_id": _STR,
                    "kind": {"kind": _STR, "value": _NULL},
                    "max_amount": _STR,
                }
            ),
            "gas_limit": _optional(_INT),
        },
    },
    "fee_intent_digest": _HASH,
    "reimbursement_leg_ordinal": _INT,
    "reimbursement_terms_commitment": _HASH,
}
_SETTLEMENT_ROW_SCHEMAS: dict[str, Any] = {
    "private_settlement_pools": {
        "version": _INT,
        "route": _ROUTE,
        "pool_id": _FIXED,
        "restricted_pool_policy_digest": _HASH,
        "epoch": _INT,
        "root": _FIXED,
        "leaf": _TREE_HEX,
        "ommers": _list_of(_TREE_HEX),
        "tree_size": _INT,
    },
    "private_settlement_outputs": {
        "reference": {
            "bundle_id": _HASH,
            "receipt_digest": _HASH,
            "leg_ordinal": _INT,
            "finalized_height": _INT,
        },
        "encrypted_output": _ENCRYPTED_OUTPUT,
    },
    "private_settlement_receipts": {
        "version": _INT,
        "manifest": _MANIFEST,
        "authority_catalog": _CATALOG,
        "legs": _list_of({"delta": _DELTA, "prepare": _CERTIFICATE, "commit": _CERTIFICATE}),
        "finalized_height": _INT,
    },
}
# `PrivateSettlementPaddingRevisionV1` (`nexus/private_settlement/padding.rs`).
_PADDING_REVISION = {
    "governance": {
        "audit_policy_digest": _HASH,
        "audit_key_epoch": _INT,
        "lifecycle": {
            "governance_revision": _INT,
            "activation_height": _INT,
            "retirement_height": _optional(_INT),
        },
        "governance_digest": _HASH,
    },
    "capsule_padding": {"padding": _STR, "value": _NULL},
}
_CAPSULE_PADDING_CLASSES = ("ki_b4", "ki_b16", "ki_b64", "ki_b256")
_STAGED_LOCK_RECORDS = {
    "Bundle": {
        "barrier": {
            "version": _INT,
            "manifest": _MANIFEST,
            "authority_catalog": _CATALOG,
            "deltas": _list_of(_DELTA),
            "prepare_certificates": _list_of(_CERTIFICATE),
            "prepared_bundle_digest": _HASH,
        },
        "registered_at_height": _INT,
        # EscrowId writes its inner hash as a scalar, in debit order.
        "pinned_locks": _list_of(_HASH),
    },
    "Resource": {"bundle_id": _HASH, "prepared_bundle_digest": _HASH, "leg_ordinal": _INT},
}
# `PrivateSettlementStagedLockKeyV1` discriminants, in declaration order
# (`crates/iroha_core/src/private_settlement/global_state.rs:130`).
_STAGED_LOCK_KEY_VARIANTS = ("Bundle", "Nullifier", "Output", "Recipient", "AccountLock")
# Map keys: Norito-framed keys in uppercase hex, and receipt keys as a checksummed hash literal.
_STATE_KEY = re.compile(r"(?:[0-9A-F]{2})+")
_RECEIPT_KEY = re.compile(r"hash:[0-9A-F]{64}#[0-9A-F]{4}")


def _state_signature(value: Any, schema: Any, path: str, out: list[tuple[str, str, int]]) -> None:
    """Append the structural signature of one decoded value; anything unrecognised fails."""

    if schema == _STR:
        if not isinstance(value, str):
            raise AuditInputError(f"settlement state {path} is not a string")
        out.append((path, "s", len(value.encode("utf-8"))))
    elif schema == _INT:
        if isinstance(value, bool) or not isinstance(value, int):
            raise AuditInputError(f"settlement state {path} is not an integer")
        out.append((path, "i", len(str(value))))
    elif schema == _NULL:
        if value is not None:
            raise AuditInputError(f"settlement state {path} is not null")
        out.append((path, "n", 0))
    elif schema == _BYTES or (isinstance(schema, tuple) and schema[0] == "fixed_bytes"):
        if not isinstance(value, list) or any(
            isinstance(item, bool) or not isinstance(item, int) or not 0 <= item <= 255
            for item in value
        ):
            raise AuditInputError(f"settlement state {path} is not a byte array")
        if schema != _BYTES and len(value) != schema[1]:
            raise AuditInputError(f"settlement state {path} is not {schema[1]} bytes")
        out.append((path, "b", len(value)))
    elif isinstance(schema, tuple) and schema[0] == "canonical":
        if not isinstance(value, str) or _CANONICAL_STRINGS[schema[1]].fullmatch(value) is None:
            raise AuditInputError(f"settlement state {path} is not a canonical {schema[1]}")
        out.append((path, "s", len(value)))
    elif isinstance(schema, tuple) and schema[0] == "exactly":
        if not isinstance(value, list) or len(value) != schema[1]:
            raise AuditInputError(f"settlement state {path} does not hold exactly {schema[1]}")
        out.append((path, "l", len(value)))
        for index, item in enumerate(value):
            _state_signature(item, schema[2], f"{path}[{index}]", out)
    elif isinstance(schema, tuple) and schema[0] == "list":
        if not isinstance(value, list):
            raise AuditInputError(f"settlement state {path} is not a list")
        out.append((path, "l", len(value)))
        for index, item in enumerate(value):
            _state_signature(item, schema[1], f"{path}[{index}]", out)
    elif isinstance(schema, tuple) and schema[0] == "optional":
        out.append((path, "o", 0 if value is None else 1))
        if value is not None:
            _state_signature(value, schema[1], path, out)
    elif isinstance(schema, dict):
        if not isinstance(value, dict) or set(value) != set(schema):
            raise AuditInputError(f"settlement state {path} does not hold exactly its fields")
        for field, field_schema in schema.items():
            _state_signature(value[field], field_schema, f"{path}.{field}", out)
    else:  # pragma: no cover - schema construction error
        raise AuditInputError(f"settlement state schema at {path} is malformed")


def _staged_lock_variant(key: str) -> str:
    if len(key) < 88:
        raise AuditInputError("staged lock key is too short to hold its discriminant")
    discriminant = int.from_bytes(bytes.fromhex(key[80:88]), "little")
    if discriminant >= len(_STAGED_LOCK_KEY_VARIANTS):
        raise AuditInputError("staged lock key has an unknown discriminant")
    return _STAGED_LOCK_KEY_VARIANTS[discriminant]


def _settlement_row(
    subtree: str, key: str, value: Any, path: str
) -> tuple[tuple[Any, ...], list[tuple[str, str, int]]]:
    """Return one live row's role and structural signature."""

    signature: list[tuple[str, str, int]] = []
    if subtree == "private_settlement_staged_locks":
        if not isinstance(value, dict) or set(value) != {"kind", "record"}:
            raise AuditInputError(f"settlement state {path} is not a tagged lock")
        kind = value["kind"]
        variant = _staged_lock_variant(key)
        if kind not in _STAGED_LOCK_RECORDS or (kind == "Bundle") != (variant == "Bundle"):
            raise AuditInputError(f"settlement state {path} has an unknown or mismatched lock")
        signature.append((f"{path}.kind", "s", len(kind)))
        _state_signature(value["record"], _STAGED_LOCK_RECORDS[kind], f"{path}.record", signature)
        if kind == "Bundle":
            return ("barrier",), signature
        # AccountLock uses this field for the debit index. Keep it scoped
        # to its own variant so it cannot link a debit to a note leg.
        return ("resource", variant, value["record"]["leg_ordinal"]), signature
    _state_signature(value, _SETTLEMENT_ROW_SCHEMAS[subtree], path, signature)
    if subtree == "private_settlement_pools":
        return ("pool", value["route"]["dataspace_id"]), signature
    if subtree == "private_settlement_receipts":
        return ("receipt",), signature
    return ("output",), signature


def _framed_key_payload(key: Any, path: str) -> bytes:
    """The payload of one Norito-framed snapshot key with the compact-length layout."""

    if not isinstance(key, str) or _STATE_KEY.fullmatch(key) is None:
        raise AuditInputError(f"{path} has a non-canonical key")
    raw = bytes.fromhex(key)
    if (
        len(raw) <= NORITO_HEADER_BYTES
        or raw[:4] != NORITO_HEADER_MAGIC
        or raw[NORITO_HEADER_BYTES - 1] != NORITO_COMPACT_LEN_FLAGS
        or int.from_bytes(raw[23:31], "little") != len(raw) - NORITO_HEADER_BYTES
    ):
        raise AuditInputError(f"{path} key is not one framed Norito value")
    return raw[NORITO_HEADER_BYTES:]


def _padding_rows(world: dict[str, Any], label: str) -> Counter[tuple[Any, ...]]:
    """Structural rows of the successor's class table, current and undo.

    The class sets the size of every retained capsule and is public, so both sides must hold
    the same class for the same revision of the same data space: class and revision belong to
    the compared role. Everything else compares by structure, as in the other tables. Each cut
    must hold revisions 1 through n of every pool in that cut and of no other pool, and an
    undo value must equal the current row, because rows are never rewritten.
    """

    def sections(table: str) -> tuple[dict[str, Any], dict[str, Any]]:
        value = world[table]
        if not isinstance(value, dict) or set(value) != {"blocks", "revert"}:
            raise AuditInputError(f"{label} {table} does not hold exactly blocks and revert")
        if any(not isinstance(value[section], dict) for section in value):
            raise AuditInputError(f"{label} {table} holds a section that is not a map")
        return value["blocks"], value["revert"]

    pools, pool_reverts = sections("private_settlement_pools")
    current, undo = sections(SETTLEMENT_PADDING_TABLE)
    path = f"{label} {SETTLEMENT_PADDING_TABLE}"
    dataspaces = {
        _framed_key_payload(key, f"{label} private_settlement_pools"): value["route"]["dataspace_id"]
        for key, value in pools.items()
    }
    absent_pools = {
        _framed_key_payload(key, f"{label} private_settlement_pools")
        for key, value in pool_reverts.items()
        if value is None
    }
    identities: dict[str, tuple[bytes, int]] = {}
    roles: dict[str, tuple[Any, ...]] = {}
    rows: Counter[tuple[Any, ...]] = Counter()
    for key, value in current.items():
        payload = _framed_key_payload(key, path)
        fields = [
            payload[at : at + length] for at, length in _norito_fields(payload, 0, len(payload))
        ]
        if len(fields) != 2 or len(fields[1]) != 8:
            raise AuditInputError(f"{path} key does not hold exactly a pool and a revision")
        pool, revision = fields[0], int.from_bytes(fields[1], "little")
        if pool not in dataspaces:
            raise AuditInputError(f"{path} names a pool the snapshot does not hold")
        signature: list[tuple[str, str, int]] = []
        _state_signature(value, _PADDING_REVISION, f"{SETTLEMENT_PADDING_TABLE}.blocks", signature)
        padding = value["capsule_padding"]["padding"]
        if padding not in _CAPSULE_PADDING_CLASSES:
            raise AuditInputError(f"{path} has an unknown capsule class")
        if value["governance"]["lifecycle"]["governance_revision"] != revision:
            raise AuditInputError(f"{path} row differs from the revision in its key")
        identities[key] = (pool, revision)
        roles[key] = ("padding", dataspaces[pool], revision, padding)
        rows[(SETTLEMENT_PADDING_TABLE, "blocks", roles[key], len(key), tuple(signature))] += 1
    for key, entry in undo.items():
        if key not in roles:
            raise AuditInputError(f"{path} reverts a key it does not hold")
        if entry is None:
            rows[(SETTLEMENT_PADDING_TABLE, "revert", ("absent", *roles[key]), len(key), ())] += 1
        elif entry == {"value": current[key]}:
            rows[(SETTLEMENT_PADDING_TABLE, "revert", roles[key], len(key), ())] += 1
        else:
            raise AuditInputError(f"{path} rewrites a retained revision")
    prior_rows = {key for key in current if key not in undo or undo[key] is not None}
    for cut, held, kept in (
        ("current", set(dataspaces), set(current)),
        ("undo", set(dataspaces) - absent_pools, prior_rows),
    ):
        revisions: dict[bytes, list[int]] = {pool: [] for pool in held}
        for key in kept:
            pool, revision = identities[key]
            if pool not in revisions:
                raise AuditInputError(f"{path} {cut} cut holds a revision without its pool")
            revisions[pool].append(revision)
        if any(sorted(found) != list(range(1, len(found) + 1)) or not found
               for found in revisions.values()):
            raise AuditInputError(f"{path} {cut} cut does not hold every revision of each pool")
    return rows


def settlement_state_rows(
    world: Any, label: str, schema: str = SETTLEMENT_STATE_BASELINE
) -> Counter[tuple[Any, ...]]:
    """Role-aligned structural rows of the decoded settlement subtrees of one generation."""

    if not isinstance(world, dict):
        raise AuditInputError(f"{label} world is not an object")
    if schema not in SETTLEMENT_STATE_SCHEMAS:
        raise AuditInputError(f"unknown settlement state schema {schema!r}")
    tables = {key for key in world if key.startswith("private_settlement_")}
    if tables != SETTLEMENT_STATE_SCHEMAS[schema]:
        raise AuditInputError(
            f"{label} world does not hold exactly the {len(SETTLEMENT_STATE_SCHEMAS[schema])} "
            f"settlement tables of {schema}"
        )
    rows: Counter[tuple[Any, ...]] = Counter()
    live: dict[str, dict[str, tuple[Any, ...]]] = {}
    deltas: dict[tuple[str, int], list[Any]] = {}
    decoded: list[tuple[str, str, str, tuple[Any, ...], list[Any], Any]] = []
    for subtree in SETTLEMENT_STATE_SUBTREES:
        sections = world.get(subtree)
        if not isinstance(sections, dict) or set(sections) != {"blocks", "revert"}:
            raise AuditInputError(f"{label} {subtree} does not hold exactly blocks and revert")
        live[subtree] = {}
        for section in ("blocks", "revert"):
            entries = sections[section]
            if not isinstance(entries, dict):
                raise AuditInputError(f"{label} {subtree}.{section} is not a map")
            for key, entry in entries.items():
                key_pattern = (
                    _RECEIPT_KEY if subtree == "private_settlement_receipts" else _STATE_KEY
                )
                if not isinstance(key, str) or key_pattern.fullmatch(key) is None:
                    raise AuditInputError(f"{label} {subtree} has a non-canonical key")
                path = f"{subtree}.{section}"
                if section == "revert":
                    if entry is None:
                        decoded.append((subtree, section, key, ("absent",), [], None))
                        continue
                    if not isinstance(entry, dict) or set(entry) != {"value"}:
                        raise AuditInputError(f"{label} {path} entry is not a revert value")
                    entry = entry["value"]
                role, signature = _settlement_row(subtree, key, entry, path)
                # The codec also describes account-funded settlements. The registered
                # private-note comparison must reject an account substitution even
                # when it appears on both sides, including in an undo value.
                if role == ("barrier",):
                    if entry["record"]["pinned_locks"]:
                        raise AuditInputError(f"{label} private-note bundle has pinned_locks")
                    if any(delta["account_batch_digest"] is not None
                           for delta in entry["record"]["barrier"]["deltas"]):
                        raise AuditInputError(f"{label} private-note barrier has account_batch_digest")
                elif role == ("receipt",):
                    if any(leg["delta"]["account_batch_digest"] is not None for leg in entry["legs"]):
                        raise AuditInputError(f"{label} private-note receipt has account_batch_digest")
                elif role[:2] == ("resource", "AccountLock"):
                    raise AuditInputError(f"{label} private-note snapshot has an AccountLock")
                decoded.append((subtree, section, key, role, signature, entry))
                if section == "blocks":
                    live[subtree][key] = role
                record = entry
                if subtree == "private_settlement_staged_locks" and role == ("barrier",):
                    for delta in record["record"]["barrier"]["deltas"]:
                        deltas.setdefault((delta["bundle_id"], delta["leg_ordinal"]), []).append(delta)
                if subtree == "private_settlement_receipts":
                    for leg in record["legs"]:
                        delta = leg["delta"]
                        deltas.setdefault((delta["bundle_id"], delta["leg_ordinal"]), []).append(delta)
    for subtree, section, key, role, signature, entry in decoded:
        if role == ("absent",):
            if key not in live[subtree]:
                raise AuditInputError(f"{label} {subtree} reverts a key it does not hold")
            role = ("absent", *live[subtree][key])
        elif role == ("output",):
            reference = entry["reference"]
            candidates = deltas.get((reference["bundle_id"], reference["leg_ordinal"]), [])
            positions = {
                index
                for delta in candidates
                for index, output in enumerate(delta["encrypted_outputs"])
                if output == entry["encrypted_output"]
            }
            if len(positions) != 1:
                raise AuditInputError(f"{label} output row matches no unique delta position")
            role = ("output", reference["leg_ordinal"], positions.pop())
        rows[(subtree, section, role, len(key), tuple(signature))] += 1
    if schema == SETTLEMENT_STATE_PADDING:
        # Runs last: the pool rows it relies on were decoded above.
        rows.update(_padding_rows(world, label))
    return rows


def _snapshot_generation_rows(
    inventory: bytes, label: str
) -> list[str]:
    """Archive paths of one validator's exported `snapshot.data` artifacts."""

    document = _strict_json_loads(inventory, label)
    paths = []
    for record in document["files"]:
        if (
            record["component"] == "snapshot_generation"
            and record["path"].endswith("/snapshot.data")
            and record["disposition"] == "exported"
        ):
            paths.append(record["archive_path"])
    return paths


def compare_settlement_state_structure(
    left: dict[str, list[bytes]],
    right: dict[str, list[bytes]],
    schema: str = SETTLEMENT_STATE_BASELINE,
) -> dict[str, Any]:
    """Decision 2(iii): compare the decoded settlement subtrees generation by generation.

    Every validator must have at least one generation compared, and every generation of both
    sides must hold exactly the tables of the one predeclared `schema`.
    """

    def generations(documents: list[bytes], label: str) -> dict[int, Any]:
        by_height: dict[int, Any] = {}
        for raw in documents:
            snapshot = _strict_json_loads(raw, label)
            if not isinstance(snapshot, dict) or not isinstance(snapshot.get("block_hashes"), list):
                raise AuditInputError(f"{label} snapshot has no block hash list")
            height = len(snapshot["block_hashes"])
            if height in by_height:
                raise AuditInputError(f"{label} holds two generations at height {height}")
            by_height[height] = snapshot.get("world")
        return by_height

    mismatches: list[dict[str, Any]] = []
    compared_generations = 0
    compared_rows = 0
    if sorted(left) != sorted(right) or not left:
        mismatches.append({"part": "peers", "left": sorted(left), "right": sorted(right)})
    for peer in sorted(set(left) & set(right)):
        left_generations = generations(left[peer], f"left {peer}")
        right_generations = generations(right[peer], f"right {peer}")
        if sorted(left_generations) != sorted(right_generations):
            mismatches.append(
                {
                    "peer": peer,
                    "part": "generation_heights",
                    "left": sorted(left_generations),
                    "right": sorted(right_generations),
                }
            )
        if not set(left_generations) & set(right_generations):
            mismatches.append(
                {
                    "peer": peer,
                    "part": "generations",
                    "detail": "no snapshot generation was compared",
                }
            )
        for height in sorted(set(left_generations) & set(right_generations)):
            left_rows = settlement_state_rows(
                left_generations[height], f"left {peer} h{height}", schema
            )
            right_rows = settlement_state_rows(
                right_generations[height], f"right {peer} h{height}", schema
            )
            compared_generations += 1
            compared_rows += sum(left_rows.values())
            if left_rows == right_rows:
                continue
            left_only = left_rows - right_rows
            right_only = right_rows - left_rows
            classes = sorted(
                {(item[0], item[1], repr(item[2])) for item in (left_only + right_only)}
            )
            fields = sorted(
                {
                    entry[0]
                    for side_only, other in ((left_only, right_rows), (right_only, left_rows))
                    for item in side_only
                    for counterpart in other
                    if counterpart[:4] == item[:4]
                    for entry in set(item[4]) ^ set(counterpart[4])
                }
            )
            mismatches.append(
                {
                    "peer": peer,
                    "height": height,
                    "part": "rows",
                    "left_only_count": sum(left_only.values()),
                    "right_only_count": sum(right_only.values()),
                    "classes": [list(item) for item in classes][:STRUCTURE_MISMATCH_EXAMPLES],
                    "fields": fields[: 4 * STRUCTURE_MISMATCH_EXAMPLES],
                }
            )
    if compared_generations == 0:
        mismatches.append({"part": "generations", "detail": "no snapshot generation was compared"})
    return {
        "passed": not mismatches,
        "schema": schema,
        "generations_compared": compared_generations,
        "rows_compared": compared_rows,
        "mismatches": mismatches,
    }


def _restricted_rows(root: Path, surfaces: frozenset[str]) -> dict[tuple[str, str], bytes]:
    archive = root / "restricted-audit-sources.bin"
    _rows, contents = read_restricted_source_archive(
        archive, lambda surface, _path: surface in surfaces
    )
    return contents


def _validate_structure_side(root: Path, side: str) -> None:
    """The release runner's single-side validation of one side's structure inputs."""

    runner = _release_runner()
    try:
        runner.validate_leakage_structure_side(root)
    except runner.RunnerError as error:
        raise AuditInputError(
            f"{side} evidence fails its single-side validation: {error}"
        ) from error


def compare_paired_structure(
    left: Path, right: Path, settlement_schema: str = SETTLEMENT_STATE_BASELINE
) -> dict[str, Any]:
    """Structural checks of one paired experiment, reported separately from the raw rule.

    The raw differential stays as `compare_capture_roots` reports it; these checks add the
    comparisons a raw byte-size rule cannot make, each with its own verdict. No check is
    reported unless each side first passes the release runner's single-side validation:
    the one canonical carrier-shape record and every validator's replayed storage inventory.
    """

    for side, root in (("left", left), ("right", right)):
        _validate_structure_side(root, side)
    surfaces = frozenset({STORAGE_INVENTORY_SURFACE, CARRIER_SHAPE_SURFACE})
    left_rows = _restricted_rows(left, surfaces)
    right_rows = _restricted_rows(right, surfaces)

    def by_surface(rows: dict[tuple[str, str], bytes], surface: str) -> dict[str, bytes]:
        return {path: raw for (row_surface, path), raw in rows.items() if row_surface == surface}

    left_inventories = by_surface(left_rows, STORAGE_INVENTORY_SURFACE)
    right_inventories = by_surface(right_rows, STORAGE_INVENTORY_SURFACE)
    inventory = compare_inventory_structure(left_inventories, right_inventories)

    def snapshots(root: Path, inventories: dict[str, bytes], label: str) -> dict[str, list[bytes]]:
        wanted = {
            peer: _snapshot_generation_rows(raw, f"{label} {peer}")
            for peer, raw in inventories.items()
        }
        paths = {path for peer_paths in wanted.values() for path in peer_paths}
        _rows, contents = read_restricted_source_archive(
            root / "restricted-audit-sources.bin",
            lambda surface, path: surface == "snapshot_artifact" and path in paths,
        )
        try:
            return {
                peer: [contents[("snapshot_artifact", path)] for path in peer_paths]
                for peer, peer_paths in wanted.items()
            }
        except KeyError as error:
            raise AuditInputError(f"{label} snapshot artifact {error} is not retained") from error

    settlement = compare_settlement_state_structure(
        snapshots(left, left_inventories, "left"),
        snapshots(right, right_inventories, "right"),
        settlement_schema,
    )
    carrier = compare_carrier_shape(
        left_rows.get((CARRIER_SHAPE_SURFACE, "carrier-shape.json")),
        right_rows.get((CARRIER_SHAPE_SURFACE, "carrier-shape.json")),
        carrier_block_wire_shape(left / "block-wire.bin"),
        carrier_block_wire_shape(right / "block-wire.bin"),
    )
    checks = {
        "carrier_shape": carrier,
        "inventory_structure": inventory,
        "settlement_state_structure": settlement,
    }
    return {
        "version": STRUCTURE_REPORT_VERSION,
        "passed": all(check["passed"] for check in checks.values()),
        **checks,
    }


def load_traffic_counts(path: Path) -> dict[str, int]:
    """Load one strict capture-derived packet/message/record count manifest."""

    if path.is_symlink() or not path.is_file():
        raise AuditInputError(f"traffic-count manifest must be a regular file: {path}")
    document = _strict_json_loads(
        _read_regular_file(
            path,
            f"traffic-count manifest {path}",
            MAX_MANIFEST_BYTES,
        ),
        f"traffic-count manifest {path}",
    )
    if not isinstance(document, dict) or set(document) != {"version", "channels"}:
        raise AuditInputError(
            "traffic-count manifest must contain only version and channels"
        )
    if document["version"] != REPORT_VERSION:
        raise AuditInputError("traffic-count manifest version must be 1")
    channels = document["channels"]
    if not isinstance(channels, dict) or set(channels) != set(REQUIRED_COUNT_CHANNELS):
        raise AuditInputError(
            f"traffic-count channels must be exactly {list(REQUIRED_COUNT_CHANNELS)}"
        )
    for name, count in channels.items():
        if isinstance(count, bool) or not isinstance(count, int) or count < 0:
            raise AuditInputError(
                f"traffic-count channel {name!r} must be a non-negative integer"
            )
    return {name: channels[name] for name in REQUIRED_COUNT_CHANNELS}


def compare_traffic_counts(left: Path, right: Path) -> list[dict[str, Any]]:
    """Reject traffic-count differences in paired secret-only experiments."""

    left_counts = load_traffic_counts(left)
    right_counts = load_traffic_counts(right)
    return [
        {
            "channel": channel,
            "left": left_counts[channel],
            "right": right_counts[channel],
        }
        for channel in REQUIRED_COUNT_CHANNELS
        if left_counts[channel] != right_counts[channel]
    ]


def run_audit(
    manifest: Path,
    artifacts: Sequence[Path],
    *,
    differential_left: Path | None = None,
    differential_right: Path | None = None,
    traffic_counts_left: Path | None = None,
    traffic_counts_right: Path | None = None,
    max_file_bytes: int = DEFAULT_MAX_FILE_BYTES,
    max_total_bytes: int = DEFAULT_MAX_TOTAL_BYTES,
) -> dict[str, Any]:
    """Run one bounded leakage and optional differential audit."""

    if max_file_bytes <= 0 or max_total_bytes <= 0:
        raise AuditInputError("byte limits must be positive")
    if manifest.is_symlink() or not manifest.is_file():
        raise AuditInputError("canary manifest must be a regular non-symlink file")
    if (differential_left is None) != (differential_right is None):
        raise AuditInputError("both differential roots must be supplied together")
    if (traffic_counts_left is None) != (traffic_counts_right is None):
        raise AuditInputError("both traffic-count manifests must be supplied together")
    if differential_left is not None and traffic_counts_left is None:
        raise AuditInputError(
            "differential experiments require both traffic-count manifests"
        )
    if differential_left is None and traffic_counts_left is not None:
        raise AuditInputError(
            "traffic-count manifests require paired differential roots"
        )
    canaries = load_canaries(manifest)
    files = list(iter_artifact_files(artifacts))
    scanned_paths = set(files)
    if differential_left is not None and differential_right is not None:
        differential_paths = {
            path.resolve(strict=True)
            for root in (differential_left, differential_right)
            for path in _relative_inventory(root).values()
        }
        if not differential_paths.issubset(scanned_paths):
            raise AuditInputError(
                "every differential capture file must also be supplied as an artifact"
            )
    if traffic_counts_left is not None and traffic_counts_right is not None:
        count_paths = {
            traffic_counts_left.resolve(strict=True),
            traffic_counts_right.resolve(strict=True),
        }
        if not count_paths.issubset(scanned_paths):
            raise AuditInputError(
                "both traffic-count manifests must also be supplied as artifacts"
            )
    total_bytes = 0
    findings: list[dict[str, Any]] = []
    scanned_artifacts: list[dict[str, Any]] = []
    for path in files:
        binding, hits = _inspect_file(
            path,
            canaries,
            chunk_bytes=DEFAULT_CHUNK_BYTES,
            maximum_bytes=max_file_bytes,
        )
        size = binding["bytes"]
        total_bytes += size
        if total_bytes > max_total_bytes:
            raise AuditInputError("artifact set exceeds max-total-bytes")
        scanned_artifacts.append(binding)
        if hits:
            findings.append({"path": str(path), "bytes": size, "hits": hits})
    differential = None
    if differential_left is not None and differential_right is not None:
        differential = compare_capture_roots(
            differential_left, differential_right, max_file_bytes
        )
    traffic_count_mismatches = None
    if traffic_counts_left is not None and traffic_counts_right is not None:
        traffic_count_mismatches = compare_traffic_counts(
            traffic_counts_left, traffic_counts_right
        )
    differential_failed = (
        differential is not None and any(differential.values())
    ) or bool(traffic_count_mismatches)
    scanned_artifacts.sort(key=lambda item: (item["sha256"], item["bytes"]))
    traffic_count_manifests = None
    if traffic_counts_left is not None and traffic_counts_right is not None:
        traffic_count_manifests = sorted(
            (
                _artifact_binding(traffic_counts_left.resolve(strict=True)),
                _artifact_binding(traffic_counts_right.resolve(strict=True)),
            ),
            key=lambda item: (item["sha256"], item["bytes"]),
        )
    return {
        "version": REPORT_VERSION,
        "passed": not findings and not differential_failed,
        "canary_manifest": _artifact_binding(manifest.resolve(strict=True)),
        "scanned_artifacts": scanned_artifacts,
        "scanned_files": len(files),
        "scanned_bytes": total_bytes,
        "canary_names": sorted({canary.name for canary in canaries}),
        "findings": findings,
        "differential": differential,
        "traffic_count_manifests": traffic_count_manifests,
        "traffic_count_mismatches": traffic_count_mismatches,
    }


def parse_args(argv: Sequence[str]) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--canary-manifest", required=True, type=Path)
    parser.add_argument("--artifact", action="append", required=True, type=Path)
    parser.add_argument("--differential-left", type=Path)
    parser.add_argument("--differential-right", type=Path)
    parser.add_argument("--traffic-counts-left", type=Path)
    parser.add_argument("--traffic-counts-right", type=Path)
    parser.add_argument("--max-file-bytes", type=int, default=DEFAULT_MAX_FILE_BYTES)
    parser.add_argument("--max-total-bytes", type=int, default=DEFAULT_MAX_TOTAL_BYTES)
    parser.add_argument("--output", type=Path)
    parser.add_argument(
        "--structure-output",
        type=Path,
        help="write the paired structural checks (requires the differential roots)",
    )
    parser.add_argument(
        "--settlement-schema",
        choices=sorted(SETTLEMENT_STATE_SCHEMAS),
        default=SETTLEMENT_STATE_BASELINE,
        help="the settlement tables both sides must hold; declare it before the campaign",
    )
    return parser.parse_args(argv)


def main(argv: Sequence[str] | None = None) -> int:
    args = parse_args(sys.argv[1:] if argv is None else argv)
    try:
        report = run_audit(
            args.canary_manifest,
            args.artifact,
            differential_left=args.differential_left,
            differential_right=args.differential_right,
            traffic_counts_left=args.traffic_counts_left,
            traffic_counts_right=args.traffic_counts_right,
            max_file_bytes=args.max_file_bytes,
            max_total_bytes=args.max_total_bytes,
        )
        rendered = json.dumps(report, indent=2, sort_keys=True) + "\n"
        if args.output is None:
            sys.stdout.write(rendered)
        else:
            args.output.write_text(rendered, encoding="utf-8")
        structure = None
        if args.structure_output is not None:
            if args.differential_left is None or args.differential_right is None:
                raise AuditInputError("structural checks require both differential roots")
            structure = compare_paired_structure(
                args.differential_left, args.differential_right, args.settlement_schema
            )
            args.structure_output.write_text(
                json.dumps(structure, indent=2, sort_keys=True) + "\n", encoding="utf-8"
            )
    except (AuditInputError, OSError) as error:
        print(f"private-settlement leakage audit input error: {error}", file=sys.stderr)
        return 2
    return 0 if report["passed"] and (structure is None or structure["passed"]) else 1


if __name__ == "__main__":
    raise SystemExit(main())
