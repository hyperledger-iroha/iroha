#!/usr/bin/env python3
"""Verify the source-bound CLI SoraFS logical-test registry without Cargo."""

from __future__ import annotations

import argparse
import csv
import hashlib
import json
import re
import sys
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
SOURCE = Path("crates/iroha_cli/src/commands/sorafs.rs")
ASSET = Path(
    "crates/iroha_cli/src/commands/sorafs/"
    "cli_sorafs_logical_case_inventory.v1.tsv"
)
MUTATION_TEST = Path("scripts/tests/check_cli_sorafs_logical_registry_test.py")
SOURCE_LINES = 20_236
SOURCE_SHA256 = "e557f129b56f1945b0eef94765bd43ee22122d00b9df15ae06fc3a85c5e61710"
ASSET_BYTES = 99_717
ASSET_SHA256 = "7cdef99990bd81f58c4e76a26e2dc6c7a1a951fd2c9032cf57d051a04764fce8"
OPENING_LINES = 25_608
OPENING_SHA256 = "277404dfeca30f3f3604185b895d8bfc9c0186581049f09f0df447e832ef5ebd"
GROSS_DELETION = 5_795
REPLACEMENT = 423
NET_REDUCTION = 5_372
LOGICAL_CASES = 229
REGISTRY_CASES = 209
EXTERNAL_WRAPPERS = 20
ASSERTION_COUNT = 921
AGGREGATES = {
    "inventory": "21231e83672a78bb4360dd78c296510da18300720ed672e34f261924ec50b0ed",
    "names": "56009d37422da468a4a65389fd2eb334de04ed569931ebcabd0047f63395a973",
    "attrs": "9a89a1b2322e58ff0d4a750e6de746ecf5836165f81af51837b1711971e0f254",
    "signatures": "264da4bbcecf9e0910123220189fa7b9d8263a905ba9688a2b5763d0c3c18a0f",
    "bodies": "5ab16e49de4fadfc2209cf6d852911367100ed02f4b3e9242f8e09533b687bdc",
    "assertions": "e2ae5df173796fc939f35c24e9bf0a5ef600e13b9b05c350522ddfe263d6164e",
    "external": "388d88ac3781704f4dc4d8f348adc81f3e3013ccb2fff523a3f49038cb0ef30c",
    "noncase": "1273e36aced1d5de666a4fa13e4f9fdb0b8277d0ab33897613e5c6c9c964e2c0",
}
FIELDS = (
    "target_id",
    "opening_name",
    "source_path",
    "path_ordinal",
    "mode",
    "disposition",
    "attr_sha256",
    "signature_sha256",
    "body_sha256",
    "assertion_sha256",
    "assertion_count",
    "raw_sha256",
)
TEST = re.compile(
    r"(?m)(?P<attrs>(?:^[ \t]*#\[[^\n]*\]\n)+)(?P<indent>^[ \t]*)"
    r"(?P<sig>(?:(?:pub(?:\([^)]*\))?|async|const|unsafe)\s+)*"
    r"fn\s+(?P<name>[A-Za-z_][A-Za-z0-9_]*)\s*\(\s*\)\s*"
    r"(?:->\s*[^\{\n]+\s*)?\{)"
)
TEST_ATTR = re.compile(r"#\[(?:(?:tokio|test_log)::)?test(?:\([^]]*\))?\]")
ASSERT = re.compile(
    r"\b(?:assert|assert_eq|assert_ne|debug_assert|debug_assert_eq|"
    r"debug_assert_ne|cli_sorafs_exact_check)\s*!\s*([({\[])"
)
RAW = re.compile(r'(?:br|r)(\#*)"')
CALL = re.compile(
    r'^cli_sorafs_logical_case!\((?P<attrs>.*?)\s+sync\s+'
    r'(?P<id>cli_sorafs_case_\d{4}),\s+"(?P<name>[^"]+)",\s+'
    r'"(?P<path>[^"]+)",\s+(?P<ordinal>\d+),\s+'
    r'"(?P<attr>[0-9a-f]{64})",\s+"(?P<signature>[0-9a-f]{64})",\s+'
    r'"(?P<body_sha>[0-9a-f]{64})",\s+"(?P<assertion>[0-9a-f]{64})",\s+'
    r'(?P<count>\d+)\s+=>\s+(?P<body>\{.*\})\);$',
    re.DOTALL,
)
SLOT = "/*__CLI_SORAFS_LOGICAL_CASE_SLOT__*/"
BINDING_START = "#[cfg(test)]\nconst _: ("
BINDING_END = "use super::{"


