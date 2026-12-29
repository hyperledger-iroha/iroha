#!/usr/bin/env python3
"""Verify the source-bound Kura logical-test registry without executing Rust.

The frozen inventory remains the accepted opening/candidate authority.  Exact
postimage constants separately bind current source identities, current emission
order, one changed literal wrapper, and one added regression test.
"""

from __future__ import annotations

import argparse
import csv
from collections import Counter
import hashlib
import json
import os
import re
import sys
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
MAIN = Path("crates/iroha_core/src/kura.rs")
KURA_DIR = Path("crates/iroha_core/src/kura")
ASSET = KURA_DIR / "kura_logical_case_inventory.v1.tsv"
MUTATION_TEST = Path("scripts/tests/check_kura_logical_registry_test.py")

ASSET_BYTES = 369_462
ASSET_LINES = 974
ASSET_SHA256 = "98c8202c74c7a2a99aea6762eea69b7360b70f9e654d56c9871fc5a15ff8d52f"
OPENING_MANIFEST_SHA256 = "dc6aca4e1345ceab657343fa0f2ff27359b21633c515ec1c40d85df5da864a42"
ACCEPTED_CANDIDATE_CLOSING_MANIFEST_SHA256 = (
    "9b2532f64cd640d2e51862aec58794223e89c3e1a0cdc47d16d386f7347e2576"
)
CLOSING_MANIFEST_SHA256 = "5df9cf167da1169772fdc31842c1e6e0ae078d9eac79758030e643ea6d2e1b31"
EDGE_MANIFEST_SHA256 = "f83ccd102fd47664614d128b9531a64c95997798b1b964958147675eb7d7dcd4"
ACCEPTED_CANDIDATE_NONCASE_REPLAY_SHA256 = (
    "40f0d31708172f0e33f218075f60709df09638bb2dba37826e53d20a5c29b11c"
)
NONCASE_REPLAY_SHA256 = "c7b57594a78774e4fac7a4a24fdb5a278fabe48990c4d236243f0cfd3df27315"

OPENING_LINES = 155_276
ACCEPTED_CANDIDATE_CLOSING_LINES = 105_793
GROSS_DELETION = 49_702
REPLACEMENT = 219
ACCEPTED_CANDIDATE_NET_REDUCTION = 49_483
POSTIMAGE_ADDITIONAL_NET_REDUCTION = 69
CLOSING_LINES = 105_724
CLOSING_BYTES = 6_454_704
NET_REDUCTION = 49_552
LOGICAL_CASES = 868
CURRENT_LOGICAL_CASES = 869
REGISTRY_CASES = 640
SELECTOR_REGISTRY_CASES = 223
SOURCE_WRAPPERS = 5
CURRENT_SOURCE_WRAPPERS = 6
TYPED_CASES = REGISTRY_CASES + SELECTOR_REGISTRY_CASES
ASSERTION_COUNT = 4_292
CURRENT_ASSERTION_COUNT = 4_301
MODE_COUNTS = Counter({"sync": 867, "result": 1})
SOURCE_COUNT = 87
INCLUDE_EDGE_COUNT = 85
MACRO_INVOCATIONS = 78
FRAGMENT = KURA_DIR / "tests/01_support_snapshot_bootstrap_and_rewrite.rs"
FRAGMENT_OPENING_LINES = 3_100
FRAGMENT_CLOSING_LINES = 1_111
CURRENT_CASE_ORDER_SHA256 = (
    "c4e11ca7550335f31c9e7b0ce1950bbb04eb487b6cd1c26e061819569b7b5a72"
)

# Each override records (accepted candidate evidence, current postimage
# evidence).  Evidence is mode, attrs, signature, body, assertions, count.
POSTIMAGE_WRAPPER_OVERRIDES = {
    "instance_identity_names_only_the_exact_live_kura": (
        (
            "sync",
            "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3",
            "49ab4b195c5de36e9e836dd100e23f0322b62f85e1198b6753ab4fd1f2b66598",
            "c027d3f5636d72190bc78d515081edfe9011131f2dba8e5616bcf9625473ce86",
            "2c4d6df210aae404e282c8936907270e38acbb09aef72e9b015719138200538d",
            4,
        ),
        (
            "sync",
            "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3",
            "49ab4b195c5de36e9e836dd100e23f0322b62f85e1198b6753ab4fd1f2b66598",
            "572c3a416e3b5712d999a42e4283a3b18b838532becf564b3fc7bcc99b36cf9d",
            "8e92398751fe26946f15d5dc764a8d2e5e80feeb55260b53a4a6673a4ead0998",
            9,
        ),
    ),
}
POSTIMAGE_ADDITIONS = {
    "recovery_control_files_reject_cap_plus_one_before_decode": {
        "source": KURA_DIR / "tests/01_prune_capacity_support.rs",
        "evidence": (
            "sync",
            "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3",
            "04705512d2bea0ff04cb092492902d30e74b53d97a59da13825fa30eab51745d",
            "d1db49e439e22e63db96cb543bc482e18cbb37abe83bd7f6281164315bab8d63",
            "178248175b0e527b84853912d1111b4cc7fcb0af0f2774f8ecbbf82d2bd1abf1",
            4,
        ),
    },
}

