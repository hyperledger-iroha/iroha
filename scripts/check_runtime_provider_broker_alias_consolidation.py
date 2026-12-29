#!/usr/bin/env python3
"""Verify the runtime-provider broker alias and logical-case consolidation."""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import subprocess
import sys
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
OPENING_REVISION = "1db922ca891cf0f1ec8c8487b0975bc6a875c141"
SOURCE = Path("crates/irohad/src/runtime_provider_broker.rs")
OPENING_LINES = 43_921
OPENING_SHA256 = "a09e17260ce730db4521d6780dced9e7702ea7311de8f5337db57dcda4591b2f"
PRIOR_ALIAS_CLOSING_LINES = 41_876
PRIOR_ALIAS_CLOSING_SHA256 = (
    "f2b05f807d29aa8fc95a974e94a49220e3e6ac1c5a09e1dde0b8000d0ef8a44b"
)
PRIOR_ALIAS_GROSS_DELETION = 4_816
PRIOR_ALIAS_REPLACEMENT = 2_771
PRIOR_ALIAS_NET_REDUCTION = 2_045
USE_COUNT = 67
TYPE_COUNT = 25
SLOT_COUNT = 56
USE_SHA256 = "c81bb729147a21817af30b6987750e7bd036bed2c14c0f5fffc328c9c8508dc1"
TYPE_SHA256 = "3bd2d88f6792a2c89644263b561c301a3c851ad967c101c39a97fdd8bc879803"
SLOT_SHA256 = "2f2c08fd43c6e28a76bcf7062cbe8db88395cf24e8ef6fc4ba52acf564e07e84"
ALIAS_PREFIX_TOKENS = 156
ALIAS_PREFIX_SHA256 = (
    "af3efbebe58f5531b75755d3ef84d474149f2d508aa5952812bf140791e8a2fd"
)

