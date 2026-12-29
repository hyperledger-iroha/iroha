#!/usr/bin/env python3
"""Verify the source-bound SoraFS reputation-runtime test registry."""

from __future__ import annotations

import argparse
from collections import Counter
import csv
import hashlib
import json
import re
import sys
from pathlib import Path
from typing import NamedTuple


ROOT = Path(__file__).resolve().parents[1]
MAIN = Path("crates/sorafs_node/src/reputation/runtime.rs")
PUBLICATION = Path(
    "crates/sorafs_node/src/reputation/runtime/tests/publication_admission.rs"
)
OPERATION = Path("crates/sorafs_node/src/reputation/runtime_operation_binding_tests.rs")
ASSET = Path(
    "crates/sorafs_node/src/reputation/runtime/"
    "reputation_runtime_logical_case_inventory.v1.tsv"
)
SOURCES = {
    MAIN: (
        10_201,
        583_542,
        "850a2db771a010bd119886aeb381d2718bbc12b90dcfcdd303b127c093773694",
    ),
    PUBLICATION: (
        16,
        12_661,
        "021f174e15373797aa201fb5ab4150f3b0677b44fc7c84785d120a84316ebc32",
    ),
    OPERATION: (
        5,
        1_967,
        "761fcd17fa73d50e5eb16550d0e08aef6f815b81bdd0bd71b0898789d1b6533b",
    ),
}
OPENING_SOURCES = {
    MAIN: (
        13_502,
        576_588,
        "6a639621a633d1bd72cda5a88068879fd639f8cd8900d0c42ff535cc237b17e6",
    ),
    PUBLICATION: (
        344,
        11_711,
        "8a7f0375f247268c5eb6bda300322e026c9161da7f524acdfc9cc995ceee0359",
    ),
    OPERATION: (
        41,
        1_226,
        "550cdbab0e37f67e9cb6fb35cdbe0ee3069083d39386fa728ca71a859f152df8",
    ),
}
OPENING_LINES = 13_887
OPENING_BYTES = 589_525
CLOSING_LINES = 10_222
CLOSING_BYTES = 598_170
GROSS_DELETED_LINES = 3_788
REPLACEMENT_LINES = 123
NET_REDUCTION = 3_665
OPENING_MANIFEST_SHA256 = (
    "dbc8f8be656252c11af366b5c1bbd88117ba80292a0e6ccff7c762076fb266b2"
)
CLOSING_MANIFEST_SHA256 = (
    "989590887127c12a83b21601ca1ddbf47ea66ae1f1dcbb2d3393a741bfce9011"
)