AGGREGATES = {
    "inventory": "bc8066be94d1e6dc4c66ae24347280d20477296c730a92385518fbaf00008a29",
    "registry": "d89c1c692af8a476a1997c0445c724e7307372c32ca127d47bc84c6b2c288576",
    "names": "e886e0aaccbe15cd97b7ec87f84ca47f6f90152e5aa83b489918c6467b0a228f",
    "attrs": "06ca0f3c57500e868c567f5f81b0668a43ac8c5d10fae581674d52a75a24a505",
    "signatures": "5414dd77ed46a9e3d9cb654eef0a5b7c5552c701912e434c452fe5d1d91e157f",
    "bodies": "b90f688bdcf4492ab388df12bad301fa00f5a03428ca4395dab9ac83f94480f9",
    "assertions": "37d47a9c2889b6d849b73d80cd82349fd917c12ed679d336618ddfb3729b7612",
    "wrappers": "4d604ae6965658a6e56a00dc148010f9571ca1e3b498cebd105a61c342987e76",
}
FIELDS = (
    "target_id", "opening_name", "source_path", "path_ordinal", "mode",
    "disposition", "attr_sha256", "signature_sha256", "body_sha256",
    "assertion_sha256", "assertion_count",
)
ASSERT_NAMES = {
    "assert", "assert_eq", "assert_ne", "debug_assert", "debug_assert_eq",
    "debug_assert_ne",
}
SOURCE_WRAPPER_NAMES = {
    "autonomous_claim_release_rejects_noncanonical_groups_before_any_write",
    "autonomous_entrypoint_claim_release_repairs_crash_and_allows_reproposal",
    "bound_progress_directory_binding_allows_child_mutation_but_rejects_replacement",
    "instance_identity_names_only_the_exact_live_kura",
    "prune_crash_boundaries_recover_forward_and_poison_live_kura",
}
TEST_ATTR = re.compile(r"^[ \t]*#\[(?:test|tokio::test(?:\([^\]]*\))?)\]", re.MULTILINE)
ATTR_LINE = re.compile(r"^[ \t]*#\[[^\n]*\](?:[ \t]*//[^\n]*)?\n?$")
INCLUDE = re.compile(r'\binclude!\s*\(\s*"([^"]+)"\s*\)')
MODULE = re.compile(r"(?m)^[ \t]*mod[ \t]+([A-Za-z_][A-Za-z0-9_]*)[ \t]*;")
WORDS = re.compile(r"\b[A-Za-z_][A-Za-z0-9_]*\b")
BYTE_WORDS = re.compile(rb"\b[A-Za-z_][A-Za-z0-9_]*\b")
SLOT = "/*__KURA_LOGICAL_CASE_SLOT__*/"


def _sha(payload) -> str:
    if isinstance(payload, str):
        payload = payload.encode()
    return hashlib.sha256(payload).hexdigest()


def _json_sha(value: object) -> str:
    return _sha(json.dumps(value, separators=(",", ":"), ensure_ascii=False))


def _read(root: Path, relative: Path) -> tuple[bytes, str]:
    path = root / relative
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"missing or non-regular input: {relative}")
    payload = path.read_bytes()
    try:
        return payload, payload.decode()
    except UnicodeDecodeError as error:
        raise ValueError(f"non-UTF-8 input: {relative}") from error


def _skip_quoted(source: str, offset: int, quote: str) -> int:
    cursor = offset + 1
    while cursor < len(source):
        if source[cursor] == "\\":
            cursor += 2
        elif source[cursor] == quote:
            return cursor + 1
        else:
            cursor += 1
    raise ValueError(f"unterminated {quote!r} literal at {offset}")


def _raw_string_end(source: str, offset: int):
    found = re.match(r'(?:br|cr|r)(?P<hashes>#{0,255})"', source[offset:])
    if found is None:
        return None
    marker = '"' + found.group("hashes")
    end = source.find(marker, offset + found.end())
    if end < 0:
        raise ValueError(f"unterminated raw literal at {offset}")
    return end + len(marker)


def _char_literal_end(source: str, offset: int):
    cursor = offset + 1
    if cursor >= len(source) or source[cursor] in "\r\n":
        return None
    cursor += 2 if source[cursor] == "\\" else 1
    if cursor < len(source) and source[cursor] == "'":
        return cursor + 1
    return None


def _block_comment_end(source: str, offset: int) -> int:
    depth = 1
    cursor = offset + 2
    while cursor < len(source) and depth:
        if source.startswith("/*", cursor):
            depth += 1
            cursor += 2
        elif source.startswith("*/", cursor):
            depth -= 1
            cursor += 2
        else:
            cursor += 1
    if depth:
        raise ValueError(f"unterminated block comment at {offset}")
    return cursor


