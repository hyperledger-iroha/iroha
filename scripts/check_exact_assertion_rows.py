#!/usr/bin/env python3
"""Verify exact assertion-row reductions and reviewed semantic-update provenance."""

from __future__ import annotations

import argparse
import csv
import hashlib
import json
import re
import subprocess
import sys
from pathlib import Path


OPENING_REVISION = "1db922ca891cf0f1ec8c8487b0975bc6a875c141"
INVENTORY = Path("ci/exact_assertion_rows.v1.tsv")
SEMANTIC_UPDATES = Path("ci/exact_assertion_semantic_updates.v1.tsv")
COLUMNS = (
    "path",
    "macro",
    "opening_lines",
    "opening_sha256",
    "closing_lines",
    "closing_sha256",
    "gross_deletion",
    "replacement_lines",
    "net_reduction",
    "assertion_count",
    "assertion_sha256",
)
SEMANTIC_UPDATE_COLUMNS = (
    "path",
    "order",
    "commit",
    "blob_oid",
    "lines",
    "sha256",
    "assertion_count",
    "assertion_sha256",
)
EXPECTED_SEMANTIC_UPDATE_REVISIONS = {
    "crates/iroha_core/src/privacy_engines/bootle_lantern/issuance_store.rs": (
        "66282fbaa4b82477c9cb8fc9442403d99c21ef1b",
    ),
    "crates/iroha_config/tests/fixtures.rs": (
        "f23cc7e658011fb70083942d13b37e6e95f3064d",
        "4afcc881e4b7bec5c5997211e4766b29917ad3cb",
    ),
    "crates/iroha_data_model/src/sorafs/reputation.rs": (
        "c2599ce52c4f66162bbebfb99961e04c63b10410",
    ),
    "crates/iroha_data_model/src/transaction/signed.rs": (
        "c2599ce52c4f66162bbebfb99961e04c63b10410",
    ),
    "crates/iroha_core/src/smartcontracts/isi/staking.rs": (
        "c2599ce52c4f66162bbebfb99961e04c63b10410",
    ),
}
EXPECTED_SEMANTIC_UPDATE_COUNT = 6
EXPECTED_FILE_COUNT = 64
EXPECTED_NET_REDUCTION = 52_808
MINIMUM_NET_REDUCTION = 51_000
SPLIT_SUCCESSORS = {
    "crates/iroha_data_model/src/transaction/signed.rs": (
        "c2599ce52c4f66162bbebfb99961e04c63b10410",
        (
            "crates/iroha_data_model/src/transaction/signed_model_tests.rs",
            "crates/iroha_data_model/src/transaction/signed/attachments_tests.rs",
            "crates/iroha_data_model/src/transaction/signed/builder_construction.rs",
            "crates/iroha_data_model/src/transaction/signed/fault_injection_tests.rs",
            "crates/iroha_data_model/src/transaction/signed/genesis_domain_test.rs",
            "crates/iroha_data_model/src/transaction/signed/result_json_test.rs",
            "crates/iroha_data_model/src/transaction/signed/ttl_tests.rs",
        ),
    ),
}
SEMANTIC_ASSERTION_RELOCATIONS = {
    "crates/iroha_core/src/smartcontracts/isi/staking.rs":
        "crates/iroha_core/src/smartcontracts/isi/staking_core_tests.rs",
}


def _sha256(payload: bytes) -> str:
    return hashlib.sha256(payload).hexdigest()


def _git_show_at(root: Path, revision: str, relative: str) -> bytes:
    return subprocess.run(
        ["git", "show", f"{revision}:{relative}"],
        cwd=root,
        check=True,
        capture_output=True,
    ).stdout


def _git_show(root: Path, relative: str) -> bytes:
    return _git_show_at(root, OPENING_REVISION, relative)


def _git_blob_oid(payload: bytes) -> str:
    """Return the repository's SHA-1 Git blob identity for ``payload``."""
    preimage = f"blob {len(payload)}\0".encode() + payload
    return hashlib.sha1(preimage, usedforsecurity=False).hexdigest()


