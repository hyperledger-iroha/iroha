#!/usr/bin/env python3
"""Verify the SoraFS orchestrator CLI logical-test registry without Cargo."""

from __future__ import annotations

import argparse
import csv
import hashlib
import json
import re
import sys
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
MAIN = Path("crates/sorafs_orchestrator/src/bin/sorafs_cli.rs")
SOURCES = {
    MAIN: {
        "lines": 21_431,
        "sha": "222adfa6111d5987804bd318a661bd79f3eeb489d8fea77474c64288a7a3ffcc",
        "opening_lines": 24_321,
        "opening_sha": "67fdd26dbf9484b87ecf35756fe53afdec19f052fb5e614b50af25a1e25a6adf",
        "noncase": "8333643f8e767eb347cb146269c0cc437c535ffa8080e798d1b4e1f1aa1fbc95",
        "gross": 3_023,
        "replacement": 133,
    },
    Path("crates/sorafs_orchestrator/src/bin/sorafs_cli/appeal_verdict_parser_tests.rs"): {
        "lines": 5,
        "sha": "cc22def46f1cbf989714398b1ea448bc0b06ecd4a7769c37276dccf1d9f2d170",
        "opening_lines": 23,
        "opening_sha": "0bccfb5e27a291ed860ff2e185634b590d881731901688cd3c6c2efa147e83a9",
        "noncase": "b7a9f153d9d4db4874b817622e712d66e98a83eb85513424526b5110f84a076a",
        "gross": 19,
        "replacement": 1,
    },
    Path("crates/sorafs_orchestrator/src/bin/sorafs_cli/canonical_argument_tests.rs"): {
        "lines": 66,
        "sha": "cc6ed80cdae5ac146308f636fb61979e999f6ed7fe4d4e283fd682c36cc71faa",
        "opening_lines": 636,
        "opening_sha": "a8b3b305693c20d186fb060b2dcada66cfd263d88ff98985f8c5260570ee864d",
        "noncase": "a1cb4cd26f3302da28e656ff43ebc9419040b626382c1be57310e5c1d1dfa16a",
        "gross": 592,
        "replacement": 22,
    },
}
SOURCE_LABELS = {
    MAIN: "sorafs_cli.rs",
    Path("crates/sorafs_orchestrator/src/bin/sorafs_cli/appeal_verdict_parser_tests.rs"):
        "sorafs_cli/appeal_verdict_parser_tests.rs",
    Path("crates/sorafs_orchestrator/src/bin/sorafs_cli/canonical_argument_tests.rs"):
        "sorafs_cli/canonical_argument_tests.rs",
}
ASSET = Path(
    "crates/sorafs_orchestrator/src/bin/sorafs_cli/"
    "sorafs_orchestrator_cli_logical_case_inventory.v1.tsv"
)
MUTATION_TEST = Path(
    "scripts/tests/check_sorafs_orchestrator_cli_logical_registry_test.py"
)
ASSET_BYTES = 47_725
ASSET_SHA256 = "1ce444259e1984097f3a66cc06f1c026c13b405e2d005fdfee44625625a33da9"
OPENING_LINES = 24_980
CLOSING_LINES = 21_502
GROSS_DELETION = 3_634
REPLACEMENT = 156
NET_REDUCTION = 3_478
LOGICAL_CASES = 101
REGISTRY_CASES = 98
EXTERNAL_WRAPPERS = 3
ASSERTION_COUNT = 414
AGGREGATES = {
    "inventory": "346182cc8a9f4b06c359031e99ed4c8bc484fd00c27024be7434228a3e2aaa55",
    "names": "cb9638fa38dc2097f346eeff0a4d71fe48007eb28fd373e4b060df8cad1fe536",
    "attrs": "a56f654798125ffc2cae15bd5958c21ec4f1a8734f17156e133dbc44f5a9041c",
    "signatures": "c145af99b058db390968c13e625dae4836587a70cf1eb39715a388b6000b61ab",
    "bodies": "f061b9d08248ec6cf426207f8140251a9a05f50eb9c9d4645c34a156a546745f",
    "assertions": "2e34c7dd585cf1346ff9b7afcb58e2e16873b6f82e598431db4c2c0dc24909e8",
    "external": "d0150c36f22640c71bcbce1ddc467e9e3149d4fccee8c9b4b93b25266ed7dbdc",
    "noncase": "3b96c9426ab2705e34f7f8b92d2512807ac5dd46ecb2b74d2b4cf6ba93a04b0e",
}
FIELDS = (
    "target_id", "opening_name", "source_path", "path_ordinal", "mode",
    "disposition", "attr_sha256", "signature_sha256", "body_sha256",
    "assertion_sha256", "assertion_count", "raw_sha256",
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
    r"debug_assert_ne)\s*!\s*([({\[])"
)
RAW = re.compile(r'(?:br|r)(\#*)"')
CALL = re.compile(
    r'^sorafs_orchestrator_cli_logical_case!\((?P<attrs>.*?)\s+sync\s+'
    r'(?P<id>sorafs_orchestrator_cli_case_\d{4}),\s+"(?P<name>[^"]+)",\s+'
    r'"(?P<path>[^"]+)",\s+(?P<ordinal>\d+),\s+'
    r'"(?P<attr>[0-9a-f]{64})",\s+"(?P<signature>[0-9a-f]{64})",\s+'
    r'"(?P<body_sha>[0-9a-f]{64})",\s+"(?P<assertion>[0-9a-f]{64})",\s+'
    r'(?P<count>\d+)\s+=>\s+(?P<body>\{.*\})\);$',
    re.DOTALL,
)
SLOT = "/*__SORAFS_ORCHESTRATOR_CLI_LOGICAL_CASE_SLOT__*/"
BINDING_START = "#[cfg(test)]\nconst _: ("
BINDING_END = "use std::{"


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
            depth_comment = 1
            cursor += 2
            while depth_comment:
                if source.startswith("/*", cursor):
                    depth_comment += 1
                    cursor += 2
                elif source.startswith("*/", cursor):
                    depth_comment -= 1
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
        assertions = _assertions(body)
        rows.append({
            "start": found.start("attrs"), "end": body_end, "name": name,
            "attrs": _sha(_compact(attrs)),
            "signature": _sha(_normal_signature(found.group("sig"), name)),
            "body": _sha(_compact(body)),
            "assertion": _sha(json.dumps(assertions, separators=(",", ":"))),
            "count": len(assertions),
            "raw": _sha(source[found.start("attrs") : body_end]),
        })
    return rows