def _skip_non_code(source: str, offset: int):
    raw_end = _raw_string_end(source, offset)
    if raw_end is not None:
        return raw_end
    if source.startswith("//", offset):
        end = source.find("\n", offset + 2)
        return len(source) if end < 0 else end + 1
    if source.startswith("/*", offset):
        return _block_comment_end(source, offset)
    if source.startswith(('b"', 'c"'), offset):
        return _skip_quoted(source, offset + 1, '"')
    if source[offset : offset + 1] == '"':
        return _skip_quoted(source, offset, '"')
    if source[offset : offset + 1] == "'":
        return _char_literal_end(source, offset)
    return None


def _find_code_char(source: str, offset: int, expected: str) -> int:
    cursor = offset
    while cursor < len(source):
        skipped = _skip_non_code(source, cursor)
        if skipped is not None:
            cursor = skipped
        elif source[cursor] == expected:
            return cursor
        else:
            cursor += 1
    raise ValueError(f"missing {expected!r} after {offset}")


def _matching(source: str, offset: int) -> int:
    pairs = {"(": ")", "[": "]", "{": "}"}
    opening = source[offset]
    closing = pairs[opening]
    depth = 1
    cursor = offset + 1
    while cursor < len(source):
        skipped = _skip_non_code(source, cursor)
        if skipped is not None:
            cursor = skipped
        elif source[cursor] == opening:
            depth += 1
            cursor += 1
        elif source[cursor] == closing:
            depth -= 1
            if depth == 0:
                return cursor
            cursor += 1
        else:
            cursor += 1
    raise ValueError(f"unclosed delimiter at {offset}")


def _compact(source: str) -> str:
    output: list[str] = []
    pending_space = False
    cursor = 0
    while cursor < len(source):
        skipped = _skip_non_code(source, cursor)
        if skipped is not None:
            if pending_space and output and not output[-1].endswith((" ", "\n")):
                output.append(" ")
            output.append(source[cursor:skipped])
            pending_space = False
            cursor = skipped
            continue
        if source[cursor].isspace():
            pending_space = True
            cursor += 1
            continue
        if pending_space and output and not output[-1].endswith((" ", "\n")):
            output.append(" ")
        pending_space = False
        output.append(source[cursor])
        cursor += 1
    return "".join(output).strip()


def _assertions(body: str) -> list[str]:
    masked = list(body)
    cursor = 0
    while cursor < len(body):
        skipped = _skip_non_code(body, cursor)
        if skipped is not None:
            for offset in range(cursor, skipped):
                if masked[offset] != "\n":
                    masked[offset] = " "
            cursor = skipped
        else:
            cursor += 1
    pattern = re.compile(
        r"\b(assert|assert_eq|assert_ne|debug_assert|debug_assert_eq|"
        r"debug_assert_ne)\s*!\s*([({[])"
    )
    rows: list[str] = []
    for found in pattern.finditer("".join(masked)):
        if found.group(1) not in ASSERT_NAMES:
            continue
        end = _matching(body, found.start(2))
        rows.append(_compact(body[found.start() : end + 1]))
    return rows


def _asset(text: str):
    headers: dict[str, str] = {}
    opening: list[list[object]] = []
    table: list[str] = []
    for line in text.splitlines():
        if line.startswith("# opening_source="):
            path, lines, digest = line[len("# opening_source=") :].split("|")
            opening.append([path, int(lines), digest])
        elif line.startswith("# ") and "=" in line:
            key, value = line[2:].split("=", 1)
            headers[key] = value
        elif not line.startswith("#"):
            table.append(line)
    reader = csv.DictReader(table, delimiter="\t")
    if tuple(reader.fieldnames or ()) != FIELDS:
        raise ValueError(f"unexpected Kura inventory schema: {reader.fieldnames!r}")
    return headers, opening, list(reader)


def source_paths(root: Path = ROOT) -> tuple[Path, ...]:
    """Return the frozen governed path order recorded in the live inventory."""

    _, text = _read(root.resolve(), ASSET)
    _, opening, _ = _asset(text)
    return tuple(Path(row[0]) for row in opening)


def _skip_ws(source: str, offset: int) -> int:
    while offset < len(source) and source[offset].isspace():
        offset += 1
    return offset


def _identifier(source: str, offset: int):
    offset = _skip_ws(source, offset)
    found = re.match(r"[A-Za-z_][A-Za-z0-9_]*", source[offset:])
    if found is None:
        raise ValueError(f"expected identifier at {offset}")
    return found.group(), offset + found.end()


def _expect(source: str, offset: int, token: str) -> int:
    offset = _skip_ws(source, offset)
    if not source.startswith(token, offset):
        raise ValueError(f"expected {token!r} at {offset}")
    return offset + len(token)


def _string(source: str, offset: int):
    offset = _skip_ws(source, offset)
    if source[offset : offset + 1] != '"':
        raise ValueError(f"expected string at {offset}")
    end = _skip_quoted(source, offset, '"')
    try:
        value = json.loads(source[offset:end])
    except json.JSONDecodeError as error:
        raise ValueError(f"invalid registry string at {offset}") from error
    return value, end