SOURCE_DIRECTORY = Path("crates/irohad/src")
SOURCES = {
    Path("crates/irohad/src/runtime_provider_broker.rs"): (
        35_871,
        1_834_991,
        "c874d31f10aec152c0c25a091d71e42f7cde09a6a4eb5c0937d765d568f77a51",
    ),
    Path("crates/irohad/src/runtime_provider_broker/api.rs"): (
        1_757,
        74_497,
        "95dbba94879a8506e5b031385cce4821e943a7f645b22271df6d1c60db266380",
    ),
    Path("crates/irohad/src/runtime_provider_broker/codec_signer_tests.rs"): (
        57,
        57_092,
        "8495e939a8cd2d728ec32158e3862e6641abae6cdf558d6f6f88772b22bc0acd",
    ),
    Path("crates/irohad/src/runtime_provider_broker/governance_request_ingress.rs"): (
        201,
        8_267,
        "77e8f36a3a04407b37769faee4a030304e547c88f7d8a9afcabadea613f23d44",
    ),
    Path("crates/irohad/src/runtime_provider_broker/hedging_billing_domain_tests.rs"): (
        50,
        3_757,
        "940955b88e3d71654bb22abd778e769d762983756dfdf741ce743488116fb7cf",
    ),
    Path("crates/irohad/src/runtime_provider_broker/launcher.rs"): (
        854,
        49_294,
        "13646854d5fb31683a8b5c0ecdbc7e67880ef88b288e1e6cc392bfcd19eb5bf3",
    ),
    Path(
        "crates/irohad/src/runtime_provider_broker/"
        "moderation_source_attestation_tests.rs"
    ): (
        14,
        7_284,
        "ca2c5656e73d25323e21a545f59ac8a9b658d4b85ff4c72498e066db6f67c845",
    ),
    Path("crates/irohad/src/runtime_provider_broker/pop_recipient_client.rs"): (
        139,
        5_321,
        "ad69b9550dc71b339bdc9d953377aea4395ba212c0f09ba3f4deebe9a0ff74c4",
    ),
    Path(
        "crates/irohad/src/runtime_provider_broker/protocol/platform/"
        "endpoint_recovery.rs"
    ): (
        450,
        17_140,
        "34c89f74c0410f2745b4dc8cd41c2509395a9b8eaf9f51d1fc0fcbd5de06ab61",
    ),
    Path(
        "crates/irohad/src/runtime_provider_broker/protocol/platform/"
        "stream_token_gateway_client.rs"
    ): (
        162,
        6_207,
        "e0cc50f8e934cbddbf1d7c599da485961e3683ee842529c0e58639fb465fba8e",
    ),
    Path("crates/irohad/src/runtime_provider_broker/protocol_primitives.rs"): (
        1_048,
        48_118,
        "fd6fdb2149dfee743fd8bc470b80d03287fdcd0586b3957708f0c0ed4f639990",
    ),
    Path("crates/irohad/src/runtime_provider_broker/runtime_operation_tests.rs"): (
        53,
        66_799,
        "e249b9e2cc5c229bfd5565b4443d4e847ba50b351130368bca78e25882a2e1e1",
    ),
    Path("crates/irohad/src/runtime_provider_broker/server_source_tests.rs"): (
        598,
        88_813,
        "42b16fcd56ddaa6e11ea051593167f8921ae96e18f364c0fdc97cc6bc0c1e6fa",
    ),
    Path("crates/irohad/src/runtime_provider_broker/validate_operation_payload.rs"): (
        1_475,
        68_471,
        "5554b0b3d6a9e494b1a138bf6fdf906e8dd481d4ed962df96f36bf932da5bc80",
    ),
}
HEAD_SOURCES = {
    Path("crates/irohad/src/runtime_provider_broker.rs"): (
        43_921,
        2_034_906,
        OPENING_SHA256,
    ),
    Path("crates/irohad/src/runtime_provider_broker/api.rs"): (
        1_809,
        71_140,
        "66cde0e9c6c44157897238fd113beb1cfd61e0edb388104bd59532224b4dee52",
    ),
    Path("crates/irohad/src/runtime_provider_broker/codec_signer_tests.rs"): (
        1_674,
        62_584,
        "b8c7943ccb3f33aac831f913bec673a68c7d2920187b90c4382f596012da6f95",
    ),
    Path("crates/irohad/src/runtime_provider_broker/governance_request_ingress.rs"): (
        211,
        8_277,
        "55db8dc89b1009983aa3d4d78c66e965e945148d12b9c28d44197dd2a525d6d4",
    ),
    Path("crates/irohad/src/runtime_provider_broker/hedging_billing_domain_tests.rs"): (
        90,
        3_486,
        "282d229ec617f023345915ce99720c79f4c128e32ec9cd4af3db0744f85ddee0",
    ),
    Path("crates/irohad/src/runtime_provider_broker/launcher.rs"): (
        1_150,
        46_677,
        "75f5d0f945c111f06489370cc2d7e23e454c2659ccd25946a9e91a29cc6cd083",
    ),
    Path(
        "crates/irohad/src/runtime_provider_broker/"
        "moderation_source_attestation_tests.rs"
    ): (
        201,
        7_989,
        "8233d4e0a311a6284e6ab10cc1483beb8dff689b3680be670089738889838bd7",
    ),
    Path("crates/irohad/src/runtime_provider_broker/pop_recipient_client.rs"): (
        152,
        5_334,
        "e55992e75c69dccbcaeafb42d8ca1ca294d44008e80f93ea66043aff7f685ee0",
    ),
    Path(
        "crates/irohad/src/runtime_provider_broker/protocol/platform/"
        "endpoint_recovery.rs"
    ): (
        476,
        17_166,
        "7d949acfce93a53a8a65214d4928de2fea91ee65e859ae7b46da49538458d5a2",
    ),
    Path(
        "crates/irohad/src/runtime_provider_broker/protocol/platform/"
        "stream_token_gateway_client.rs"
    ): (
        174,
        6_219,
        "cbd88fe735bd2b6a3314223e8bee1d0e3da94011c5bcc8490c20f725a0cd41dc",
    ),
    Path("crates/irohad/src/runtime_provider_broker/protocol_primitives.rs"): (
        1_131,
        46_970,
        "b05c67f8092aec3fb82874a2a92d4c620ca0f7c5eb3b58dfaa071347a62b8620",
    ),
    Path("crates/irohad/src/runtime_provider_broker/runtime_operation_tests.rs"): (
        2_022,
        77_155,
        "bb96051169087d1af302453292c1536b93ca5c2e728815350b1ec94be09e7a59",
    ),
    Path("crates/irohad/src/runtime_provider_broker/server_source_tests.rs"): (
        2_379,
        92_470,
        "62870af29552ed8cda05bce45383f87d0afc4c515b211bda3018b4dde7c01f4c",
    ),
    Path("crates/irohad/src/runtime_provider_broker/validate_operation_payload.rs"): (
        1_477,
        68_471,
        "926ce261b4c5a741b569c8b93c164e1a182a22832650d4a4cc80e6cd212a4de7",
    ),
}
HEAD_FAMILY_RUST_LINES = 56_867
LIVE_OPENING_FAMILY_RUST_LINES = 54_822
CLOSING_FAMILY_RUST_LINES = 42_729
REGISTRY_GROSS_DELETION = 12_324
REGISTRY_REPLACEMENT = 231
REGISTRY_NET_REDUCTION = 12_093
HEAD_GROSS_DELETION = 17_140
HEAD_REPLACEMENT = 3_002
HEAD_NET_REDUCTION = 14_138
SOURCE_MANIFEST_SHA256 = (
    "deef1526c07c74d08a6cfea254be82e37a255d84b4860b8966c70bbf44519f6d"
)
HEAD_MANIFEST_SHA256 = (
    "e1d3e81b700ec9dbf1e37f300a2caa7464a52184acff718ef0219da115af87a3"
)