def _invocations(source: str) -> tuple[list[dict[str, object]], list[str]]:
    token = "sorafs_orchestrator_cli_logical_case!("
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
        match = CALL.fullmatch(source[offset : closing + 2])
        if match is None:
            errors.append("malformed SoraFS orchestrator CLI logical-case invocation")
            cursor = closing + 2
            continue
        body = match["body"]
        assertions = _assertions(body)
        line_start = source.rfind("\n", 0, offset) + 1
        if source[line_start:offset].strip():
            errors.append("logical-case invocation must occupy its source line")
        rows.append({
            "start": line_start, "end": closing + 2,
            "id": match["id"], "name": match["name"], "path": match["path"],
            "ordinal": int(match["ordinal"]),
            "attrs_meta": match["attr"], "attrs_actual": _sha(_compact(match["attrs"])),
            "signature": match["signature"],
            "body_meta": match["body_sha"], "body_actual": _sha(_compact(body)),
            "assertion_meta": match["assertion"],
            "assertion_actual": _sha(json.dumps(assertions, separators=(",", ":"))),
            "count_meta": int(match["count"]), "count_actual": len(assertions),
        })
        cursor = closing + 2
    return rows, errors


def _operational_selectors(root: Path, internal: set[str]) -> set[str]:
    excluded = {
        (root / ASSET).resolve(),
        (root / "scripts/check_sorafs_orchestrator_cli_logical_registry.py").resolve(),
        (root / MUTATION_TEST).resolve(),
        *(root / path for path in SOURCES),
    }
    paths: list[Path] = []
    for name in (".github", "ci", "scripts", "formal", "specs"):
        base = root / name
        if base.exists():
            paths.extend(base.rglob("*"))
    paths.extend(root / name for name in ("status.md", "roadmap.md"))
    hits: set[str] = set()
    for path in paths:
        if not path.is_file() or path.resolve() in {item.resolve() for item in excluded}:
            continue
        if any(part in {"target", "vendor", ".git", "node_modules"} for part in path.parts):
            continue
        try:
            words = set(re.findall(r"\b[A-Za-z_][A-Za-z0-9_]*\b", path.read_text()))
        except (OSError, UnicodeDecodeError):
            continue
        hits.update(words & internal)
    return hits