def _invocations(source: str):
    token = "kura_logical_cases!("
    invocations: list[dict[str, object]] = []
    errors: list[str] = []
    cursor = 0
    while (offset := source.find(token, cursor)) >= 0:
        opening = offset + len(token) - 1
        try:
            closing = _matching(source, opening)
            if source[closing + 1 : closing + 2] != ";":
                raise ValueError("logical-case invocation lacks a trailing semicolon")
            line_start = source.rfind("\n", 0, offset) + 1
            if source[line_start:offset].strip():
                raise ValueError("logical-case invocation must begin its source line")
            inner = opening + 1
            cases: list[dict[str, object]] = []
            while True:
                inner = _skip_ws(source, inner)
                if inner == closing:
                    break
                attrs: list[str] = []
                while source.startswith("#[", inner):
                    attr_end = _matching(source, inner + 1)
                    attrs.append(source[inner : attr_end + 1])
                    inner = _skip_ws(source, attr_end + 1)
                mode, inner = _identifier(source, inner)
                target, inner = _identifier(source, inner)
                inner = _expect(source, inner, ",")
                values: list[str] = []
                for _ in range(7):
                    value, inner = _string(source, inner)
                    values.append(value)
                    inner = _expect(source, inner, ",")
                inner = _skip_ws(source, inner)
                count_match = re.match(r"\d+", source[inner:])
                if count_match is None:
                    raise ValueError(f"expected assertion count at {inner}")
                count = int(count_match.group())
                inner += count_match.end()
                inner = _expect(source, inner, "=>")
                inner = _skip_ws(source, inner)
                if source[inner : inner + 1] != "{":
                    raise ValueError(f"expected case body at {inner}")
                body_end = _matching(source, inner)
                body = source[inner : body_end + 1]
                inner = _skip_ws(source, body_end + 1)
                cases.append({
                    "attrs": attrs, "mode": mode, "target": target,
                    "name": values[0], "source": values[1],
                    "mode_name": values[2], "attr": values[3],
                    "signature": values[4], "body_meta": values[5],
                    "assertion_meta": values[6], "count_meta": count,
                    "body": body,
                })
                if inner == closing:
                    break
                inner = _expect(source, inner, ";")
            invocations.append({
                "start": line_start, "end": closing + 2, "cases": cases,
            })
            cursor = closing + 2
        except (IndexError, KeyError, ValueError) as error:
            errors.append(str(error))
            cursor = max(cursor + 1, offset + len(token))
    return invocations, errors


def _literal_tests(source: str):
    offsets = [0]
    offsets.extend(match.end() for match in re.finditer("\n", source))
    lines = source.splitlines(keepends=True)
    rows: list[dict[str, object]] = []
    starts: set[int] = set()
    for test_match in TEST_ATTR.finditer(source):
        line_no = source.count("\n", 0, test_match.start())
        first = line_no
        while first > 0 and ATTR_LINE.fullmatch(lines[first - 1]):
            first -= 1
        last = line_no + 1
        while last < len(lines) and ATTR_LINE.fullmatch(lines[last]):
            last += 1
        start = offsets[first]
        if start in starts:
            continue
        starts.add(start)
        attr_text = "".join(lines[first:last])
        attrs = re.findall(r"#\[[^\n]*?\]", attr_text)
        cursor = offsets[last] if last < len(offsets) else len(source)
        signature = re.match(
            r"\s*(?P<signature>(?P<async>async\s+)?fn\s+"
            r"(?P<name>[A-Za-z_][A-Za-z0-9_]*)\s*\(\s*\)\s*"
            r"(?P<return>->\s*eyre::Result\s*<\s*\(\s*\)\s*>)?)",
            source[cursor:], re.DOTALL,
        )
        if signature is None:
            raise ValueError(f"unsupported literal test near line {line_no + 1}")
        signature_start = cursor + signature.start("signature")
        body_start = _find_code_char(source, cursor + signature.end("signature"), "{")
        body_end = _matching(source, body_start) + 1
        if signature.group("async"):
            mode = "async"
        elif signature.group("return"):
            mode = "result"
        else:
            mode = "sync"
        body = source[body_start:body_end]
        assertions = _assertions(body)
        rows.append({
            "start": start, "end": body_end, "name": signature.group("name"),
            "attrs": " ".join(attrs), "mode": mode,
            "signature": _compact(source[signature_start:body_start]),
            "body": body, "assertions": assertions,
        })
    return rows


def _signature(name: str, mode: str) -> str:
    if mode == "sync":
        return f"fn {name}()"
    if mode == "result":
        return f"fn {name}() -> eyre::Result<()>"
    if mode == "async":
        return f"async fn {name}()"
    raise ValueError(f"unsupported registry mode: {mode}")