ASSET = Path(
    "crates/irohad/src/runtime_provider_broker/"
    "runtime_provider_broker_logical_case_inventory.v1.tsv"
)
ASSET_BYTES = 56_545
ASSET_SHA256 = "b4d9651e7576e2aece7b545073261d6bd1df62975561b6bd4f9bb90d9e5cba7b"
ASSET_HEADER = (
    "kind",
    "case_id",
    "opening_name",
    "source",
    "attr_sha256",
    "body_sha256",
    "assertion_sha256",
    "assertion_count",
    "raw_lines",
    "raw_bytes",
    "raw_sha256",
)
LOGICAL_CASES = 169
REGISTRY_CASES = 163
EXTERNAL_WRAPPERS = 6
ASSERTION_COUNT = 969
INTERNAL_ASSERTION_COUNT = 947
MACRO_BINDING_COUNT = 5
INTERNAL_AGGREGATES = {
    "assertions": "bbe95d46fb6322185d2aa63e5afee4b9d3adc73615ac39ab6c232bc5fa069f0a",
    "attrs": "beabfdefc6bd9b9ee66829736fb477746e67b9e8f061b9f74437d807ffd9268c",
    "bodies": "bf07839864a6d3770f27fe01b5328091df0ba710e8f9566cfcd49542eb3a7935",
    "external": "fd121ca9d4b0e25f26f9558b3b1ed428c18633841fb57cabb3eec14763406255",
    "inventory": "7e252ed4c6d546c46a9032daf5e29ca5223a7d5aed5f0d6cb3b72f845c3cf1d2",
    "names": "dc3b4dd30b671d9a5064b50181c593f6add7d2ec371f1f83198aa4aee0f6a17d",
}
EXTERNAL_NAMES = (
    "broker_endpoint_rejects_socket_hardlink_alias_without_removal",
    "broker_server_preserves_active_listener_without_lock_or_readiness",
    "broker_server_recovers_exact_stale_socket_after_unclean_exit",
    "broker_server_rejects_active_locked_socket_without_unlinking_it",
    "orderly_cleanup_quarantines_before_detecting_identity_substitution",
    "stale_socket_recovery_detects_identity_substitution_before_unlink",
)
RELEASE_AUTOMATION = Path("scripts/check_sorafs_release_automation.py")
RELEASE_AUTOMATION_WRAPPERS = (
    "broker_server_preserves_active_listener_without_lock_or_readiness",
    "broker_server_recovers_exact_stale_socket_after_unclean_exit",
    "broker_server_rejects_active_locked_socket_without_unlinking_it",
    "stale_socket_recovery_detects_identity_substitution_before_unlink",
    "orderly_cleanup_quarantines_before_detecting_identity_substitution",
    "broker_endpoint_rejects_socket_hardlink_alias_without_removal",
)
RESIDUAL_TOKENS = 146_992
RESIDUAL_SHA256 = "0d1cb4184d08205993ca35c8fb860a2ce045dac825476c25fbe6f4bf47a5b80f"

USE_PATTERN = re.compile(
    r"(?m)^\s*use\s+([A-Za-z0-9_:]+)\s+as\s+([A-Za-z0-9_]+);\s*$"
)
TYPE_PATTERN = re.compile(
    r"(?ms)^\s*type\s+([A-Za-z0-9_]+)\s*=\s*(.*?);\s*$"
)
SLOT_PATTERN = re.compile(
    r"(?ms)^\s*const\s+([A-Z0-9_]+_SLOT):\s*u16\s*=\s*(.*?);\s*$"
)
CALL_PREFIX = re.compile(
    r'broker_logical_case!\(\s*(?P<attrs>(?:#\[[^\n]*\]\s*)+)'
    r'(?P<id>broker_case_\d{4}),\s+"(?P<name>[^"]+)",\s+'
    r'"(?P<attr>[0-9a-f]{64})",\s+"(?P<body_sha>[0-9a-f]{64})",\s+'
    r'"(?P<assertion>[0-9a-f]{64})",\s+(?P<count>\d+)\s+=>\s+'
    r'(?P<body>\{)',
    re.DOTALL,
)
TEST = re.compile(
    r"(?m)(?P<attrs>(?:^[ \t]*#\[[^\n]*\]\n)+)"
    r"(?P<sig>^[ \t]*fn\s+(?P<name>[A-Za-z_][A-Za-z0-9_]*)\s*"
    r"\(\s*\)\s*\{)"
)
ASSERT = re.compile(
    r"\b(?:assert|assert_eq|assert_ne|debug_assert|debug_assert_eq|"
    r"debug_assert_ne)\s*!\s*([({\[])"
)
RAW = re.compile(r'(?:br|r)(\#*)"')
RAW_STRING_PATTERN = re.compile(r'(?:b|c)?r(#+)?"')
SKIPPED_TOKENS = frozenset("{}()[],;")
OPERATORS = (
    "<<=", ">>=", "...", "..=", "::", "->", "=>", "==", "!=", "<=",
    ">=", "&&", "||", "<<", "+=", "-=", "*=", "/=", "%=", "&=", "|=",
    "^=", "..",
)


def _sha256(payload: bytes) -> str:
    return hashlib.sha256(payload).hexdigest()


def _rows_sha256(rows: list[tuple[str, ...]]) -> str:
    payload = "".join("\t".join(row) + "\n" for row in rows).encode()
    return _sha256(payload)


def _json_sha(value: object) -> str:
    return _sha256(json.dumps(value, separators=(",", ":")).encode())


def _read_regular(root: Path, relative: Path) -> tuple[bytes, str]:
    path = root / relative
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"missing or non-regular input: {relative}")
    resolved = path.resolve(strict=True)
    try:
        resolved.relative_to(root)
    except ValueError as error:
        raise ValueError(f"input escapes repository root: {relative}") from error
    payload = path.read_bytes()
    return payload, payload.decode()