def _sha(payload: bytes | str) -> str:
    if isinstance(payload, str):
        payload = payload.encode()
    return hashlib.sha256(payload).hexdigest()


def _json_sha(value: object) -> str:
    return _sha(json.dumps(value, separators=(",", ":")))


def _read(root: Path, relative: Path) -> tuple[bytes, str]:
    path = root / relative
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"missing or non-regular input: {relative}")
    payload = path.read_bytes()
    return payload, payload.decode()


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
            comments = 1
            cursor += 2
            while comments:
                if source.startswith("/*", cursor):
                    comments += 1
                    cursor += 2
                elif source.startswith("*/", cursor):
                    comments -= 1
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
            comments = 1
            cursor += 2
            while comments:
                if source.startswith("/*", cursor):
                    comments += 1
                    cursor += 2
                elif source.startswith("*/", cursor):
                    comments -= 1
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


def _normal_signature(signature: str, name: str) -> str:
    compact = _compact(signature[:-1])
    return re.sub(rf"\b{re.escape(name)}\b", "$NAME", compact, count=1)


def _asset_rows(text: str) -> tuple[dict[str, str], list[dict[str, str]]]:
    headers: dict[str, str] = {}
    table: list[str] = []
    for line in text.splitlines():
        if line.startswith("# ") and "=" in line:
            key, value = line[2:].split("=", 1)
            headers[key] = value
        elif not line.startswith("#"):
            table.append(line)
    reader = csv.DictReader(table, delimiter="\t")
    if tuple(reader.fieldnames or ()) != FIELDS:
        raise ValueError(f"unexpected inventory schema: {reader.fieldnames!r}")
    return headers, list(reader)


def _literal_tests(source: str) -> list[dict[str, object]]:
    rows: list[dict[str, object]] = []
    for found in TEST.finditer(source):
        attrs = found.group("attrs")
        if not TEST_ATTR.search(attrs):
            continue
        body_start = found.end("sig") - 1
        body_end = _matching(source, body_start) + 1
        name = found.group("name")
        body = source[body_start:body_end]
        assertion_rows = _assertions(body)
        rows.append(
            {
                "start": found.start("attrs"),
                "end": body_end,
                "name": name,
                "attrs": _sha(_compact(attrs)),
                "signature": _sha(_normal_signature(found.group("sig"), name)),
                "body": _sha(_compact(body)),
                "assertion": _sha(json.dumps(assertion_rows, separators=(",", ":"))),
                "count": len(assertion_rows),
                "raw": _sha(source[found.start("attrs") : body_end]),
            }
        )
    return rows


def _invocations(source: str) -> tuple[list[dict[str, object]], list[str]]:
    token = "cli_sorafs_logical_case!("
    rows: list[dict[str, object]] = []
    errors: list[str] = []
    cursor = 0
    while (offset := source.find(token, cursor)) >= 0:
        opening = offset + len(token) - 1
        try:
            closing = _matching(source, opening)
        except ValueError as error:
            errors.append(str(error))
            break
        if source[closing + 1 : closing + 2] != ";":
            errors.append("logical-case invocation lacks a trailing semicolon")
            cursor = closing + 1
            continue
        call = source[offset : closing + 2]
        match = CALL.fullmatch(call)
        if match is None:
            errors.append("malformed CLI SoraFS logical-case invocation")
            cursor = closing + 2
            continue
        body = match["body"]
        assertion_rows = _assertions(body)
        line_start = source.rfind("\n", 0, offset) + 1
        if source[line_start:offset].strip():
            errors.append("logical-case invocation must occupy its source line")
        rows.append(
            {
                "start": line_start,
                "end": closing + 2,
                "id": match["id"],
                "name": match["name"],
                "path": match["path"],
                "ordinal": int(match["ordinal"]),
                "attrs_meta": match["attr"],
                "attrs_actual": _sha(_compact(match["attrs"])),
                "signature": match["signature"],
                "body_meta": match["body_sha"],
                "body_actual": _sha(_compact(body)),
                "assertion_meta": match["assertion"],
                "assertion_actual": _sha(
                    json.dumps(assertion_rows, separators=(",", ":"))
                ),
                "count_meta": int(match["count"]),
                "count_actual": len(assertion_rows),
            }
        )
        cursor = closing + 2
    return rows, errors