def _case_free_source(
    source: str,
    invocations: list[dict[str, object]],
    literals: list[dict[str, object]],
    *,
    main: bool,
) -> str:
    shift = 0
    if main:
        start = source.find(BINDING_START)
        end = source.find(BINDING_END, start)
        if start < 0 or end < 0:
            raise ValueError("logical registry binding block is missing")
        source = source[:start] + source[end:]
        shift = end - start
    spans = [
        (int(row["start"]) - shift, int(row["end"]) - shift)
        for row in (*invocations, *literals)
    ]
    for start, end in sorted(spans, reverse=True):
        source = source[:start] + SLOT + source[end:]
    return source


def _header_key(label: str) -> str:
    return label.replace("/", "_").replace(".", "_")


def check(root: Path) -> list[str]:
    """Return deterministic SoraFS orchestrator CLI registry violations."""

    root = root.resolve()
    errors: list[str] = []
    texts: dict[Path, str] = {}
    for relative, expected in SOURCES.items():
        try:
            payload, text = _read(root, relative)
        except (ValueError, UnicodeDecodeError) as error:
            errors.append(str(error))
            continue
        texts[relative] = text
        if len(text.splitlines()) != expected["lines"]:
            errors.append(f"{relative}: line count drifted")
        if _sha(payload) != expected["sha"]:
            errors.append(f"{relative}: SHA-256 mismatch")
    try:
        asset_payload, asset_text = _read(root, ASSET)
        headers, rows = _asset_rows(asset_text)
    except (ValueError, UnicodeDecodeError) as error:
        errors.append(str(error))
        return errors
    if len(asset_payload) != ASSET_BYTES or _sha(asset_payload) != ASSET_SHA256:
        errors.append(f"{ASSET}: byte identity drifted")
    expected_headers = {
        "schema": "1",
        "opening_commit": "1db922ca891cf0f1ec8c8487b0975bc6a875c141",
        "opening_family_rust_lines": str(OPENING_LINES),
        "logical_cases": str(LOGICAL_CASES),
        "registry_cases": str(REGISTRY_CASES),
        "external_wrappers": str(EXTERNAL_WRAPPERS),
        **{f"{key}_sha256": value for key, value in AGGREGATES.items()},
    }
    for path, expected in SOURCES.items():
        key = _header_key(SOURCE_LABELS[path])
        expected_headers[f"opening_{key}_rust_lines"] = str(expected["opening_lines"])
        expected_headers[f"opening_{key}_sha256"] = str(expected["opening_sha"])
        expected_headers[f"noncase_{key}_sha256"] = str(expected["noncase"])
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
        f"sorafs_orchestrator_cli_case_{index:04d}"
        for index in range(1, REGISTRY_CASES + 1)
    ]:
        errors.append(f"{ASSET}: stable IDs are not sequential")
    allowed_paths = set(SOURCE_LABELS.values())
    if any(row["source_path"] not in allowed_paths for row in rows):
        errors.append(f"{ASSET}: a row escapes the governed source closure")
    if any(row["mode"] != "sync" for row in rows):
        errors.append(f"{ASSET}: signature mode drifted")
    for label in allowed_paths:
        ordinals = [int(row["path_ordinal"]) for row in rows if row["source_path"] == label]
        if ordinals != list(range(1, len(ordinals) + 1)):
            errors.append(f"{ASSET}: {label} ordinals drifted")
    cases = [[
        row["target_id"], row["opening_name"], row["source_path"],
        int(row["path_ordinal"]), row["mode"], row["disposition"],
        row["attr_sha256"], row["signature_sha256"], row["body_sha256"],
        row["assertion_sha256"], int(row["assertion_count"]), row["raw_sha256"],
    ] for row in rows]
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

    observed_registry: dict[str, tuple[object, ...]] = {}
    observed_external: dict[str, tuple[object, ...]] = {}
    observed_order: list[str] = []
    noncase_rows: list[list[str]] = []
    internal_names = {row["opening_name"] for row in registry}
    for path in SOURCES:
        source = texts.get(path, "")
        invocations, invocation_errors = _invocations(source)
        errors.extend(f"{path}: {error}" for error in invocation_errors)
        literals = _literal_tests(source)
        label = SOURCE_LABELS[path]
        for row in invocations:
            observed_registry[str(row["id"])] = (
                row["name"], row["path"], row["ordinal"], row["attrs_meta"],
                row["signature"], row["body_meta"], row["assertion_meta"],
                row["count_meta"],
            )
        if any(
            row["attrs_meta"] != row["attrs_actual"]
            or row["body_meta"] != row["body_actual"]
            or row["assertion_meta"] != row["assertion_actual"]
            or row["count_meta"] != row["count_actual"]
            for row in invocations
        ):
            errors.append(f"{path}: invocation attrs, bodies, or assertions drifted")
        for row in literals:
            observed_external[str(row["name"])] = (
                row["attrs"], row["signature"], row["body"], row["assertion"],
                row["count"], row["raw"],
            )
        observed_order.extend(
            name for _, name in sorted(
                [(int(row["start"]), str(row["name"])) for row in invocations]
                + [(int(row["start"]), str(row["name"])) for row in literals]
            )
        )
        try:
            residual = _case_free_source(source, invocations, literals, main=path == MAIN)
            residual_hash = _sha(residual)
            noncase_rows.append([label, residual_hash])
            if residual_hash != SOURCES[path]["noncase"]:
                errors.append(f"{path}: production/non-case bytes drifted")
            residual_words = set(re.findall(r"\b[A-Za-z_][A-Za-z0-9_]*\b", residual))
            if residual_words & internal_names:
                errors.append(f"{path}: internal names became source selectors")
        except ValueError as error:
            errors.append(f"{path}: {error}")
    expected_registry = {
        row["target_id"]: (
            row["opening_name"], row["source_path"], int(row["path_ordinal"]),
            row["attr_sha256"], row["signature_sha256"], row["body_sha256"],
            row["assertion_sha256"], int(row["assertion_count"]),
        ) for row in registry
    }
    if observed_registry != expected_registry:
        errors.append("typed source invocations do not match the inventory")
    expected_external = {
        row["opening_name"]: (
            row["attr_sha256"], row["signature_sha256"], row["body_sha256"],
            row["assertion_sha256"], int(row["assertion_count"]), row["raw_sha256"],
        ) for row in external
    }
    if observed_external != expected_external:
        errors.append("literal external wrappers do not match the inventory")
    if observed_order != [row["opening_name"] for row in rows]:
        errors.append("logical case source order drifted")
    if _json_sha(noncase_rows) != AGGREGATES["noncase"]:
        errors.append("production/non-case aggregate drifted")
    selectors = _operational_selectors(root, internal_names)
    if selectors:
        errors.append(
            "internal names became operational selectors: " + ", ".join(sorted(selectors))
        )
    main = texts.get(MAIN, "")
    if main.count(
        'include_str!("sorafs_cli/sorafs_orchestrator_cli_logical_case_inventory.v1.tsv")'
    ) != 1:
        errors.append("inventory must have exactly one source consumer")
    if main.count("macro_rules! sorafs_orchestrator_cli_logical_case") != 1:
        errors.append(f"{MAIN}: registry macro binding drifted")
    if any(value not in main for value in AGGREGATES.values()):
        errors.append(f"{MAIN}: aggregate source binding drifted")
    if main.count('include!("sorafs_cli/appeal_verdict_parser_tests.rs")') != 1:
        errors.append(f"{MAIN}: appeal verdict companion binding drifted")
    if main.count('include!("sorafs_cli/canonical_argument_tests.rs")') != 1:
        errors.append(f"{MAIN}: canonical argument companion binding drifted")
    if sum(int(value["lines"]) for value in SOURCES.values()) != CLOSING_LINES:
        errors.append("closing family line accounting drifted")
    if OPENING_LINES - CLOSING_LINES != NET_REDUCTION:
        errors.append("opening/closing family line accounting drifted")
    if GROSS_DELETION - REPLACEMENT != NET_REDUCTION:
        errors.append("gross/replacement family line accounting drifted")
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
        "SoraFS orchestrator CLI logical registry passed: "
        f"{LOGICAL_CASES} cases, {REGISTRY_CASES} stable IDs, "
        f"{ASSERTION_COUNT} ordered assertions, {NET_REDUCTION} Rust lines removed"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