def _git_blob(root: Path, relative: Path) -> bytes:
    try:
        return subprocess.run(
            ["git", "show", f"{OPENING_REVISION}:{relative}"],
            cwd=root,
            check=True,
            capture_output=True,
        ).stdout
    except (OSError, subprocess.CalledProcessError) as error:
        raise ValueError(f"cannot read immutable opening source {relative}: {error}") from error


def _opening(root: Path, findings: list[str]) -> str | None:
    try:
        return _git_blob(root, SOURCE).decode()
    except (UnicodeError, ValueError) as error:
        findings.append(str(error))
        return None


def _quoted_end(source: str, offset: int) -> int | None:
    raw = RAW.match(source, offset)
    if raw:
        delimiter = '"' + raw.group(1)
        end = source.find(delimiter, raw.end())
        if end < 0:
            raise ValueError("unterminated raw string")
        return end + len(delimiter)
    prefix = 2 if source.startswith(("b\"", "c\""), offset) else 1
    if not (source[offset] == '"' or prefix == 2):
        return None
    cursor = offset + prefix
    while cursor < len(source):
        if source[cursor] == "\\":
            cursor += 2
        elif source[cursor] == '"':
            return cursor + 1
        else:
            cursor += 1
    raise ValueError("unterminated string")


def _char_end(source: str, offset: int) -> int | None:
    quote = offset + 1 if source.startswith("b'", offset) else offset
    if quote >= len(source) or source[quote] != "'":
        return None
    cursor = quote + 1
    while cursor < len(source) and source[cursor] != "\n" and cursor - quote <= 16:
        if source[cursor] == "\\":
            cursor += 2
        elif source[cursor] == "'":
            return cursor + 1
        else:
            cursor += 1
    return None


def _matching(source: str, offset: int) -> int:
    opening = source[offset]
    closing = {"{": "}", "(": ")", "[": "]"}[opening]
    depth = 1
    cursor = offset + 1
    while cursor < len(source):
        if source.startswith("//", cursor):
            end = source.find("\n", cursor + 2)
            cursor = len(source) if end < 0 else end + 1
            continue
        if source.startswith("/*", cursor):
            comment_depth = 1
            cursor += 2
            while comment_depth:
                if source.startswith("/*", cursor):
                    comment_depth += 1
                    cursor += 2
                elif source.startswith("*/", cursor):
                    comment_depth -= 1
                    cursor += 2
                else:
                    cursor += 1
            continue
        end = _quoted_end(source, cursor) or _char_end(source, cursor)
        if end is not None:
            cursor = end
            continue
        if source[cursor] == opening:
            depth += 1
        elif source[cursor] == closing:
            depth -= 1
            if depth == 0:
                return cursor
        cursor += 1
    raise ValueError(f"unmatched delimiter at {offset}")


def _compact(source: str) -> str:
    output: list[str] = []
    space = False
    cursor = 0
    while cursor < len(source):
        if source[cursor].isspace():
            space = True
            cursor += 1
            continue
        if source.startswith(("///", "//!", "/**", "/*!"), cursor):
            raise ValueError("doc comment inside logical case")
        if source.startswith("//", cursor):
            end = source.find("\n", cursor + 2)
            cursor = len(source) if end < 0 else end + 1
            space = True
            continue
        if source.startswith("/*", cursor):
            depth = 1
            cursor += 2
            while depth:
                if source.startswith("/*", cursor):
                    depth += 1
                    cursor += 2
                elif source.startswith("*/", cursor):
                    depth -= 1
                    cursor += 2
                else:
                    cursor += 1
            space = True
            continue
        end = _quoted_end(source, cursor) or _char_end(source, cursor)
        if end is not None:
            if space and output:
                output.append(" ")
            output.append(source[cursor:end])
            space = False
            cursor = end
            continue
        if space and output:
            output.append(" ")
        output.append(source[cursor])
        space = False
        cursor += 1
    return "".join(output).strip()


def _assertions(body: str) -> list[str]:
    rows: list[str] = []
    cursor = 0
    while found := ASSERT.search(body, cursor):
        opening = found.start(1)
        end = _matching(body, opening)
        rows.append(_compact(body[found.start() : end + 1]))
        cursor = end + 1
    return rows


def _logical_calls(source: str, source_label: str) -> tuple[list[list[object]], list[tuple[int, int]]]:
    cases: list[list[object]] = []
    ranges: list[tuple[int, int]] = []
    for match in CALL_PREFIX.finditer(source):
        body_start = match.start("body")
        body_end = _matching(source, body_start) + 1
        cursor = body_end
        while cursor < len(source) and source[cursor].isspace():
            cursor += 1
        if not source.startswith(");", cursor):
            raise ValueError(f"malformed broker logical-case terminator: {source_label}")
        call_end = cursor + 2
        attrs = _compact(match.group("attrs"))
        body = source[body_start:body_end]
        assertions = _assertions(body)
        count = int(match.group("count"))
        attr_digest = _sha256(attrs.encode())
        body_digest = _sha256(body.encode())
        assertion_digest = _json_sha(assertions)
        if attr_digest != match.group("attr"):
            raise ValueError(f"logical-case attribute digest drifted: {match.group('id')}")
        if body_digest != match.group("body_sha"):
            raise ValueError(f"logical-case body digest drifted: {match.group('id')}")
        if assertion_digest != match.group("assertion") or len(assertions) != count:
            raise ValueError(f"logical-case assertion digest drifted: {match.group('id')}")
        cases.append(
            [
                match.group("id"),
                match.group("name"),
                source_label,
                attr_digest,
                body_digest,
                assertion_digest,
                count,
            ]
        )
        ranges.append((match.start(), call_end))
    return cases, ranges