def _case_free(source: str, spans, *, main: bool) -> str:
    if main:
        doc_end = 0
        for found in re.finditer(r"(?m)^//![^\n]*(?:\n|$)", source):
            if found.start() != doc_end:
                break
            doc_end = found.end()
        module = source.find("mod lane_geometry;", doc_end)
        if doc_end == 0 or module < 0:
            raise ValueError("root registry binding no longer follows the crate docs")
        source = source[:doc_end] + source[module:]
        shift = module - doc_end
        spans = [
            (start - shift if start >= module else start,
             end - shift if end >= module else end)
            for start, end in spans
        ]
    for start, end in sorted(spans, reverse=True):
        source = source[:start] + SLOT + source[end:]
    return source


def _selector_hits(root: Path, internal: set[str]) -> set[str]:
    if not internal:
        return set()
    internal_bytes = {name.encode(): name for name in internal}
    excluded = {
        (root / ASSET).resolve(),
        (root / "scripts/check_kura_logical_registry.py").resolve(),
        (root / MUTATION_TEST).resolve(),
        *((root / path).resolve() for path in source_paths(root)),
    }
    pruned = {
        ".git", "target", "vendor", "node_modules", "__pycache__", ".gradle",
        ".build", ".swiftpm", ".idea", ".venv", "venv", "DerivedData",
        "build", "dist",
    }
    hits: set[str] = set()
    for directory, names, files in os.walk(root):
        names[:] = [name for name in names if name not in pruned]
        for filename in files:
            path = Path(directory) / filename
            if path.resolve() in excluded or path.is_symlink():
                continue
            try:
                payload = path.read_bytes()
                if b"\0" in payload:
                    continue
            except OSError:
                continue
            hits.update(internal_bytes[word] for word in set(BYTE_WORDS.findall(payload)) & internal_bytes.keys())
    return hits


def _closure_edges(root: Path, paths: tuple[Path, ...], texts: dict[Path, str]):
    edges: list[list[str]] = []
    root_resolved = root.resolve()
    for path in paths:
        source = texts[path]
        for target in INCLUDE.findall(source):
            resolved = (root / path.parent / target).resolve()
            try:
                relative = resolved.relative_to(root_resolved)
            except ValueError as error:
                raise ValueError(f"include edge escapes repository: {path} -> {target}") from error
            edges.append([str(path), str(relative), "include"])
        for module in MODULE.findall(source):
            module_base = path.parent if path.name == "mod.rs" else path.with_suffix("")
            candidate = module_base / f"{module}.rs"
            if candidate not in paths:
                candidate = module_base / module / "mod.rs"
            edges.append([str(path), str(candidate), "mod"])
    return edges