def _new_operational_selectors(root: Path, internal: set[str]) -> set[str]:
    excluded = {
        (root / SOURCE).resolve(),
        (root / ASSET).resolve(),
        (root / "scripts/check_cli_sorafs_logical_registry.py").resolve(),
        (root / MUTATION_TEST).resolve(),
        (root / "specs/agents/env_var_inventory.json").resolve(),
        (root / "specs/agents/env_var_inventory.md").resolve(),
    }
    paths: list[Path] = []
    for name in (".github", "ci", "scripts", "formal", "specs"):
        base = root / name
        if base.exists():
            paths.extend(base.rglob("*"))
    paths.extend(root / name for name in ("status.md", "roadmap.md"))
    hits: set[str] = set()
    for path in paths:
        if not path.is_file() or path.resolve() in excluded:
            continue
        if any(part in {"target", "vendor", ".git", "node_modules"} for part in path.parts):
            continue
        try:
            words = set(re.findall(r"\b[A-Za-z_][A-Za-z0-9_]*\b", path.read_text()))
        except (OSError, UnicodeDecodeError):
            continue
        hits.update(words & internal)
    return hits


def _noncase_hash(source: str, invocations: list[dict[str, object]], literals: list[dict[str, object]]) -> str:
    binding_start = source.find(BINDING_START)
    binding_end = source.find(BINDING_END, binding_start)
    if binding_start < 0 or binding_end < 0:
        raise ValueError("logical registry binding block is missing")
    stripped = source[:binding_start] + source[binding_end:]
    # Removing the root binding shifts every case by the same byte count.
    shift = binding_end - binding_start
    spans = [
        (int(row["start"]) - shift, int(row["end"]) - shift)
        for row in (*invocations, *literals)
    ]
    for start, end in sorted(spans, reverse=True):
        stripped = stripped[:start] + SLOT + stripped[end:]
    return _sha(stripped)