def _external_cases(source: str, source_label: str) -> tuple[list[dict[str, object]], list[tuple[int, int]]]:
    cases: list[dict[str, object]] = []
    ranges: list[tuple[int, int]] = []
    expected = set(EXTERNAL_NAMES)
    for match in TEST.finditer(source):
        name = match.group("name")
        if name not in expected:
            continue
        start = match.start("attrs")
        body_start = match.end("sig") - 1
        body_end = _matching(source, body_start) + 1
        attrs = _compact(match.group("attrs"))
        body = source[body_start:body_end]
        assertions = _assertions(body)
        raw = source[start:body_end]
        cases.append(
            {
                "assertion_count": len(assertions),
                "assertion_sha256": _json_sha(assertions),
                "attr_sha256": _sha256(attrs.encode()),
                "body_sha256": _sha256(body.encode()),
                "name": name,
                "raw_bytes": len(raw.encode()),
                "raw_lines": len(raw.splitlines()),
                "raw_sha256": _sha256(raw.encode()),
                "source": source_label,
            }
        )
        ranges.append((start, body_end))
    return cases, ranges


def _macro_ranges(source: str) -> list[tuple[int, int]]:
    ranges = []
    for match in re.finditer(r"macro_rules!\s+broker_logical_case\s*\{", source):
        opening = match.end() - 1
        ranges.append((match.start(), _matching(source, opening) + 1))
    return ranges


def _residual_tokens(source: str, excluded: list[tuple[int, int]]) -> list[str]:
    parts: list[str] = []
    cursor = 0
    for start, end in sorted(excluded):
        if start < cursor:
            raise ValueError("overlapping logical-case exclusion ranges")
        parts.append(source[cursor:start])
        cursor = end
    parts.append(source[cursor:])
    return _tokens("\n".join(parts))


def _alias_contract(
    source: str,
) -> tuple[
    dict[str, str], dict[str, str], list[tuple[int, int]], list[tuple[str, str]],
    list[tuple[str, str]], list[tuple[str, str]],
]:
    marker = source.find('    const BROKER_MAGIC_V1: [u8; 8] = *b"IRPBRK01";')
    if marker < 0:
        return {}, {}, [], [], [], []
    prefix = source[:marker]
    aliases: dict[str, str] = {}
    slots: dict[str, str] = {}
    ranges: list[tuple[int, int]] = []
    use_rows: list[tuple[str, str]] = []
    type_rows: list[tuple[str, str]] = []
    slot_rows: list[tuple[str, str]] = []
    for match in USE_PATTERN.finditer(prefix):
        full, alias = match.groups()
        aliases[alias] = full
        ranges.append(match.span())
        use_rows.append((full, alias))
    for match in TYPE_PATTERN.finditer(prefix):
        alias, full = match.groups()
        if alias != "ProviderSlotV1" and not alias.startswith(
            ("ProviderRetention", "ReputationRetention", "Billing")
        ):
            continue
        full = re.sub(r"\s+", "", full)
        aliases[alias] = full
        ranges.append(match.span())
        type_rows.append((alias, full))
    for match in SLOT_PATTERN.finditer(prefix):
        alias, full = match.groups()
        full = re.sub(r"\s+", "", full)
        slots[alias] = full
        ranges.append(match.span())
        slot_rows.append((alias, full))

    def resolve(path: str) -> str:
        seen = set()
        while True:
            head = re.match(r"[A-Za-z_][A-Za-z0-9_]*", path)
            if head is None or head.group() not in aliases:
                return path
            name = head.group()
            if name in seen:
                raise ValueError(f"alias cycle includes {name}")
            seen.add(name)
            path = aliases[name] + path[len(name) :]

    for alias in tuple(aliases):
        aliases[alias] = resolve(aliases[alias])
    for alias in tuple(slots):
        slots[alias] = resolve(slots[alias])
    return aliases, slots, ranges, use_rows, type_rows, slot_rows