def check(root: Path) -> list[str]:
    """Return deterministic Kura registry violations."""

    root = root.resolve()
    errors: list[str] = []
    try:
        asset_payload, asset_text = _read(root, ASSET)
        headers, opening, rows = _asset(asset_text)
    except (ValueError, UnicodeDecodeError) as error:
        return [str(error)]
    if len(asset_payload) != ASSET_BYTES or len(asset_payload.splitlines()) != ASSET_LINES:
        errors.append(f"{ASSET}: byte/line identity drifted")
    if _sha(asset_payload) != ASSET_SHA256:
        errors.append(f"{ASSET}: SHA-256 mismatch")
    expected_headers = {
        "schema": "kura_logical_case_inventory.v1",
        "authority": "frozen-live-dirty-opening",
        "opening_family_rust_lines": str(OPENING_LINES),
        "opening_logical_cases": str(LOGICAL_CASES),
        "registry_cases": str(REGISTRY_CASES),
        "selector_registry_cases": str(SELECTOR_REGISTRY_CASES),
        "source_wrappers": str(SOURCE_WRAPPERS),
        "gross_deletion": str(GROSS_DELETION),
        "replacement": str(REPLACEMENT),
        "net_reduction": str(ACCEPTED_CANDIDATE_NET_REDUCTION),
        **{f"{key}_sha256": value for key, value in AGGREGATES.items()},
    }
    for key, expected in expected_headers.items():
        if headers.get(key) != expected:
            errors.append(f"{ASSET}: {key} header drifted")
    paths = tuple(Path(item[0]) for item in opening)
    if len(paths) != SOURCE_COUNT or len(set(paths)) != SOURCE_COUNT:
        errors.append(f"{ASSET}: opening source closure cardinality drifted")
    if _json_sha(opening) != OPENING_MANIFEST_SHA256:
        errors.append(f"{ASSET}: frozen opening source manifest drifted")
    if sum(int(item[1]) for item in opening) != OPENING_LINES:
        errors.append(f"{ASSET}: opening source line accounting drifted")
    if any(not re.fullmatch(r"[0-9a-f]{64}", str(item[2])) for item in opening):
        errors.append(f"{ASSET}: malformed opening source hash")

    disk_paths = {MAIN}
    base = root / KURA_DIR
    if base.is_dir():
        disk_paths.update(path.relative_to(root) for path in base.rglob("*.rs"))
    if disk_paths != set(paths):
        errors.append("Kura Rust source closure inventory drifted")
    texts: dict[Path, str] = {}
    closing_manifest: list[list[object]] = []
    closing_bytes = 0
    for path in paths:
        try:
            payload, text = _read(root, path)
        except ValueError as error:
            errors.append(str(error))
            continue
        texts[path] = text
        closing_bytes += len(payload)
        closing_manifest.append([str(path), len(payload.splitlines()), _sha(payload)])
    if _json_sha(closing_manifest) != CLOSING_MANIFEST_SHA256:
        errors.append("closing Kura source manifest drifted")
    if sum(int(item[1]) for item in closing_manifest) != CLOSING_LINES:
        errors.append("closing Kura source line accounting drifted")
    if closing_bytes != CLOSING_BYTES:
        errors.append("closing Kura source byte accounting drifted")
    if (
        not re.fullmatch(r"[0-9a-f]{64}", ACCEPTED_CANDIDATE_CLOSING_MANIFEST_SHA256)
        or ACCEPTED_CANDIDATE_CLOSING_MANIFEST_SHA256 == CLOSING_MANIFEST_SHA256
    ):
        errors.append("candidate/postimage closing-manifest provenance drifted")
    if (
        not re.fullmatch(r"[0-9a-f]{64}", ACCEPTED_CANDIDATE_NONCASE_REPLAY_SHA256)
        or ACCEPTED_CANDIDATE_NONCASE_REPLAY_SHA256 == NONCASE_REPLAY_SHA256
    ):
        errors.append("candidate/postimage non-case provenance drifted")
    opening_by_path = {Path(path): int(lines) for path, lines, _ in opening}
    closing_by_path = {Path(path): int(lines) for path, lines, _ in closing_manifest}
    if opening_by_path.get(FRAGMENT) != FRAGMENT_OPENING_LINES:
        errors.append("3,100-line Kura fragment opening evidence drifted")
    if closing_by_path.get(FRAGMENT) != FRAGMENT_CLOSING_LINES or FRAGMENT_CLOSING_LINES >= 3_000:
        errors.append("Kura test fragment closing threshold drifted")

    if len(texts) == len(paths):
        try:
            edges = _closure_edges(root, paths, texts)
            if _json_sha(edges) != EDGE_MANIFEST_SHA256:
                errors.append("recursive include/module edge manifest drifted")
            if Counter(edge[2] for edge in edges) != Counter({"include": INCLUDE_EDGE_COUNT, "mod": 1}):
                errors.append("recursive include/module edge counts drifted")
            targets = {Path(edge[1]) for edge in edges}
            if targets | {MAIN} != set(paths):
                errors.append("recursive include/module reachability drifted")
        except ValueError as error:
            errors.append(str(error))

    if len(rows) != LOGICAL_CASES:
        errors.append(f"{ASSET}: expected {LOGICAL_CASES} cases, found {len(rows)}")
    disposition_counts = Counter(row["disposition"] for row in rows)
    if disposition_counts != Counter({
        "registry": REGISTRY_CASES,
        "selector_registry": SELECTOR_REGISTRY_CASES,
        "source_wrapper": SOURCE_WRAPPERS,
    }):
        errors.append(f"{ASSET}: registry/selector/wrapper partition drifted")
    if Counter(row["mode"] for row in rows) != MODE_COUNTS:
        errors.append(f"{ASSET}: signature mode partition drifted")
    if sum(int(row["assertion_count"]) for row in rows) != ASSERTION_COUNT:
        errors.append(f"{ASSET}: ordered assertion count drifted")
    if len({row["opening_name"] for row in rows}) != LOGICAL_CASES:
        errors.append(f"{ASSET}: opening names are not unique")
    if len({row["target_id"] for row in rows}) != LOGICAL_CASES:
        errors.append(f"{ASSET}: target identifiers are not unique")
    if {row["opening_name"] for row in rows if row["disposition"] == "source_wrapper"} != SOURCE_WRAPPER_NAMES:
        errors.append(f"{ASSET}: source wrapper names drifted")
    basename_paths = {path.name: path for path in paths}
    if len(basename_paths) != len(paths):
        errors.append("governed source basenames are ambiguous")
    if any(row["source_path"] not in basename_paths for row in rows):
        errors.append(f"{ASSET}: a row escapes the governed source closure")
    for basename in basename_paths:
        ordinals = [int(row["path_ordinal"]) for row in rows if row["source_path"] == basename]
        if ordinals != list(range(1, len(ordinals) + 1)):
            errors.append(f"{ASSET}: {basename} ordinals drifted")
    slot = 0
    for row in rows:
        disposition = row["disposition"]
        if disposition == "source_wrapper":
            expected_id = row["opening_name"]
        else:
            slot += 1
            expected_id = (
                row["opening_name"] if disposition == "selector_registry"
                else f"kura_case_{slot:04d}"
            )
        if row["target_id"] != expected_id:
            errors.append(f"{ASSET}: stable target assignment drifted at {row['opening_name']}")
            break
    cases = [[
        row["target_id"], row["opening_name"], row["source_path"],
        int(row["path_ordinal"]), row["mode"], row["disposition"],
        row["attr_sha256"], row["signature_sha256"], row["body_sha256"],
        row["assertion_sha256"], int(row["assertion_count"]),
    ] for row in rows]
    derived = {
        "inventory": _json_sha(cases),
        "registry": _json_sha([case for case in cases if case[5] != "source_wrapper"]),
        "names": _json_sha([case[1] for case in cases]),
        "attrs": _json_sha([case[6] for case in cases]),
        "signatures": _json_sha([case[7] for case in cases]),
        "bodies": _json_sha([case[8] for case in cases]),
        "assertions": _json_sha([[case[9], case[10]] for case in cases]),
        "wrappers": _json_sha([case for case in cases if case[5] == "source_wrapper"]),
    }
    if derived != AGGREGATES:
        errors.append(f"{ASSET}: logical row aggregates drifted")

    expected_typed = {
        row["target_id"]: (
            row["opening_name"], str(basename_paths.get(row["source_path"], "")),
            row["mode"], row["attr_sha256"], row["signature_sha256"],
            row["body_sha256"], row["assertion_sha256"], int(row["assertion_count"]),
        )
        for row in rows if row["disposition"] != "source_wrapper"
    }
    accepted_candidate_wrappers = {
        row["opening_name"]: (
            row["mode"], row["attr_sha256"], row["signature_sha256"],
            row["body_sha256"], row["assertion_sha256"], int(row["assertion_count"]),
        )
        for row in rows if row["disposition"] == "source_wrapper"
    }
    expected_wrappers = dict(accepted_candidate_wrappers)
    expected_wrapper_sources = {
        row["opening_name"]: basename_paths.get(row["source_path"])
        for row in rows if row["disposition"] == "source_wrapper"
    }
    for name, (accepted, current) in POSTIMAGE_WRAPPER_OVERRIDES.items():
        if accepted_candidate_wrappers.get(name) != accepted:
            errors.append(f"postimage wrapper {name!r} candidate provenance drifted")
        expected_wrappers[name] = current
    for name, evidence in POSTIMAGE_ADDITIONS.items():
        if name in accepted_candidate_wrappers:
            errors.append(f"postimage addition {name!r} collides with accepted inventory")
            continue
        expected_wrappers[name] = evidence["evidence"]
        expected_wrapper_sources[name] = evidence["source"]
    observed_typed: dict[str, tuple[object, ...]] = {}
    observed_wrappers: dict[str, tuple[object, ...]] = {}
    observed_wrapper_sources: dict[str, Path] = {}
    observed_order: list[str] = []
    residual_rows: list[list[str]] = []
    invocation_count = 0
    for path in paths:
        source = texts.get(path, "")
        invocations, invocation_errors = _invocations(source)
        errors.extend(f"{path}: {error}" for error in invocation_errors)
        try:
            literals = _literal_tests(source)
        except ValueError as error:
            errors.append(f"{path}: {error}")
            literals = []
        invocation_count += len(invocations)
        positioned: list[tuple[int, str]] = []
        for invocation in invocations:
            for case in invocation["cases"]:
                assertions = _assertions(str(case["body"]))
                attrs = " ".join(case["attrs"])
                actual = (
                    case["name"], case["source"], case["mode"], _sha(attrs),
                    _sha(_signature(str(case["name"]), str(case["mode"]))),
                    _sha(_compact(str(case["body"]))), _json_sha(assertions),
                    len(assertions),
                )
                metadata = (
                    case["name"], case["source"], case["mode_name"], case["attr"],
                    case["signature"], case["body_meta"], case["assertion_meta"],
                    case["count_meta"],
                )
                if actual != metadata:
                    errors.append(f"{path}: typed attrs/signature/body/assertion replay drifted")
                target = str(case["target"])
                if target in observed_typed:
                    errors.append(f"duplicate typed target identifier: {target}")
                observed_typed[target] = metadata
                positioned.append((int(invocation["start"]), str(case["name"])))
        for literal in literals:
            name = str(literal["name"])
            assertions = literal["assertions"]
            value = (
                literal["mode"], _sha(literal["attrs"]), _sha(literal["signature"]),
                _sha(_compact(str(literal["body"]))), _json_sha(assertions), len(assertions),
            )
            if name in observed_wrappers:
                errors.append(f"duplicate literal source wrapper: {name}")
            observed_wrappers[name] = value
            observed_wrapper_sources[name] = path
            positioned.append((int(literal["start"]), name))
        observed_order.extend(name for _, name in sorted(positioned, key=lambda item: item[0]))
        spans = [(int(item["start"]), int(item["end"])) for item in invocations]
        spans.extend((int(item["start"]), int(item["end"])) for item in literals)
        try:
            residual = _case_free(source, spans, main=path == MAIN)
            residual_rows.append([str(path), _sha(residual)])
        except ValueError as error:
            errors.append(f"{path}: {error}")
    if invocation_count != MACRO_INVOCATIONS:
        errors.append(f"logical macro invocation cardinality drifted: {invocation_count}")
    if observed_typed != expected_typed:
        errors.append("typed source invocations do not match the inventory")
    if observed_wrappers != expected_wrappers:
        errors.append("literal source wrappers do not match accepted/postimage evidence")
    if observed_wrapper_sources != expected_wrapper_sources:
        errors.append("literal source-wrapper identities drifted")
    current_names = {row["opening_name"] for row in rows} | set(POSTIMAGE_ADDITIONS)
    if set(observed_order) != current_names or len(observed_order) != CURRENT_LOGICAL_CASES:
        errors.append("current logical case name/cardinality inventory drifted")
    if _json_sha(observed_order) != CURRENT_CASE_ORDER_SHA256:
        errors.append("current logical case source order drifted")
    current_assertions = sum(int(value[-1]) for value in observed_typed.values())
    current_assertions += sum(int(value[-1]) for value in observed_wrappers.values())
    if current_assertions != CURRENT_ASSERTION_COUNT:
        errors.append("current logical assertion inventory drifted")
    if _json_sha(residual_rows) != NONCASE_REPLAY_SHA256:
        errors.append("exact production/non-case source replay drifted")

    closure = "\n".join(texts.get(path, "") for path in paths)
    internal_names = {row["opening_name"] for row in rows if row["disposition"] == "registry"}
    if internal_names:
        internal_counts = Counter(word for word in WORDS.findall(closure) if word in internal_names)
        bad = {name: internal_counts[name] for name in internal_names if internal_counts[name] != 1}
        if bad:
            errors.append("unsafe internal source/cross-case selectors: " + ", ".join(sorted(bad)))
    stable_ids = {row["target_id"] for row in rows if row["disposition"] == "registry"}
    if stable_ids:
        stable_pattern = re.compile(r"\bkura_case_\d{4}\b")
        stable_counts = Counter(stable_pattern.findall(closure))
        if set(stable_counts) != stable_ids or any(count != 1 for count in stable_counts.values()):
            errors.append("stable internal identifier source cardinality drifted")
    selector_hits = _selector_hits(root, internal_names)
    if selector_hits:
        errors.append("internal names became whole-repository selectors: " + ", ".join(sorted(selector_hits)))

    main = texts.get(MAIN, "")
    if len(re.findall(r"\bmacro_rules!\s+kura_logical_case\s*\{", main)) != 1:
        errors.append(f"{MAIN}: singular logical-case macro shape drifted")
    if len(re.findall(r"\bmacro_rules!\s+kura_logical_cases\s*\{", main)) != 1:
        errors.append(f"{MAIN}: batch logical-case macro shape drifted")
    if main.count('include_str!("kura/kura_logical_case_inventory.v1.tsv")') != 3:
        errors.append("logical inventory must have exactly three mode consumers")
    if main.count(ASSET_SHA256) != 3:
        errors.append(f"{MAIN}: inventory byte binding drifted")
    if any(main.count(value) != 3 for value in AGGREGATES.values()):
        errors.append(f"{MAIN}: aggregate source bindings drifted")
    required_shapes = (
        "fn $id() {",
        "fn $id() -> eyre::Result<()> {",
        "async fn $id() {",
        "$mode:ident $id:ident",
        "$(kura_logical_case!($(#[$attr])* $mode $id",
    )
    if any(shape not in main for shape in required_shapes):
        errors.append(f"{MAIN}: mode/result/batch macro expansion shape drifted")
    if main.count("kura_logical_case!(") != 1:
        errors.append(f"{MAIN}: singular expansion cardinality drifted")
    if OPENING_LINES - ACCEPTED_CANDIDATE_CLOSING_LINES != ACCEPTED_CANDIDATE_NET_REDUCTION:
        errors.append("opening/accepted-candidate Kura line accounting drifted")
    if GROSS_DELETION - REPLACEMENT != ACCEPTED_CANDIDATE_NET_REDUCTION:
        errors.append("accepted candidate gross/replacement Kura accounting drifted")
    if (
        ACCEPTED_CANDIDATE_CLOSING_LINES - CLOSING_LINES
        != POSTIMAGE_ADDITIONAL_NET_REDUCTION
    ):
        errors.append("candidate/postimage Kura line accounting drifted")
    if OPENING_LINES - CLOSING_LINES != NET_REDUCTION:
        errors.append("opening/current Kura line accounting drifted")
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
        f"Kura logical registry passed: {CURRENT_LOGICAL_CASES} current cases "
        f"({LOGICAL_CASES} accepted), "
        f"{REGISTRY_CASES} stable IDs, {SELECTOR_REGISTRY_CASES} selector IDs, "
        f"{CURRENT_SOURCE_WRAPPERS} current literal wrappers, "
        f"{CURRENT_ASSERTION_COUNT} current assertions, "
        f"{NET_REDUCTION} Rust lines removed"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