def _load_inventory(root: Path, findings: list[str]) -> list[dict[str, str]]:
    path = root / INVENTORY
    if path.is_symlink() or not path.is_file():
        findings.append(f"missing or non-regular inventory: {INVENTORY}")
        return []
    lines = path.read_text(encoding="utf-8").splitlines()
    expected = f"# schema=1 opening_revision={OPENING_REVISION}"
    if not lines or lines[0] != expected:
        findings.append("inventory provenance header drifted")
        return []
    reader = csv.DictReader(lines[1:], delimiter="\t")
    if tuple(reader.fieldnames or ()) != COLUMNS:
        findings.append("inventory column schema drifted")
        return []
    rows = list(reader)
    if len(rows) != EXPECTED_FILE_COUNT:
        findings.append("inventory file count drifted")
    return rows


def _load_semantic_updates(
    root: Path, findings: list[str]
) -> dict[str, list[dict[str, str]]]:
    path = root / SEMANTIC_UPDATES
    if path.is_symlink() or not path.is_file():
        if EXPECTED_SEMANTIC_UPDATE_COUNT:
            findings.append(f"missing or non-regular semantic update inventory: {SEMANTIC_UPDATES}")
        return {}
    lines = path.read_text(encoding="utf-8").splitlines()
    expected = f"# schema=1 base_opening_revision={OPENING_REVISION}"
    if not lines or lines[0] != expected:
        findings.append("semantic update provenance header drifted")
        return {}
    reader = csv.DictReader(lines[1:], delimiter="\t")
    if tuple(reader.fieldnames or ()) != SEMANTIC_UPDATE_COLUMNS:
        findings.append("semantic update column schema drifted")
        return {}
    rows = list(reader)
    if len(rows) != EXPECTED_SEMANTIC_UPDATE_COUNT:
        findings.append("semantic update count drifted")

    updates: dict[str, list[dict[str, str]]] = {}
    seen: set[tuple[str, str]] = set()
    for row in rows:
        relative = row.get("path", "")
        revision = row.get("commit", "")
        path_value = Path(relative)
        if path_value.is_absolute() or ".." in path_value.parts:
            findings.append(f"unsafe semantic update path: {relative or '<empty>'}")
            continue
        if re.fullmatch(r"[0-9a-f]{40}", revision) is None:
            findings.append(f"invalid semantic update commit: {relative or '<empty>'}")
            continue
        identity = (relative, revision)
        if identity in seen:
            findings.append(f"duplicate semantic update: {relative}@{revision}")
            continue
        seen.add(identity)
        updates.setdefault(relative, []).append(row)

    for relative, rows_for_path in updates.items():
        try:
            rows_for_path.sort(key=lambda row: int(row["order"]))
        except (KeyError, ValueError):
            findings.append(f"invalid semantic update order: {relative}")
            continue
        orders = [int(row["order"]) for row in rows_for_path]
        if orders != list(range(1, len(rows_for_path) + 1)):
            findings.append(f"semantic update order is not contiguous: {relative}")

    observed_revisions = {
        relative: tuple(row["commit"] for row in rows_for_path)
        for relative, rows_for_path in updates.items()
    }
    if observed_revisions != EXPECTED_SEMANTIC_UPDATE_REVISIONS:
        findings.append("semantic update revision inventory drifted")
    return updates