def _tokens(
    source: str,
    *,
    skip_ranges: list[tuple[int, int]] = [],
    aliases: dict[str, str] | None = None,
    slots: dict[str, str] | None = None,
) -> list[str]:
    """Tokenize Rust while expanding only the audited aliases and constants."""

    range_starts = dict(skip_ranges)
    aliases = aliases or {}
    slots = slots or {}
    output: list[str] = []
    index = 0
    while index < len(source):
        if index in range_starts:
            index = range_starts[index]
            continue
        char = source[index]
        if char.isspace():
            index += 1
            continue
        if source.startswith("//", index):
            end = source.find("\n", index)
            end = len(source) if end < 0 else end
            output.append("COMMENT:" + source[index:end])
            index = end
            continue
        if source.startswith("/*", index):
            end = index + 2
            depth = 1
            while end < len(source) and depth:
                if source.startswith("/*", end):
                    depth += 1
                    end += 2
                elif source.startswith("*/", end):
                    depth -= 1
                    end += 2
                else:
                    end += 1
            output.append("COMMENT:" + source[index:end])
            index = end
            continue
        raw = RAW_STRING_PATTERN.match(source, index)
        if raw is not None:
            hashes = raw.group(1) or ""
            terminator = '"' + hashes
            end = source.find(terminator, raw.end())
            if end < 0:
                raise ValueError("unterminated raw string")
            end += len(terminator)
            output.append("LITERAL:" + source[index:end])
            index = end
            continue
        if char == '"' or (char in "bc" and source[index + 1 : index + 2] == '"'):
            start = index
            index += 2 if char in "bc" else 1
            while index < len(source):
                if source[index] == "\\":
                    index += 2
                elif source[index] == '"':
                    index += 1
                    break
                else:
                    index += 1
            output.append("LITERAL:" + source[start:index])
            continue
        if char == "'" and index + 2 < len(source):
            end = index + (3 if source[index + 1] == "\\" else 2)
            if end < len(source) and source[end] == "'":
                output.append("LITERAL:" + source[index : end + 1])
                index = end + 1
                continue
        if char.isalpha() or char == "_":
            end = index + 1
            while end < len(source) and (source[end].isalnum() or source[end] == "_"):
                end += 1
            token = source[index:end]
            if token in slots:
                output.extend(_tokens(slots[token], aliases=aliases, slots=slots))
            elif token in aliases:
                output.extend(_tokens(aliases[token], aliases=aliases, slots=slots))
            else:
                output.append(token)
            index = end
            continue
        if char.isdigit():
            end = index + 1
            while end < len(source) and (source[end].isalnum() or source[end] in "_."):
                end += 1
            output.append(source[index:end])
            index = end
            continue
        # Rust 2024 permits adjacent generic closers. Treat them like two `>` tokens.
        if source.startswith(">>", index):
            output.extend((">", ">"))
            index += 2
            continue
        operator = next((item for item in OPERATORS if source.startswith(item, index)), None)
        if operator is not None:
            output.append(operator)
            index += len(operator)
            continue
        if char not in SKIPPED_TOKENS:
            output.append(char)
        index += 1
    return output


def _canonical_test_use_order(tokens: list[str]) -> list[str]:
    """Normalize two rustfmt-sorted local imports without hiding code changes."""

    pairs = (
        (
            ["use", "iroha_torii", "::", "sorafs", "::", "moderation_runtime", "::",
             "ModerationDurableHandoffRequestV1", "use", "sorafs_node", "::",
             "moderation_orchestrator", "::", "ModerationTerminalHandoffKindV1", "as", "Kind"],
            8,
        ),
        (
            ["use", "iroha_torii", "::", "sorafs", "::", "moderation_runtime", "::",
             "ModerationDurableHandoffFailureV1", "as", "HandoffFailure",
             "ModerationDurableHandoffOutcomeV1", "as", "HandoffOutcome", "use", "sorafs_node",
             "::", "moderation_orchestrator", "::", "ModerationPanelNotificationFailureV1",
             "as", "PanelFailure", "ModerationRuntimeProviderReadinessErrorV1", "as",
             "ReadinessError", "ModerationTerminalHandoffKindV1", "as", "Kind"],
            13,
        ),
    )
    normalized = list(tokens)
    for pattern, split in pairs:
        hits = [
            index
            for index in range(len(normalized) - len(pattern) + 1)
            if normalized[index : index + len(pattern)] == pattern
        ]
        if len(hits) != 1:
            raise ValueError(f"expected exactly one local-use pattern, found {len(hits)}")
        index = hits[0]
        normalized[index : index + len(pattern)] = pattern[split:] + pattern[:split]
    return normalized