ASSET_LINES = 85
ASSET_BYTES = 54_126
ASSET_SHA256 = "55b8abd3e9836843e858be6c79eab002c671d5abc94693169e5cc8a65961ca9b"
LOGICAL_CASES = 70
REGISTRY_CASES = 69
EXTERNAL_CASES = 1
BODY_LINES = 3_720
BODY_BYTES = 183_522
ASSERTIONS = 767
AGGREGATES = {
    "inventory": "e6854ba19987a8c4d60bb386cec8dd2d311f25dd293dffc52cbd658ce26b365d",
    "names": "4e38f25960abb47d790024749edc381d81642f0117b085991deb74c46f7ef58d",
    "attrs": "755293ce78e8259bc1c9fd1110d51106ea2e74ec3f6707557b829a855ad3a141",
    "signatures": "3ab28961a7a6b55a57370aca43d574cee6ff463386a110f6b0126927e531c2d5",
    "bodies": "5c6d9979890b5676ced2f045073c49543e13a3566803ccea9d0cd5393b66284f",
    "assertions": "d958a052f9009e0afb12d91f9ef349a793038033e98ab5fccf5968e9ce84b543",
    "external": "ad369b609dc018a2e981cd9f63f2334cfb5cd745fc418543a4bf8e018070c068",
}
SEMANTIC_BODY_INVENTORY_SHA256 = (
    "77ed7f1f64006eeeb927774b64d0ef76efd32f340320d4d57df4c5adf68cc9e7"
)
ASSERTION_CALLEES = Counter(
    {
        "assert": 29,
        "assert_eq": 106,
        "assert_ne": 9,
        "assert_source_replay_rejected_without_mutation": 2,
        "expect": 407,
        "expect_err": 1,
        "panic": 16,
        "reputation_runtime_exact_check": 196,
        "unreachable": 1,
    }
)
PATH_CASE_COUNTS = {MAIN: 63, PUBLICATION: 5, OPERATION: 2}
EXTERNAL_WRAPPERS = {
    "publication_construction_rejects_same_key_different_peer_qualification"
}
EXPECTED_SELECTOR_HITS = {
    "publication_construction_rejects_same_key_different_peer_qualification": {
        "scripts/tests/check_sorafs_rollout_gate_contract_test.py"
    }
}
SELECTOR_INPUTS = {
    Path(path) for paths in EXPECTED_SELECTOR_HITS.values() for path in paths
}
OPERATIONAL_ROOTS = (".github", "ci", "scripts", "formal", "specs", "pytests")
OWNED_NON_SELECTORS = {
    str(MAIN),
    str(PUBLICATION),
    str(OPERATION),
    str(ASSET),
    "scripts/check_sorafs_reputation_runtime_logical_registry.py",
    "scripts/tests/check_sorafs_reputation_runtime_logical_registry_test.py",
}
EXPECTED_EDGES = {
    'mod publication_admission;': 1,
    'include!("runtime_operation_binding_tests.rs");': 1,
}
INVENTORY_INCLUDE = (
    'include_str!("runtime/reputation_runtime_logical_case_inventory.v1.tsv")'
)
RESIDUAL_TOKENS = 47_850
RESIDUAL_TOKEN_SHA256 = (
    "5557ba70a770127ef74d2a9ad235210eb62f63bc042f056097b43c82551626eb"
)

FIELDS = (
    "target_id",
    "opening_name",
    "full_name",
    "source_path",
    "path_ordinal",
    "logical_ordinal",
    "disposition",
    "opening_line",
    "attrs_json",
    "attr_sha256",
    "signature",
    "signature_sha256",
    "body_bytes",
    "body_lines",
    "body_raw_sha256",
    "body_token_sha256",
    "assertion_sha256",
    "assertion_count",
    "assertion_callees_json",
)
INTERNAL_PREFIX = re.compile(
    rb"reputation_runtime_logical_case!\(\s*#\[test\]\s*"
    rb"(?P<id>reputation_runtime_case_\d{4})\s*,\s*"
    rb'"(?P<name>[A-Za-z_][A-Za-z0-9_]*)"\s*,\s*'
    rb'"(?P<path>crates/sorafs_node/src/reputation/[^"]+)"\s*,\s*'
    rb'"(?P<attr>[0-9a-f]{64})"\s*,\s*"(?P<signature>[0-9a-f]{64})"\s*,\s*'
    rb'"(?P<body>[0-9a-f]{64})"\s*,\s*"(?P<assertion>[0-9a-f]{64})"\s*,\s*'
    rb"(?P<count>\d+)\s*=>\s*$",
    re.DOTALL,
)
EXTERNAL_PREFIX = re.compile(
    rb"reputation_runtime_external_case_body!\(\s*"
    rb'"(?P<name>[A-Za-z_][A-Za-z0-9_]*)"\s*,\s*'
    rb'"(?P<path>crates/sorafs_node/src/reputation/[^"]+)"\s*,\s*'
    rb'"(?P<attr>[0-9a-f]{64})"\s*,\s*"(?P<signature>[0-9a-f]{64})"\s*,\s*'
    rb'"(?P<body>[0-9a-f]{64})"\s*,\s*"(?P<assertion>[0-9a-f]{64})"\s*,\s*'
    rb"(?P<count>\d+)\s*=>\s*$",
    re.DOTALL,
)


class Token(NamedTuple):
    """One trivia-free Rust lexical token with byte offsets."""

    text: bytes
    start: int
    end: int