def _scan_tokens(source: bytes) -> list[bytes]:
    """Return Rust lexical tokens while discarding only trivia."""
    tokens: list[bytes] = []
    index = 0
    size = len(source)
    punct = b"(){}[]!,:;.=+-*/%&|^<>?@#~$"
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
            end = index + 2
            while end < size and depth:
                if source.startswith(b"/*", end):
                    depth += 1
                    end += 2
                elif source.startswith(b"*/", end):
                    depth -= 1
                    end += 2
                else:
                    end += 1
            if depth:
                raise ValueError("unterminated block comment")
            index = end
            continue
        raw_prefix = None
        if source.startswith(b"br", index):
            raw_prefix = 2
        elif source.startswith(b"r", index):
            raw_prefix = 1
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
                tokens.append(source[index:end])
                index = end
                continue
        byte_prefix = byte == ord("b") and index + 1 < size and source[index + 1] in (
            ord('"'),
            ord("'"),
        )
        quote = source[index + (1 if byte_prefix else 0)] if (
            byte in (ord('"'), ord("'")) or byte_prefix
        ) else None
        if quote == ord("'") and not byte_prefix:
            # A bare apostrophe usually starts a lifetime or loop label. It is
            # a character literal only when one scalar/escape is immediately
            # followed by the closing apostrophe.
            cursor = index + 1
            if cursor < size and source[cursor] == ord("\\"):
                cursor += 2
                if cursor < size and source[cursor - 1 : cursor] in (b"x", b"u"):
                    while cursor < size and source[cursor : cursor + 1] != b"'":
                        cursor += 1
            elif cursor < size:
                first = source[cursor]
                width = 1 if first < 0x80 else 2 if first < 0xE0 else 3 if first < 0xF0 else 4
                cursor += width
            if cursor >= size or source[cursor : cursor + 1] != b"'":
                tokens.append(b"'")
                index += 1
                continue
        if quote is not None:
            end = index + (2 if byte_prefix else 1)
            escaped = False
            while end < size:
                current = source[end]
                end += 1
                if escaped:
                    escaped = False
                elif current == ord("\\"):
                    escaped = True
                elif current == quote:
                    break
            tokens.append(source[index:end])
            index = end
            continue
        if byte in punct:
            tokens.append(source[index : index + 1])
            index += 1
            continue
        end = index + 1
        while end < size and source[end] not in b" \t\r\n" + punct:
            if source.startswith(b"//", end) or source.startswith(b"/*", end):
                break
            end += 1
        tokens.append(source[index:end])
        index = end
    return tokens


def _find_matching(tokens: list[bytes], opening: int) -> int:
    pairs = {b"(": b")", b"{": b"}", b"[": b"]"}
    stack: list[bytes] = []
    for index in range(opening, len(tokens)):
        token = tokens[index]
        if token in pairs:
            stack.append(pairs[token])
        elif stack and token == stack[-1]:
            stack.pop()
            if not stack:
                return index
    raise ValueError("unbalanced delimiter")


def _expand(
    source: bytes, macro: str
) -> tuple[list[bytes], list[tuple[str, tuple[str, ...]]], int]:
    tokens = _scan_tokens(source)
    macro_bytes = macro.encode()
    expanded: list[bytes] = []
    rows: list[tuple[str, tuple[str, ...]]] = []
    index = 0
    definitions = 0
    while index < len(tokens):
        if (
            index + 3 < len(tokens)
            and tokens[index] == b"macro_rules"
            and tokens[index + 1] == b"!"
            and tokens[index + 2] == macro_bytes
            and tokens[index + 3] == b"{"
        ):
            end = _find_matching(tokens, index + 3)
            index = end + 1
            definitions += 1
            continue
        if (
            index + 3 < len(tokens)
            and tokens[index] == macro_bytes
            and tokens[index + 1] == b"!"
            and tokens[index + 2] in (b"(", b"{")
        ):
            end = _find_matching(tokens, index + 2)
            body = tokens[index + 3 : end]
            if tokens[index + 2] == b"(":
                if len(body) < 3 or body[1:3] != [b"=", b">"]:
                    raise ValueError(f"malformed {macro} row")
                kind = body[0]
                original = {
                    b"bool": b"assert",
                    b"eq": b"assert_eq",
                    b"ne": b"assert_ne",
                }.get(kind)
                if original is None:
                    raise ValueError(f"unknown {macro} row kind")
                arguments = body[3:]
                expanded.extend([original, b"!", b"(", *arguments, b")"])
                rows.append(
                    (
                        original.decode(),
                        tuple(
                            token.decode("utf-8", "surrogateescape")
                            for token in arguments
                        ),
                    )
                )
            else:
                generic_rows = _assertion_rows(body)
                if not generic_rows:
                    raise ValueError(f"empty generic {macro} row")
                expanded.extend(body)
                rows.extend(generic_rows)
            index = end + 1
            continue
        expanded.append(tokens[index])
        index += 1
    return expanded, rows, definitions