def check(root: Path) -> list[str]:
    """Return deterministic CLI SoraFS registry violations."""

    root = root.resolve()
    errors: list[str] = []
    try:
        source_payload, source = _read(root, SOURCE)
        asset_payload, asset_text = _read(root, ASSET)
        headers, rows = _asset_rows(asset_text)
    except (ValueError, UnicodeDecodeError) as error:
        return [str(error)]
    if len(source.splitlines()) != SOURCE_LINES:
        errors.append(f"{SOURCE}: line count drifted")
    if _sha(source_payload) != SOURCE_SHA256:
        errors.append(f"{SOURCE}: SHA-256 mismatch")
    if len(asset_payload) != ASSET_BYTES or _sha(asset_payload) != ASSET_SHA256:
        errors.append(f"{ASSET}: byte identity drifted")
    expected_headers = {
        "schema": "1",
        "opening_commit": "1db922ca891cf0f1ec8c8487b0975bc6a875c141",
        "opening_source_rust_lines": str(OPENING_LINES),
        "opening_source_sha256": OPENING_SHA256,
        "logical_cases": str(LOGICAL_CASES),
        "registry_cases": str(REGISTRY_CASES),
        "external_wrappers": str(EXTERNAL_WRAPPERS),
        **{f"{key}_sha256": value for key, value in AGGREGATES.items()},
    }
    for key, expected in expected_headers.items():
        if headers.get(key) != expected:
            errors.append(f"{ASSET}: {key} header drifted")
    if len(rows) != LOGICAL_CASES:
        errors.append(f"{ASSET}: expected {LOGICAL_CASES} cases, found {len(rows)}")
    registry = [row for row in rows if row["disposition"] == "registry"]
    external = [row for row in rows if row["disposition"] == "external_wrapper"]
    if len(registry) != REGISTRY_CASES or len(external) != EXTERNAL_WRAPPERS:
        errors.append(f"{ASSET}: registry/external partition drifted")
    if [row["target_id"] for row in registry] != [
        f"cli_sorafs_case_{index:04d}" for index in range(1, REGISTRY_CASES + 1)
    ]:
        errors.append(f"{ASSET}: stable IDs are not sequential")
    if any(row["source_path"] != "sorafs.rs" for row in rows):
        errors.append(f"{ASSET}: a row escapes the governed source")
    if any(row["mode"] != "sync" for row in rows):
        errors.append(f"{ASSET}: signature mode drifted")
    if [int(row["path_ordinal"]) for row in rows] != list(range(1, LOGICAL_CASES + 1)):
        errors.append(f"{ASSET}: source ordinals drifted")
    cases = [
        [
            row["target_id"],
            row["opening_name"],
            row["source_path"],
            int(row["path_ordinal"]),
            row["mode"],
            row["disposition"],
            row["attr_sha256"],
            row["signature_sha256"],
            row["body_sha256"],
            row["assertion_sha256"],
            int(row["assertion_count"]),
            row["raw_sha256"],
        ]
        for row in rows
    ]
    derived = {
        "inventory": _json_sha(cases),
        "names": _json_sha([row[1] for row in cases]),
        "attrs": _json_sha([row[6] for row in cases]),
        "signatures": _json_sha([row[7] for row in cases]),
        "bodies": _json_sha([row[8] for row in cases]),
        "assertions": _json_sha([[row[9], row[10]] for row in cases]),
        "external": _json_sha(sorted(row["opening_name"] for row in external)),
    }
    if derived != {key: AGGREGATES[key] for key in derived}:
        errors.append(f"{ASSET}: row aggregates drifted")
    if sum(int(row["assertion_count"]) for row in rows) != ASSERTION_COUNT:
        errors.append(f"{ASSET}: ordered assertion count drifted")

    invocations, invocation_errors = _invocations(source)
    errors.extend(invocation_errors)
    literals = _literal_tests(source)
    if len(invocations) != REGISTRY_CASES:
        errors.append(f"{SOURCE}: expected {REGISTRY_CASES} registry invocations")
    if len(literals) != EXTERNAL_WRAPPERS:
        errors.append(f"{SOURCE}: expected {EXTERNAL_WRAPPERS} literal wrappers")
    expected_registry = {
        row["target_id"]: (
            row["opening_name"],
            row["source_path"],
            int(row["path_ordinal"]),
            row["attr_sha256"],
            row["signature_sha256"],
            row["body_sha256"],
            row["assertion_sha256"],
            int(row["assertion_count"]),
        )
        for row in registry
    }
    observed_registry = {
        str(row["id"]): (
            row["name"],
            row["path"],
            row["ordinal"],
            row["attrs_meta"],
            row["signature"],
            row["body_meta"],
            row["assertion_meta"],
            row["count_meta"],
        )
        for row in invocations
    }
    if observed_registry != expected_registry:
        errors.append("typed source invocations do not match the inventory")
    if any(
        row["attrs_meta"] != row["attrs_actual"]
        or row["body_meta"] != row["body_actual"]
        or row["assertion_meta"] != row["assertion_actual"]
        or row["count_meta"] != row["count_actual"]
        for row in invocations
    ):
        errors.append("registry invocation attrs, bodies, or assertions drifted")
    expected_external = {
        row["opening_name"]: (
            row["attr_sha256"],
            row["signature_sha256"],
            row["body_sha256"],
            row["assertion_sha256"],
            int(row["assertion_count"]),
            row["raw_sha256"],
        )
        for row in external
    }
    observed_external = {
        str(row["name"]): (
            row["attrs"],
            row["signature"],
            row["body"],
            row["assertion"],
            row["count"],
            row["raw"],
        )
        for row in literals
    }
    if observed_external != expected_external:
        errors.append("literal external wrappers do not match the inventory")
    ordered = sorted(
        [(int(row["start"]), str(row["name"])) for row in invocations]
        + [(int(row["start"]), str(row["name"])) for row in literals]
    )
    if [name for _, name in ordered] != [row["opening_name"] for row in rows]:
        errors.append("logical case source order drifted")
    internal_names = {row["opening_name"] for row in registry}
    selectors = _new_operational_selectors(root, internal_names)
    if selectors:
        errors.append(
            "internal names became operational selectors: " + ", ".join(sorted(selectors))
        )
    try:
        if _noncase_hash(source, invocations, literals) != AGGREGATES["noncase"]:
            errors.append("production/non-case bytes drifted")
    except ValueError as error:
        errors.append(str(error))
    if source.count('include_str!("sorafs/cli_sorafs_logical_case_inventory.v1.tsv")') != 1:
        errors.append("inventory must have exactly one source consumer")
    if source.count("macro_rules! cli_sorafs_logical_case") != 1:
        errors.append(f"{SOURCE}: registry macro binding drifted")
    if any(value not in source for key, value in AGGREGATES.items() if key != "noncase"):
        errors.append(f"{SOURCE}: aggregate source binding drifted")
    if OPENING_LINES - SOURCE_LINES != NET_REDUCTION:
        errors.append("opening/closing line accounting drifted")
    if GROSS_DELETION - REPLACEMENT != NET_REDUCTION:
        errors.append("gross/replacement line accounting drifted")
    return errors


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT)
    errors = check(parser.parse_args().root)
    if errors:
        for error in errors:
            print(f"error: {error}", file=sys.stderr)
        return 1
    print(
        "CLI SoraFS logical registry passed: "
        f"{LOGICAL_CASES} cases, {REGISTRY_CASES} stable IDs, "
        f"{ASSERTION_COUNT} ordered assertions, {NET_REDUCTION} Rust lines removed"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