class Invocation(NamedTuple):
    """One typed logical-case macro invocation."""

    kind: str
    start_token: int
    end_token: int
    body_tokens: tuple[bytes, ...]
    metadata: dict[str, str]


MULTI_PUNCT = tuple(
    sorted(
        {
            b"...", b"..=", b"<<=", b">>=", b"::", b"=>", b"->", b"==",
            b"!=", b"<=", b">=", b"&&", b"||", b"+=", b"-=", b"*=", b"/=",
            b"%=", b"^=", b"&=", b"|=", b"<<", b">>", b"..",
        },
        key=len,
        reverse=True,
    )
)
PUNCT = b"(){}[]!,:;.=+-*/%&|^<>?@#~$"


def _sha256(payload: bytes) -> str:
    return hashlib.sha256(payload).hexdigest()


def _json_sha(value: object) -> str:
    return _sha256(json.dumps(value, separators=(",", ":")).encode())


def _read_regular(root: Path, relative: Path) -> tuple[bytes, str]:
    path = root / relative
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"missing or non-regular file: {relative}")
    resolved = path.resolve(strict=True)
    try:
        resolved.relative_to(root)
    except ValueError as error:
        raise ValueError(f"file escapes repository root: {relative}") from error
    payload = path.read_bytes()
    return payload, payload.decode()


def _scan_tokens(source: bytes) -> list[Token]:
    tokens: list[Token] = []
    index = 0
    size = len(source)
    while index < size:
        byte = source[index]
        if byte in b" \t\r\n":
            index += 1
            continue
        if source.startswith(b"//", index):
            end = source.find(b"\n", index + 2)
            index = size if end < 0 else end + 1
            continue
        if source.startswith(b"/*", index):
            depth = 1
            cursor = index + 2
            while cursor < size and depth:
                if source.startswith(b"/*", cursor):
                    depth += 1
                    cursor += 2
                elif source.startswith(b"*/", cursor):
                    depth -= 1
                    cursor += 2
                else:
                    cursor += 1
            if depth:
                raise ValueError("unterminated block comment")
            index = cursor
            continue
        raw_prefix = next(
            (len(prefix) for prefix in (b"br", b"cr", b"r") if source.startswith(prefix, index)),
            None,
        )
        if raw_prefix is not None:
            cursor = index + raw_prefix
            hashes = 0
            while cursor < size and source[cursor : cursor + 1] == b"#":
                hashes += 1
                cursor += 1
            if cursor < size and source[cursor : cursor + 1] == b'"':
                closing = b'"' + b"#" * hashes
                end = source.find(closing, cursor + 1)
                if end < 0:
                    raise ValueError("unterminated raw string")
                end += len(closing)
                tokens.append(Token(source[index:end], index, end))
                index = end
                continue
        prefix = 1 if byte in (ord("b"), ord("c")) and index + 1 < size else 0
        quote_at = index + prefix
        quote = source[quote_at] if quote_at < size else None
        if quote not in (ord('"'), ord("'")):
            prefix = 0
            quote_at = index
            quote = byte if byte in (ord('"'), ord("'")) else None
        if quote == ord("'") and prefix == 0:
            cursor = index + 1
            if cursor < size and (
                source[cursor : cursor + 1].isalpha()
                or source[cursor : cursor + 1] == b"_"
            ):
                while cursor < size and (
                    source[cursor : cursor + 1].isalnum()
                    or source[cursor : cursor + 1] == b"_"
                ):
                    cursor += 1
                if cursor >= size or source[cursor : cursor + 1] != b"'":
                    tokens.append(Token(source[index:cursor], index, cursor))
                    index = cursor
                    continue
        if quote is not None:
            cursor = quote_at + 1
            escaped = False
            while cursor < size:
                current = source[cursor]
                cursor += 1
                if escaped:
                    escaped = False
                elif current == ord("\\"):
                    escaped = True
                elif current == quote:
                    break
            else:
                raise ValueError("unterminated quoted literal")
            tokens.append(Token(source[index:cursor], index, cursor))
            index = cursor
            continue
        multi = next((item for item in MULTI_PUNCT if source.startswith(item, index)), None)
        if multi is not None:
            end = index + len(multi)
            tokens.append(Token(multi, index, end))
            index = end
            continue
        if byte in PUNCT:
            tokens.append(Token(source[index : index + 1], index, index + 1))
            index += 1
            continue
        end = index + 1
        while end < size and source[end] not in b" \t\r\n" + PUNCT:
            if source.startswith(b"//", end) or source.startswith(b"/*", end):
                break
            end += 1
        tokens.append(Token(source[index:end], index, end))
        index = end
    return tokens