def _assertion_rows(tokens: list[bytes]) -> list[tuple[str, tuple[str, ...]]]:
    rows: list[tuple[str, tuple[str, ...]]] = []
    index = 0
    names = {b"assert", b"assert_eq", b"assert_ne"}
    while index + 2 < len(tokens):
        if tokens[index] in names and tokens[index + 1] == b"!" and tokens[index + 2] == b"(":
            end = _find_matching(tokens, index + 2)
            rows.append(
                (
                    tokens[index].decode(),
                    tuple(
                        token.decode("utf-8", "surrogateescape")
                        for token in tokens[index + 3 : end]
                    ),
                )
            )
            index = end + 1
        else:
            index += 1
    return rows


def _rows_sha(rows: list[tuple[str, tuple[str, ...]]]) -> str:
    return _sha256(json.dumps(rows, separators=(",", ":")).encode())


def _insertion_delta(
    base: list[tuple[str, tuple[str, ...]]],
    updated: list[tuple[str, tuple[str, ...]]],
) -> list[tuple[str, tuple[str, ...]]] | None:
    """Return ordered additions when ``updated`` preserves every base row."""
    additions: list[tuple[str, tuple[str, ...]]] = []
    base_index = 0
    for row in updated:
        if base_index < len(base) and row == base[base_index]:
            base_index += 1
        else:
            additions.append(row)
    return additions if base_index == len(base) else None


def _is_exact_interleaving(
    combined: list[tuple[str, tuple[str, ...]]],
    base: list[tuple[str, tuple[str, ...]]],
    additions: list[tuple[str, tuple[str, ...]]],
) -> bool:
    """Return whether ``combined`` uses every row from both inputs in order."""
    reachable = {(0, 0)}
    for row in combined:
        next_reachable: set[tuple[int, int]] = set()
        for base_index, addition_index in reachable:
            if base_index < len(base) and row == base[base_index]:
                next_reachable.add((base_index + 1, addition_index))
            if addition_index < len(additions) and row == additions[addition_index]:
                next_reachable.add((base_index, addition_index + 1))
        if not next_reachable:
            return False
        reachable = next_reachable
    return (len(base), len(additions)) in reachable


def _check_split_successor(
    root: Path,
    relative: str,
    macro: str,
    candidate: bytes,
    findings: list[str],
) -> bool:
    successor = SPLIT_SUCCESSORS.get(relative)
    if successor is None:
        return False
    revision, paths = successor
    if macro.encode() in candidate:
        findings.append(f"retired assertion macro remains in split successor: {relative}")
    for successor_relative in paths:
        path = Path(successor_relative)
        candidate_path = root / path
        if candidate_path.is_symlink() or not candidate_path.is_file():
            findings.append(f"missing split-successor source: {successor_relative}")
            continue
        try:
            candidate_path.resolve(strict=True).relative_to(root)
            expected = _git_show_at(root, revision, successor_relative)
        except (ValueError, OSError, subprocess.CalledProcessError) as error:
            findings.append(f"cannot authenticate split successor {successor_relative}: {error}")
            continue
        if candidate_path.read_bytes() != expected:
            findings.append(f"split-successor source identity drifted: {successor_relative}")
    return True