def check(root: Path) -> list[str]:
    """Return every broker alias and logical-registry contract violation."""

    root = root.resolve(strict=True)
    findings: list[str] = []
    source_manifest = [
        [str(path), lines, size, digest]
        for path, (lines, size, digest) in SOURCES.items()
    ]
    head_manifest = [
        [str(path), lines, size, digest]
        for path, (lines, size, digest) in HEAD_SOURCES.items()
    ]
    if _json_sha(source_manifest) != SOURCE_MANIFEST_SHA256:
        findings.append("closing source manifest evidence drifted")
    if _json_sha(head_manifest) != HEAD_MANIFEST_SHA256:
        findings.append("immutable opening source manifest evidence drifted")
    if sum(item[0] for item in HEAD_SOURCES.values()) != HEAD_FAMILY_RUST_LINES:
        findings.append("immutable opening family line accounting drifted")
    if sum(item[0] for item in SOURCES.values()) != CLOSING_FAMILY_RUST_LINES:
        findings.append("closing family line accounting drifted")
    if OPENING_LINES - PRIOR_ALIAS_GROSS_DELETION + PRIOR_ALIAS_REPLACEMENT != PRIOR_ALIAS_CLOSING_LINES:
        findings.append("prior alias closing accounting drifted")
    if PRIOR_ALIAS_GROSS_DELETION - PRIOR_ALIAS_REPLACEMENT != PRIOR_ALIAS_NET_REDUCTION:
        findings.append("prior alias net accounting drifted")
    if HEAD_FAMILY_RUST_LINES - PRIOR_ALIAS_NET_REDUCTION != LIVE_OPENING_FAMILY_RUST_LINES:
        findings.append("logical-registry live-opening accounting drifted")
    if LIVE_OPENING_FAMILY_RUST_LINES - REGISTRY_GROSS_DELETION + REGISTRY_REPLACEMENT != CLOSING_FAMILY_RUST_LINES:
        findings.append("logical-registry gross/replacement accounting drifted")
    if REGISTRY_GROSS_DELETION - REGISTRY_REPLACEMENT != REGISTRY_NET_REDUCTION:
        findings.append("logical-registry net accounting drifted")
    if HEAD_FAMILY_RUST_LINES - HEAD_GROSS_DELETION + HEAD_REPLACEMENT != CLOSING_FAMILY_RUST_LINES:
        findings.append("HEAD-to-closing gross/replacement accounting drifted")
    if HEAD_GROSS_DELETION - HEAD_REPLACEMENT != HEAD_NET_REDUCTION:
        findings.append("HEAD-to-closing net accounting drifted")

    texts: dict[Path, str] = {}
    opening_texts: dict[Path, str] = {}
    for relative, (lines, size, digest) in HEAD_SOURCES.items():
        try:
            payload = _git_blob(root, relative)
            opening_texts[relative] = payload.decode()
        except (UnicodeError, ValueError) as error:
            findings.append(str(error))
            continue
        if len(payload.splitlines()) != lines or len(payload) != size or _sha256(payload) != digest:
            findings.append(f"immutable opening source identity drifted: {relative}")
    for relative, (lines, size, digest) in SOURCES.items():
        try:
            payload, text = _read_regular(root, relative)
        except (OSError, UnicodeError, ValueError) as error:
            findings.append(str(error))
            continue
        texts[relative] = text
        if len(payload.splitlines()) != lines:
            findings.append(f"closing source line count drifted: {relative}")
        if len(payload) != size:
            findings.append(f"closing source byte count drifted: {relative}")
        if _sha256(payload) != digest:
            findings.append(f"closing source SHA-256 drifted: {relative}")

    source = texts.get(SOURCE)
    opening = opening_texts.get(SOURCE)
    if source is None or opening is None:
        return findings
    try:
        aliases, slots, ranges, uses, types, slot_rows = _alias_contract(source)
    except ValueError as error:
        findings.append(str(error))
        return findings
    for label, rows, expected_count, expected_hash in (
        ("use alias", uses, USE_COUNT, USE_SHA256),
        ("type alias", types, TYPE_COUNT, TYPE_SHA256),
        ("slot constant", slot_rows, SLOT_COUNT, SLOT_SHA256),
    ):
        if len(rows) != expected_count or _rows_sha256(rows) != expected_hash:
            findings.append(f"{label} inventory drifted")
    try:
        marker = '    const BROKER_MAGIC_V1: [u8; 8] = *b"IRPBRK01";'
        opening_marker = opening.index(marker)
        current_marker = source.index(marker)
        opening_tokens = _tokens(opening[:opening_marker])
        current_tokens = _tokens(
            source[:current_marker],
            skip_ranges=ranges,
            aliases=aliases,
            slots=slots,
        )
    except ValueError as error:
        findings.append(str(error))
    else:
        token_digest = _sha256("\0".join(current_tokens).encode())
        if (
            opening_tokens != current_tokens
            or len(current_tokens) != ALIAS_PREFIX_TOKENS
            or token_digest != ALIAS_PREFIX_SHA256
        ):
            findings.append("expanded alias-prefix semantic tokens drifted")

    inventory_cases: list[list[object]] = []
    inventory_external: list[dict[str, object]] = []
    try:
        asset_payload, asset_text = _read_regular(root, ASSET)
    except (OSError, UnicodeError, ValueError) as error:
        findings.append(str(error))
        return findings
    if len(asset_payload) != ASSET_BYTES or _sha256(asset_payload) != ASSET_SHA256:
        findings.append("broker logical-case inventory byte identity drifted")
    asset_rows = asset_text.splitlines()
    if not asset_rows or tuple(asset_rows[0].split("\t")) != ASSET_HEADER:
        findings.append("broker logical-case inventory header drifted")
    else:
        for line_number, line in enumerate(asset_rows[1:], start=2):
            fields = line.split("\t")
            if len(fields) != len(ASSET_HEADER) or any(not field for field in fields):
                findings.append(
                    f"broker logical-case inventory row {line_number} is malformed"
                )
                continue
            kind, case_id, name, source_label, attr, body, assertions, count, raw_lines, raw_bytes, raw_sha = fields
            try:
                assertion_count = int(count)
            except ValueError:
                findings.append(
                    f"broker logical-case inventory row {line_number} has invalid assertion count"
                )
                continue
            if kind == "registry" and (raw_lines, raw_bytes, raw_sha) == ("-", "-", "-"):
                inventory_cases.append(
                    [
                        case_id,
                        name,
                        source_label,
                        attr,
                        body,
                        assertions,
                        assertion_count,
                    ]
                )
            elif kind == "external" and case_id == "-":
                try:
                    parsed_raw_lines = int(raw_lines)
                    parsed_raw_bytes = int(raw_bytes)
                except ValueError:
                    findings.append(
                        f"broker logical-case inventory row {line_number} has invalid raw accounting"
                    )
                    continue
                inventory_external.append(
                    {
                        "assertion_count": assertion_count,
                        "assertion_sha256": assertions,
                        "attr_sha256": attr,
                        "body_sha256": body,
                        "name": name,
                        "raw_bytes": parsed_raw_bytes,
                        "raw_lines": parsed_raw_lines,
                        "raw_sha256": raw_sha,
                        "source": source_label,
                    }
                )
            else:
                findings.append(
                    f"broker logical-case inventory row {line_number} has invalid kind fields"
                )

    all_cases: list[list[object]] = []
    external_cases: list[dict[str, object]] = []
    residual: list[str] = []
    macro_texts: list[str] = []
    for relative in SOURCES:
        text = texts.get(relative)
        if text is None:
            continue
        source_label = str(relative.relative_to(SOURCE_DIRECTORY))
        try:
            calls, call_ranges = _logical_calls(text, source_label)
            wrappers, wrapper_ranges = _external_cases(text, source_label)
            macros = _macro_ranges(text)
            tokens = _residual_tokens(text, [*call_ranges, *wrapper_ranges, *macros])
        except ValueError as error:
            findings.append(f"{relative}: {error}")
            continue
        all_cases.extend(calls)
        external_cases.extend(wrappers)
        residual.append(f"FILE:{relative}")
        residual.extend(tokens)
        macro_texts.extend(text[start:end] for start, end in macros)

    if len(all_cases) != REGISTRY_CASES:
        findings.append(
            f"typed broker logical-case count drifted: {len(all_cases)}"
        )
    expected_ids = [f"broker_case_{index:04d}" for index in range(1, REGISTRY_CASES + 1)]
    if [str(case[0]) for case in all_cases] != expected_ids:
        findings.append("typed broker stable-ID order drifted")
    if len({str(case[1]) for case in all_cases}) != REGISTRY_CASES:
        findings.append("typed broker opening names are not unique")
    derived_aggregates = {
        "inventory": _json_sha(all_cases),
        "names": _json_sha([case[1] for case in all_cases]),
        "attrs": _json_sha([case[3] for case in all_cases]),
        "bodies": _json_sha([case[4] for case in all_cases]),
        "assertions": _json_sha([[case[5], case[6]] for case in all_cases]),
        "external": _json_sha(list(EXTERNAL_NAMES)),
    }
    if derived_aggregates != INTERNAL_AGGREGATES:
        findings.append("typed broker attrs/body/assertion inventory drifted")
    if sum(int(case[6]) for case in all_cases) != INTERNAL_ASSERTION_COUNT:
        findings.append("typed broker assertion count drifted")
    if inventory_cases != all_cases:
        findings.append("typed broker cases do not match the checked inventory")

    by_external_name = {str(case["name"]): case for case in external_cases}
    ordered_external = [
        by_external_name[name] for name in EXTERNAL_NAMES if name in by_external_name
    ]
    if len(by_external_name) != EXTERNAL_WRAPPERS or len(ordered_external) != EXTERNAL_WRAPPERS:
        findings.append("literal external-wrapper inventory drifted")
    if inventory_external != ordered_external:
        findings.append("literal external wrappers are not byte-identical")
    if sum(int(case["assertion_count"]) for case in ordered_external) + INTERNAL_ASSERTION_COUNT != ASSERTION_COUNT:
        findings.append("composite broker assertion accounting drifted")

    residual_digest = _sha256("\0".join(residual).encode())
    if len(residual) != RESIDUAL_TOKENS or residual_digest != RESIDUAL_SHA256:
        findings.append("broker production/non-case residual token inventory drifted")
    if len(macro_texts) != MACRO_BINDING_COUNT:
        findings.append("broker logical-case macro cardinality drifted")
    for digest in INTERNAL_AGGREGATES.values():
        if sum(macro.count(digest) for macro in macro_texts) != MACRO_BINDING_COUNT:
            findings.append(f"broker logical-case source binding drifted: {digest}")
    if any(not re.search(r"\b169,\s*\n?\s*\);", macro) for macro in macro_texts):
        findings.append("broker logical-case total binding drifted")

    try:
        _, automation = _read_regular(root, RELEASE_AUTOMATION)
    except (OSError, UnicodeError, ValueError) as error:
        findings.append(str(error))
    else:
        selector = re.search(
            r'"crates/irohad/src/runtime_provider_broker/server_source_tests\.rs"'
            r"\s*:\s*\((?P<body>.*?)\n\s*\),",
            automation,
            re.DOTALL,
        )
        wrapper_names = () if selector is None else tuple(
            re.findall(r'"([A-Za-z_][A-Za-z0-9_]*)"', selector.group("body"))
        )
        if wrapper_names != RELEASE_AUTOMATION_WRAPPERS:
            findings.append("release-automation broker wrapper selectors drifted")
    return findings


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    args = parser.parse_args()
    findings = check(args.root)
    if findings:
        for finding in findings:
            print(f"ERROR: {finding}", file=sys.stderr)
        return 1
    print(
        "runtime-provider-broker-aliases: ok "
        f"(aliases={USE_COUNT + TYPE_COUNT}, slots={SLOT_COUNT}, "
        f"logical_cases={LOGICAL_CASES}, assertions={ASSERTION_COUNT}, "
        f"family_net_rust_lines=-{REGISTRY_NET_REDUCTION}, "
        f"head_net_rust_lines=-{HEAD_NET_REDUCTION})"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