def _matching(tokens: list[Token], opening: int) -> int:
    pairs = {b"(": b")", b"{": b"}", b"[": b"]"}
    stack: list[bytes] = []
    for index in range(opening, len(tokens)):
        token = tokens[index].text
        if token in pairs:
            stack.append(pairs[token])
        elif stack and token == stack[-1]:
            stack.pop()
            if not stack:
                return index
    raise ValueError("unbalanced Rust delimiter")


def _invocations(source: bytes) -> tuple[list[Token], list[Invocation]]:
    tokens = _scan_tokens(source)
    invocations: list[Invocation] = []
    kinds = {
        b"reputation_runtime_logical_case": ("internal", INTERNAL_PREFIX),
        b"reputation_runtime_external_case_body": ("external", EXTERNAL_PREFIX),
    }
    for index in range(len(tokens) - 3):
        entry = kinds.get(tokens[index].text)
        if entry is None or tokens[index + 1].text != b"!" or tokens[index + 2].text != b"(":
            continue
        end = _matching(tokens, index + 2)
        arrow = next(
            (
                cursor
                for cursor in range(index + 3, end)
                if tokens[cursor].text == b"=>"
            ),
            None,
        )
        if arrow is None or arrow + 1 >= end or tokens[arrow + 1].text != b"{":
            raise ValueError(f"malformed {entry[0]} logical-case invocation")
        body_end = _matching(tokens, arrow + 1)
        if body_end != end - 1:
            raise ValueError(f"logical-case body is not the final macro argument: {entry[0]}")
        prefix = source[tokens[index].start : tokens[arrow + 1].start]
        match = entry[1].fullmatch(prefix)
        if match is None:
            raise ValueError(f"malformed typed metadata for {entry[0]} logical case")
        metadata = {
            key: value.decode() for key, value in match.groupdict().items() if value is not None
        }
        final = end + 1 if end + 1 < len(tokens) and tokens[end + 1].text == b";" else end
        invocations.append(
            Invocation(
                entry[0],
                index,
                final,
                tuple(token.text for token in tokens[arrow + 1 : body_end + 1]),
                metadata,
            )
        )
    return tokens, invocations


def _macro_definition_ranges(tokens: list[Token]) -> list[tuple[int, int]]:
    names = {
        b"reputation_runtime_logical_case_binding",
        b"reputation_runtime_logical_case",
        b"reputation_runtime_external_case_body",
    }
    ranges = []
    for index in range(len(tokens) - 4):
        if (
            tokens[index].text == b"macro_rules"
            and tokens[index + 1].text == b"!"
            and tokens[index + 2].text in names
            and tokens[index + 3].text == b"{"
        ):
            end = _matching(tokens, index + 3)
            start = index
            prefix = [b"#", b"[", b"cfg", b"(", b"test", b")", b"]"]
            if index >= len(prefix) and [
                token.text for token in tokens[index - len(prefix) : index]
            ] == prefix:
                start -= len(prefix)
            ranges.append((start, end))
    return ranges


def _external_function_ranges(tokens: list[Token]) -> list[tuple[int, int]]:
    ranges = []
    for index in range(len(tokens) - 8):
        if [token.text for token in tokens[index : index + 4]] != [b"#", b"[", b"test", b"]"]:
            continue
        if tokens[index + 4].text != b"fn":
            continue
        name = tokens[index + 5].text.decode(errors="ignore")
        if name not in EXTERNAL_WRAPPERS:
            continue
        body = next(
            (cursor for cursor in range(index + 6, len(tokens)) if tokens[cursor].text == b"{"),
            None,
        )
        if body is None:
            raise ValueError(f"missing body for external wrapper {name}")
        ranges.append((index, _matching(tokens, body)))
    return ranges