def check(root: Path) -> list[str]:
    root = root.resolve()
    findings: list[str] = []
    rows = _load_inventory(root, findings)
    semantic_updates = _load_semantic_updates(root, findings)
    inventory_by_path = {row.get("path", ""): row for row in rows}
    relocation_successors = set(SEMANTIC_ASSERTION_RELOCATIONS.values())
    seen: set[str] = set()
    definition_counts: dict[str, int] = {}
    total_net = 0
    for row in rows:
        relative = row.get("path", "")
        label = relative or "<empty>"
        if relative in seen:
            findings.append(f"duplicate inventory path: {label}")
            continue
        seen.add(relative)
        path = Path(relative)
        if path.is_absolute() or ".." in path.parts:
            findings.append(f"unsafe inventory path: {label}")
            continue
        candidate_path = root / path
        if candidate_path.is_symlink() or not candidate_path.is_file():
            findings.append(f"missing or non-regular source: {label}")
            continue
        try:
            candidate_path.resolve(strict=True).relative_to(root)
        except ValueError:
            findings.append(f"source escapes repository root: {label}")
            continue
        try:
            opening = _git_show(root, relative)
        except (OSError, subprocess.CalledProcessError) as error:
            findings.append(f"cannot read opening source {label}: {error}")
            continue
        candidate = candidate_path.read_bytes()
        try:
            numbers = {key: int(row[key]) for key in (
                "opening_lines", "closing_lines", "gross_deletion", "replacement_lines",
                "net_reduction", "assertion_count",
            )}
        except (KeyError, ValueError):
            findings.append(f"invalid numeric inventory field: {label}")
            continue
        if len(opening.splitlines()) != numbers["opening_lines"] or _sha256(opening) != row["opening_sha256"]:
            findings.append(f"opening identity drifted: {label}")
        if len(candidate.splitlines()) != numbers["closing_lines"] or _sha256(candidate) != row["closing_sha256"]:
            findings.append(f"closing identity drifted: {label}")
        if numbers["gross_deletion"] - numbers["replacement_lines"] != numbers["net_reduction"]:
            findings.append(f"line accounting is inconsistent: {label}")
        if numbers["opening_lines"] - numbers["closing_lines"] != numbers["net_reduction"]:
            findings.append(f"opening/closing line delta drifted: {label}")
        total_net += numbers["net_reduction"]
        split_successor = _check_split_successor(
            root, relative, row["macro"], candidate, findings
        )
        try:
            opening_tokens = _scan_tokens(opening)
            if split_successor:
                expanded_tokens = _scan_tokens(candidate)
                converted: list[tuple[str, tuple[str, ...]]] = []
                definitions = 0
            else:
                expanded_tokens, converted, definitions = _expand(candidate, row["macro"])
        except (UnicodeError, ValueError) as error:
            findings.append(f"cannot expand assertion rows for {label}: {error}")
            continue
        if not split_successor:
            definition_counts[row["macro"]] = (
                definition_counts.get(row["macro"], 0) + definitions
            )
        opening_rows = _assertion_rows(opening_tokens)
        expanded_rows = _assertion_rows(expanded_tokens)
        if len(opening_rows) != numbers["assertion_count"] or _rows_sha(opening_rows) != row["assertion_sha256"]:
            findings.append(f"opening assertion inventory drifted: {label}")
        updates = semantic_updates.get(relative, [])
        if updates:
            approved_rows: list[tuple[str, tuple[str, ...]]] | None = None
            for update in updates:
                revision = update["commit"]
                try:
                    semantic_source = _git_show_at(root, revision, relative)
                    semantic_lines = int(update["lines"])
                    semantic_assertions = int(update["assertion_count"])
                except (KeyError, ValueError, OSError, subprocess.CalledProcessError) as error:
                    findings.append(
                        f"cannot read semantic update source {label}@{revision}: {error}"
                    )
                    continue
                if (
                    len(semantic_source.splitlines()) != semantic_lines
                    or _sha256(semantic_source) != update["sha256"]
                    or _git_blob_oid(semantic_source) != update["blob_oid"]
                ):
                    findings.append(f"semantic update source identity drifted: {label}@{revision}")
                try:
                    approved_rows = _assertion_rows(_scan_tokens(semantic_source))
                except (UnicodeError, ValueError) as error:
                    findings.append(
                        f"cannot scan semantic update assertions {label}@{revision}: {error}"
                    )
                    continue
                if (
                    len(approved_rows) != semantic_assertions
                    or _rows_sha(approved_rows) != update["assertion_sha256"]
                ):
                    findings.append(
                        f"semantic update assertion inventory drifted: {label}@{revision}"
                    )
            relocation_successor = SEMANTIC_ASSERTION_RELOCATIONS.get(relative)
            if approved_rows is None:
                findings.append(f"semantic-source assertion stream drifted: {label}")
            elif relocation_successor is None:
                if expanded_rows != approved_rows:
                    findings.append(f"semantic-source assertion stream drifted: {label}")
            else:
                reviewed_additions = _insertion_delta(opening_rows, approved_rows)
                if not reviewed_additions:
                    findings.append(
                        f"semantic update is not a nonempty additive assertion stream: {label}"
                    )
                if expanded_rows != opening_rows:
                    findings.append(
                        f"semantic relocation source assertion stream drifted: {label}"
                    )
                successor_row = inventory_by_path.get(relocation_successor)
                successor_path = root / relocation_successor
                if successor_row is None:
                    findings.append(
                        f"semantic assertion relocation successor is not guarded: {relocation_successor}"
                    )
                elif successor_path.is_symlink() or not successor_path.is_file():
                    findings.append(
                        f"missing semantic assertion relocation successor: {relocation_successor}"
                    )
                elif reviewed_additions:
                    try:
                        successor_opening = _git_show(root, relocation_successor)
                        successor_opening_rows = _assertion_rows(
                            _scan_tokens(successor_opening)
                        )
                        successor_expanded, _, _ = _expand(
                            successor_path.read_bytes(), successor_row["macro"]
                        )
                        successor_rows = _assertion_rows(successor_expanded)
                    except (
                        KeyError,
                        OSError,
                        subprocess.CalledProcessError,
                        UnicodeError,
                        ValueError,
                    ) as error:
                        findings.append(
                            f"cannot authenticate semantic assertion relocation "
                            f"{label} -> {relocation_successor}: {error}"
                        )
                    else:
                        if not _is_exact_interleaving(
                            successor_rows,
                            successor_opening_rows,
                            reviewed_additions,
                        ):
                            findings.append(
                                f"semantic-source relocated assertion stream drifted: "
                                f"{label} -> {relocation_successor}"
                            )
        elif relative not in relocation_successors and opening_rows != expanded_rows:
            findings.append(f"macro-expanded assertion stream drifted: {label}")
        if not converted and not split_successor:
            findings.append(f"no compact assertion rows found: {label}")
    for relative in sorted(set(semantic_updates) - seen):
        findings.append(f"semantic update path is not assertion-row guarded: {relative}")
    for relative in sorted(set(SPLIT_SUCCESSORS) - seen):
        findings.append(f"split-successor path is not assertion-row guarded: {relative}")
    for source, successor in sorted(SEMANTIC_ASSERTION_RELOCATIONS.items()):
        if source not in semantic_updates:
            findings.append(f"semantic assertion relocation source is not reviewed: {source}")
        if source not in seen:
            findings.append(f"semantic assertion relocation source is not guarded: {source}")
        if successor not in seen:
            findings.append(
                f"semantic assertion relocation successor is not guarded: {successor}"
            )
    for macro, count in sorted(definition_counts.items()):
        if count < 1:
            findings.append(
                f"macro definition inventory drifted for {macro}: expected at least 1, found {count}"
            )
    if total_net != EXPECTED_NET_REDUCTION:
        findings.append("aggregate line accounting drifted")
    if total_net < MINIMUM_NET_REDUCTION:
        findings.append("aggregate reduction fell below the required floor")
    return findings


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    args = parser.parse_args()
    findings = check(args.root)
    if findings:
        for finding in findings:
            print(f"error: {finding}", file=sys.stderr)
        return 1
    print(
        f"exact assertion-row guard passed: {EXPECTED_FILE_COUNT} files, "
        f"{EXPECTED_NET_REDUCTION} Rust lines removed"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