def _residual(source: bytes) -> list[bytes]:
    tokens, invocations = _invocations(source)
    excluded = [(case.start_token, case.end_token) for case in invocations if case.kind == "internal"]
    excluded.extend(_external_function_ranges(tokens))
    excluded.extend(_macro_definition_ranges(tokens))
    return [
        token.text
        for index, token in enumerate(tokens)
        if not any(start <= index <= end for start, end in excluded)
    ]


def _asset(text: str) -> tuple[dict[str, str], list[dict[str, str]]]:
    lines = text.splitlines()
    headers = {}
    table = []
    for line in lines:
        if line.startswith("# "):
            key, separator, value = line[2:].partition("=")
            if not separator or key in headers:
                raise ValueError("malformed or duplicate logical inventory header")
            headers[key] = value
        elif line:
            table.append(line)
    reader = csv.DictReader(table, delimiter="\t")
    if tuple(reader.fieldnames or ()) != FIELDS:
        raise ValueError("logical inventory column schema drifted")
    return headers, list(reader)


def _selector_hits(root: Path, names: set[str]) -> dict[str, set[str]]:
    hits: dict[str, set[str]] = {}
    needles = {name: name.encode() for name in names}
    for top in OPERATIONAL_ROOTS:
        directory = root / top
        if not directory.is_dir():
            continue
        for path in directory.rglob("*"):
            if path.is_symlink() or not path.is_file():
                continue
            relative = str(path.relative_to(root))
            if relative in OWNED_NON_SELECTORS:
                continue
            try:
                payload = path.read_bytes()
            except OSError:
                continue
            for name, needle in needles.items():
                if needle in payload:
                    hits.setdefault(name, set()).add(relative)
    return hits


def check(root: Path) -> list[str]:
    """Return deterministic reputation-runtime registry violations."""

    root = root.resolve()
    errors: list[str] = []
    opening_manifest = [
        [str(path), lines, size, digest]
        for path, (lines, size, digest) in OPENING_SOURCES.items()
    ]
    closing_manifest = [
        [str(path), lines, size, digest]
        for path, (lines, size, digest) in SOURCES.items()
    ]
    if _json_sha(opening_manifest) != OPENING_MANIFEST_SHA256:
        errors.append("opening source manifest evidence drifted")
    if _json_sha(closing_manifest) != CLOSING_MANIFEST_SHA256:
        errors.append("closing source manifest evidence drifted")
    if sum(item[0] for item in OPENING_SOURCES.values()) != OPENING_LINES:
        errors.append("opening Rust-line evidence drifted")
    if sum(item[1] for item in OPENING_SOURCES.values()) != OPENING_BYTES:
        errors.append("opening source-byte evidence drifted")
    if sum(item[0] for item in SOURCES.values()) != CLOSING_LINES:
        errors.append("closing Rust-line evidence drifted")
    if sum(item[1] for item in SOURCES.values()) != CLOSING_BYTES:
        errors.append("closing source-byte evidence drifted")
    if OPENING_LINES - GROSS_DELETED_LINES + REPLACEMENT_LINES != CLOSING_LINES:
        errors.append("gross/replacement/closing line accounting drifted")
    if GROSS_DELETED_LINES - REPLACEMENT_LINES != NET_REDUCTION:
        errors.append("net Rust-line accounting drifted")

    payloads: dict[Path, bytes] = {}
    texts: dict[Path, str] = {}
    all_invocations: list[Invocation] = []
    residual: list[bytes] = []
    for relative, (lines, size, digest) in SOURCES.items():
        try:
            payload, text = _read_regular(root, relative)
        except (OSError, UnicodeError, ValueError) as error:
            errors.append(str(error))
            continue
        payloads[relative] = payload
        texts[relative] = text
        if payload.count(b"\n") != lines:
            errors.append(f"{relative}: line count drifted")
        if len(payload) != size:
            errors.append(f"{relative}: byte count drifted")
        if _sha256(payload) != digest:
            errors.append(f"{relative}: SHA-256 mismatch")
        try:
            _, invocations = _invocations(payload)
            all_invocations.extend(invocations)
            residual.extend(_residual(payload))
        except ValueError as error:
            errors.append(f"{relative}: {error}")
    if len(residual) != RESIDUAL_TOKENS:
        errors.append(f"production/non-case residual has {len(residual)} tokens, expected {RESIDUAL_TOKENS}")
    if _sha256(b"\0".join(residual)) != RESIDUAL_TOKEN_SHA256:
        errors.append("production/non-case residual token digest drifted")

    main_text = texts.get(MAIN, "")
    for edge, expected in EXPECTED_EDGES.items():
        actual = main_text.count(edge)
        if actual != expected:
            errors.append(f"direct Rust closure edge {edge!r} occurs {actual}, expected {expected}")
    modules = re.findall(r"(?m)^\s*mod\s+([A-Za-z_][A-Za-z0-9_]*)\s*;", main_text)
    if modules != ["publication_admission"]:
        errors.append(f"direct Rust module closure drifted: {modules!r}")
    includes = re.findall(r'include!\s*\(\s*"([^"]+)"\s*\)\s*;', main_text)
    if includes != ["runtime_operation_binding_tests.rs"]:
        errors.append(f"direct Rust include closure drifted: {includes!r}")
    if main_text.count(INVENTORY_INCLUDE) != 1:
        errors.append("logical inventory must have exactly one source consumer")
    for macro in (
        "reputation_runtime_logical_case_binding",
        "reputation_runtime_logical_case",
        "reputation_runtime_external_case_body",
    ):
        if len(re.findall(rf"macro_rules!\s+{re.escape(macro)}\s*\{{", main_text)) != 1:
            errors.append(f"macro definition cardinality drifted: {macro}")

    try:
        asset_payload, asset_text = _read_regular(root, ASSET)
    except (OSError, UnicodeError, ValueError) as error:
        errors.append(str(error))
        return errors
    if len(asset_payload) != ASSET_BYTES:
        errors.append(f"{ASSET}: byte count drifted")
    if len(asset_payload.splitlines()) != ASSET_LINES:
        errors.append(f"{ASSET}: line count drifted")
    if _sha256(asset_payload) != ASSET_SHA256:
        errors.append(f"{ASSET}: SHA-256 mismatch")
    try:
        headers, rows = _asset(asset_text)
    except ValueError as error:
        errors.append(str(error))
        return errors
    expected_headers = {
        "schema": "1",
        "opening_commit": "1db922ca891cf0f1ec8c8487b0975bc6a875c141",
        "opening_family_rust_lines": str(OPENING_LINES),
        "opening_source_manifest_sha256": OPENING_MANIFEST_SHA256,
        "logical_cases": str(LOGICAL_CASES),
        "registry_cases": str(REGISTRY_CASES),
        "external_wrappers": str(EXTERNAL_CASES),
        **{f"{key}_sha256": value for key, value in AGGREGATES.items()},
    }
    if headers != expected_headers:
        errors.append("logical inventory header evidence drifted")
    if len(rows) != LOGICAL_CASES:
        errors.append(f"logical inventory has {len(rows)} rows, expected {LOGICAL_CASES}")
        return errors
    registry = [row for row in rows if row["disposition"] == "registry"]
    external = [row for row in rows if row["disposition"] == "external_wrapper"]
    if len(registry) != REGISTRY_CASES or len(external) != EXTERNAL_CASES:
        errors.append("registry/external logical partition drifted")
    if any(row["disposition"] not in {"registry", "external_wrapper"} for row in rows):
        errors.append("unsupported logical-case disposition")
    expected_ids = [f"reputation_runtime_case_{index:04d}" for index in range(1, REGISTRY_CASES + 1)]
    if [row["target_id"] for row in registry] != expected_ids:
        errors.append("stable internal IDs drifted")
    if {row["opening_name"] for row in external} != EXTERNAL_WRAPPERS:
        errors.append("external wrapper inventory drifted")
    if any(row["target_id"] != row["opening_name"] for row in external):
        errors.append("external wrapper no longer retains its literal name")
    if [row["logical_ordinal"] for row in rows] != [str(index) for index in range(1, LOGICAL_CASES + 1)]:
        errors.append("logical opening order drifted")
    if len({row["opening_name"] for row in rows}) != LOGICAL_CASES:
        errors.append("logical opening names are not unique")
    if Counter(Path(row["source_path"]) for row in rows) != Counter(PATH_CASE_COUNTS):
        errors.append("logical source-path partition drifted")
    for path, expected in PATH_CASE_COUNTS.items():
        ordinals = [row["path_ordinal"] for row in rows if row["source_path"] == str(path)]
        if ordinals != [str(index) for index in range(1, expected + 1)]:
            errors.append(f"per-path logical order drifted: {path}")

    assertion_callees: Counter[str] = Counter()
    sha_fields = (
        "attr_sha256", "signature_sha256", "body_raw_sha256",
        "body_token_sha256", "assertion_sha256",
    )
    numeric_fields = (
        "path_ordinal", "logical_ordinal", "opening_line", "body_bytes",
        "body_lines", "assertion_count",
    )
    for row in rows:
        name = row["opening_name"]
        try:
            numbers = {field: int(row[field]) for field in numeric_fields}
            attrs = json.loads(row["attrs_json"])
            callees = json.loads(row["assertion_callees_json"])
        except (ValueError, json.JSONDecodeError):
            errors.append(f"{name}: malformed typed inventory evidence")
            continue
        if any(value < 0 for value in numbers.values()):
            errors.append(f"{name}: negative numeric evidence")
        if any(not re.fullmatch(r"[0-9a-f]{64}", row[field]) for field in sha_fields):
            errors.append(f"{name}: invalid SHA-256 evidence")
        if attrs != ["#[test]"] or _json_sha(attrs) != row["attr_sha256"]:
            errors.append(f"{name}: exact test attributes drifted")
        signature = f"fn {name}()"
        if row["signature"] != signature or _sha256(signature.encode()) != row["signature_sha256"]:
            errors.append(f"{name}: exact signature evidence drifted")
        if not isinstance(callees, dict) or not all(
            isinstance(key, str) and isinstance(value, int) and value >= 0
            for key, value in callees.items()
        ):
            errors.append(f"{name}: malformed assertion/outcome inventory")
        elif sum(callees.values()) != numbers["assertion_count"]:
            errors.append(f"{name}: assertion/outcome count drifted")
        else:
            assertion_callees.update(callees)
    if assertion_callees != ASSERTION_CALLEES:
        errors.append("ordered assertion/outcome callee inventory drifted")
    if sum(int(row["assertion_count"]) for row in rows) != ASSERTIONS:
        errors.append("assertion/outcome total drifted")
    if sum(int(row["body_bytes"]) for row in rows) != BODY_BYTES:
        errors.append("opening logical body-byte total drifted")
    if sum(int(row["body_lines"]) for row in rows) != BODY_LINES:
        errors.append("opening logical body-line total drifted")

    cases = [[row[field] for field in FIELDS] for row in rows]
    derived = {
        "inventory": _json_sha(cases),
        "names": _json_sha([row["opening_name"] for row in rows]),
        "attrs": _json_sha([[row["attrs_json"], row["attr_sha256"]] for row in rows]),
        "signatures": _json_sha([[row["signature"], row["signature_sha256"]] for row in rows]),
        "bodies": _json_sha([
            [row["body_bytes"], row["body_lines"], row["body_raw_sha256"], row["body_token_sha256"]]
            for row in rows
        ]),
        "assertions": _json_sha([
            [row["assertion_sha256"], row["assertion_count"], row["assertion_callees_json"]]
            for row in rows
        ]),
        "external": _json_sha(sorted(EXTERNAL_WRAPPERS)),
    }
    if derived != AGGREGATES:
        errors.append("logical inventory aggregate hashes drifted")
    semantic_body_inventory = _sha256(
        b"\0".join(bytes.fromhex(row["body_token_sha256"]) for row in rows)
    )
    if semantic_body_inventory != SEMANTIC_BODY_INVENTORY_SHA256:
        errors.append("semantic body inventory evidence drifted")

    internal_calls = [case for case in all_invocations if case.kind == "internal"]
    external_calls = [case for case in all_invocations if case.kind == "external"]
    if len(internal_calls) != REGISTRY_CASES:
        errors.append(f"found {len(internal_calls)} typed internal cases, expected {REGISTRY_CASES}")
    if len(external_calls) != EXTERNAL_CASES:
        errors.append(f"found {len(external_calls)} typed external bodies, expected {EXTERNAL_CASES}")
    observed_internal = {
        case.metadata["id"]: (
            case.metadata["name"], case.metadata["path"], case.metadata["attr"],
            case.metadata["signature"], case.metadata["body"], case.metadata["assertion"],
            int(case.metadata["count"]), _sha256(b"\0".join(case.body_tokens)),
        )
        for case in internal_calls
    }
    expected_internal = {
        row["target_id"]: (
            row["opening_name"], row["source_path"], row["attr_sha256"],
            row["signature_sha256"], row["body_token_sha256"], row["assertion_sha256"],
            int(row["assertion_count"]), row["body_token_sha256"],
        )
        for row in registry
    }
    if observed_internal != expected_internal:
        errors.append("typed internal source bodies do not match inventory")
    observed_external = {
        case.metadata["name"]: (
            case.metadata["path"], case.metadata["attr"], case.metadata["signature"],
            case.metadata["body"], case.metadata["assertion"], int(case.metadata["count"]),
            _sha256(b"\0".join(case.body_tokens)),
        )
        for case in external_calls
    }
    expected_external = {
        row["opening_name"]: (
            row["source_path"], row["attr_sha256"], row["signature_sha256"],
            row["body_token_sha256"], row["assertion_sha256"], int(row["assertion_count"]),
            row["body_token_sha256"],
        )
        for row in external
    }
    if observed_external != expected_external:
        errors.append("typed external source body does not match inventory")
    for row in external:
        source = texts.get(Path(row["source_path"]), "")
        literal = re.findall(
            rf"(?m)^#\[test\]\nfn\s+{re.escape(row['opening_name'])}\s*\(\)\s*\{{",
            source,
        )
        if len(literal) != 1:
            errors.append(f"external wrapper {row['opening_name']!r} is not an exact literal function")
    for row in registry:
        source = texts.get(Path(row["source_path"]), "")
        if re.search(rf"(?m)^\s*fn\s+{re.escape(row['opening_name'])}\s*\(", source):
            errors.append(f"internal opening name {row['opening_name']!r} remains a literal function")

    selector_hits = _selector_hits(root, {row["opening_name"] for row in rows})
    if selector_hits != EXPECTED_SELECTOR_HITS:
        errors.append(
            "operational/source selectors drifted: "
            + json.dumps({key: sorted(value) for key, value in sorted(selector_hits.items())})
        )
    for digest in (*AGGREGATES.values(), ASSET_SHA256):
        if main_text.count(digest) != 1:
            errors.append(f"source binding for digest {digest} drifted")
    return errors


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT)
    errors = check(parser.parse_args().root)
    if errors:
        print("SoraFS reputation-runtime logical-registry violations:", file=sys.stderr)
        for error in errors:
            print(f"  - {error}", file=sys.stderr)
        return 1
    print(
        "SoraFS reputation-runtime logical registry passed: "
        f"{LOGICAL_CASES} cases, {REGISTRY_CASES} stable IDs, "
        f"{ASSERTIONS} assertion/outcome sites, {NET_REDUCTION} Rust lines removed"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
