#!/usr/bin/env python3
"""Verify the Torii SoraFS API logical-case registry without Cargo."""

from __future__ import annotations

import argparse
import csv
import hashlib
import json
import re
import subprocess
import sys
from collections import Counter
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
MAIN = Path("crates/iroha_torii/src/sorafs/api.rs")
SOURCES = {
    Path("crates/iroha_torii/src/sorafs/api/admission_format_tests.rs"): {
        "label": "api/admission_format_tests.rs",
        "lines": 1,
        "sha": "8861e00c9a839b67eaa684fd615171c3e63e10c0053f051965108876d44a2ad8",
        "opening_sha": "8caa4a081abc5b1ae2c1d01e20eb12620f9d2c1eb45b01d2cb8a3854767fca62",
    },
    Path("crates/iroha_torii/src/sorafs/api/appeal_finance_endpoint_tests.rs"): {
        "label": "api/appeal_finance_endpoint_tests.rs",
        "lines": 262,
        "sha": "684ec8fa54dd5a8ed33594cc38f2d7ec62434f4981a06c2a4d22692ee1c5b517",
        "opening_sha": "96bb707dffc118f808e7867241549501f17ff16dc4cdf0fab034bb7eb9b91804",
    },
    Path("crates/iroha_torii/src/sorafs/api/appeal_finance_test_support.rs"): {
        "label": "api/appeal_finance_test_support.rs",
        "lines": 1_130,
        "sha": "52faff7fd4fb18f97ef5b327c0df122db37ad745f2c3e7f308c84309a4de3b00",
        "opening_sha": "307775e07796abc1d846a933cc8c442124f3ba88438cae707bdd5f8762273dc6",
    },
    Path("crates/iroha_torii/src/sorafs/api/capacity_snapshot_rendering_tests.rs"): {
        "label": "api/capacity_snapshot_rendering_tests.rs",
        "lines": 5,
        "sha": "2599ba27e4cc9b70aa6c4aff809697b589d957c2c1689b62d62134a782af8c3a",
        "opening_sha": "8553b53448ea70d4b2e3a9dd5a7de41d875955163e683a19978f9876b24004a1",
    },
    Path("crates/iroha_torii/src/sorafs/api/chunk_profile_tests.rs"): {
        "label": "api/chunk_profile_tests.rs",
        "lines": 16,
        "sha": "cc6ea7789c7eb2c0af6fe3c46d1084211096a023ee719c8c7708dc8f1f72ae8e",
        "opening_sha": "4b579cbdaa5ca431db5be5a80488c5bfbaac4170c9fbf00de92d359025dd6390",
    },
    Path("crates/iroha_torii/src/sorafs/api/exact_network_auth_tests.rs"): {
        "label": "api/exact_network_auth_tests.rs",
        "lines": 45,
        "sha": "1f358feeb62c9187c37978a42d51b8f3c4655962e1fc2dfc421ab6cee764cf4b",
        "opening_sha": "c58c2a576f75c6bab2d1b1b1da677f1e0e835da8350131a95fd5604d6a853fa1",
    },
    Path("crates/iroha_torii/src/sorafs/api/governance_dag_signer_test_impl.rs"): {
        "label": "api/governance_dag_signer_test_impl.rs",
        "lines": 25,
        "sha": "353f07d244ec46f868663dc78712a16d38e627a8b3df516deb468cab99d9d79c",
        "opening_sha": "1915cdd43e8b391db97957ca9f3fed5bf57c680a7883194a51bbdc51f5bc93e6",
    },
    Path("crates/iroha_torii/src/sorafs/api/governance_transparency_readback_tests.rs"): {
        "label": "api/governance_transparency_readback_tests.rs",
        "lines": 95,
        "sha": "1f8e73d05513742e96bce66b79dcf3688963c12857b22e5e5b335c0014da7332",
        "opening_sha": "e632baba0ca86e9acdebe07106897123dc8b1bcd36f36685763c98cd69d144a8",
    },
    Path("crates/iroha_torii/src/sorafs/api/remote_hydration_security_tests.rs"): {
        "label": "api/remote_hydration_security_tests.rs",
        "lines": 27,
        "sha": "7676d2158c2f5b76652b2e6d8fd8328fc95f0791923637fce858232caa3d53a5",
        "opening_sha": "d3e708475a4b4536524917e78fa0c243134de0ad486286c85780d53714085b00",
    },
    Path("crates/iroha_torii/src/sorafs/api/reputation_committed_reader_test_support.rs"): {
        "label": "api/reputation_committed_reader_test_support.rs",
        "lines": 78,
        "sha": "b34dc9ce48743c144839bcfe35a2404c2a170402764dfeea0aeb7d52de9c9bc9",
        "opening_sha": "200ca4c193d480d674b398025d73ac9b2c23fb5f3b5e660d2db7e9a72cc726ec",
    },
    Path("crates/iroha_torii/src/sorafs/api/stream_token_enforcement.rs"): {
        "label": "api/stream_token_enforcement.rs",
        "lines": 640,
        "sha": "ba21f6fde9cabfe6d1232565cd30b1f64e76e43ffc6fd5f196a85b50a020d4aa",
        "opening_sha": "ba21f6fde9cabfe6d1232565cd30b1f64e76e43ffc6fd5f196a85b50a020d4aa",
    },
    MAIN: {
        "label": "api.rs",
        "lines": 35_972,
        "sha": "1316e82689d9eb6400cd4f08355fa49578faa2f21c9896bfa5038733c64739ac",
        "opening_sha": "04d5bec375938735f1d07e7d799d54babfa2a133cb4130e9e91c959708c57c20",
    },
}
ASSET = Path(
    "crates/iroha_torii/src/sorafs/api/"
    "sorafs_api_logical_case_inventory.v1.tsv"
)
CHECKER = Path("scripts/check_torii_sorafs_api_logical_registry.py")
MUTATION_TEST = Path("scripts/tests/check_torii_sorafs_api_logical_registry_test.py")
ASSET_BYTES = 94_210
ASSET_SHA256 = "5ab2344d10675b63b17d984a941dfcdeae2ab5069bdbf2f5155a6503e7281cde"
OPENING_LINES = 55_152
CLOSING_LINES = 38_296
NET_REDUCTION = 16_856
LOGICAL_CASES = 308
ASSERTION_COUNT = 1_508
MODE_COUNTS = Counter({"async": 162, "sync": 146})
AGGREGATES = {
    "inventory": "5824592a81b12783f837028f38e9caa0e77fd8d02d6b0dc09dc4f615afe98b12",
    "names": "21bc0ec5f183cba1883e0bb81cd6dbc43e16c784f24e53a5645f7afa0a7229ff",
    "attrs": "684da8bc721edf3ccf274f1359b7c09e9d0e55bf60698602e480ee48dc1c7919",
    "bodies": "92b3e5bf40940229158feab8609a324a39e1c2474fea4d4b92f1342d51bb30cb",
    "assertions": "5c5a357256f004bee3fba1bb8ca3a15718cf0156fc0f52d41aae42d135eb3d38",
    "external": "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945",
}
REVIEWED_SOURCE_POSTIMAGES = {
    Path("crates/iroha_torii/src/sorafs/api/stream_token_enforcement.rs"): {
        "revision": "c2599ce52c4f66162bbebfb99961e04c63b10410",
        "reviewed_lines": 616,
        "reviewed_sha256": (
            "a7d1946f03d33a90dbd07e6ab0c8e8265f8cd1c01c852a971d6af935c1a8de37"
        ),
        "body_marker": "#[derive(Debug)]",
        "import_token_multiset_sha256": (
            "e3a906debd3d1bb57e3d7a4bf1777451f96e9388f85259450c898a7094bea1cd"
        ),
        "body_nonblank_sha256": (
            "86da3d81090840ac38f060b35ce0ee1571913598c88ed3a7d883f6c1c014b047"
        ),
    },
}
FIELDS = (
    "stable_id",
    "opening_name",
    "source",
    "mode",
    "attr_sha256",
    "body_sha256",
    "assertion_sha256",
    "assertion_count",
)
RAW = re.compile(r'(?:br|cr|r)(\#*)"')
ASSERT = re.compile(
    r"\b(?:assert|assert_eq|assert_ne|debug_assert|debug_assert_eq|"
    r"debug_assert_ne)\s*!\s*([({\[])"
)
CALL = re.compile(
    r'^sorafs_api_logical_case!\((?P<attrs>.*?)\s+'
    r'(?P<mode>sync|async)\s+(?P<id>sorafs_api_case_\d{4}),\s*'
    r'"(?P<name>[A-Za-z0-9_]+)",\s*'
    r'"(?P<attr>[0-9a-f]{64})",\s*'
    r'"(?P<body_sha>[0-9a-f]{64})",\s*'
    r'"(?P<assertion>[0-9a-f]{64})",\s*'
    r'(?P<count>\d+)\s*=>\s*(?P<body>\{.*\})\);$',
    re.DOTALL,
)


def _sha(payload: bytes | str) -> str:
    if isinstance(payload, str):
        payload = payload.encode()
    return hashlib.sha256(payload).hexdigest()


def _json_sha(value: object) -> str:
    return _sha(json.dumps(value, separators=(",", ":")))


def _reviewed_postimage_fingerprints(
    source: str, marker: str
) -> tuple[str, str]:
    """Return order-insensitive import and exact nonblank body identities."""

    prefix, boundary, suffix = source.partition(marker)
    if not boundary:
        raise ValueError(f"reviewed postimage body marker is missing: {marker}")
    import_tokens = re.findall(
        r"::|[A-Za-z_][A-Za-z0-9_]*|[{};,*!#\[\]]", prefix
    )
    import_digest = _sha("\0".join(sorted(import_tokens)))
    body = "\n".join(
        line for line in (boundary + suffix).splitlines() if line.strip()
    ) + "\n"
    return import_digest, _sha(body)


def _check_reviewed_postimage(
    root: Path,
    relative: Path,
    source: str,
    contract: dict[str, object],
) -> list[str]:
    """Authenticate a reconciled source against its reviewed upstream postimage."""

    errors: list[str] = []
    marker = str(contract["body_marker"])
    try:
        import_digest, body_digest = _reviewed_postimage_fingerprints(source, marker)
    except ValueError as error:
        return [f"{relative}: {error}"]
    if import_digest != contract["import_token_multiset_sha256"]:
        errors.append(f"{relative}: reviewed postimage import inventory drifted")
    if body_digest != contract["body_nonblank_sha256"]:
        errors.append(f"{relative}: reviewed postimage body drifted")

    # Mutation fixtures intentionally carry no Git metadata. The real repository
    # additionally proves that the review revision still has the exact source
    # identity and the same semantic fingerprints.
    if (root / ".git").exists():
        try:
            reviewed = subprocess.run(
                [
                    "git",
                    "show",
                    f"{contract['revision']}:{relative.as_posix()}",
                ],
                cwd=root,
                check=True,
                capture_output=True,
            ).stdout
            reviewed_source = reviewed.decode("utf-8")
        except (OSError, UnicodeDecodeError, subprocess.CalledProcessError) as error:
            errors.append(f"{relative}: cannot read reviewed postimage: {error}")
        else:
            if (
                len(reviewed.splitlines()) != contract["reviewed_lines"]
                or _sha(reviewed) != contract["reviewed_sha256"]
            ):
                errors.append(f"{relative}: reviewed postimage identity drifted")
            try:
                reviewed_fingerprints = _reviewed_postimage_fingerprints(
                    reviewed_source, marker
                )
            except ValueError as error:
                errors.append(f"{relative}: {error}")
            else:
                if reviewed_fingerprints != (import_digest, body_digest):
                    errors.append(
                        f"{relative}: reconciled source diverges from reviewed postimage"
                    )
    return errors


def _read(root: Path, relative: Path) -> tuple[bytes, str]:
    path = root / relative
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"missing or non-regular registry input: {relative}")
    payload = path.read_bytes()
    try:
        return payload, payload.decode()
    except UnicodeDecodeError as error:
        raise ValueError(f"registry input is not UTF-8: {relative}") from error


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
            while comment_depth and cursor < len(source):
                if source.startswith("/*", cursor):
                    comment_depth += 1
                    cursor += 2
                elif source.startswith("*/", cursor):
                    comment_depth -= 1
                    cursor += 2
                else:
                    cursor += 1
            if comment_depth:
                raise ValueError("unterminated block comment")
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
    raise ValueError(f"unmatched delimiter at byte {offset}")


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
            comment_depth = 1
            cursor += 2
            while comment_depth and cursor < len(source):
                if source.startswith("/*", cursor):
                    comment_depth += 1
                    cursor += 2
                elif source.startswith("*/", cursor):
                    comment_depth -= 1
                    cursor += 2
                else:
                    cursor += 1
            if comment_depth:
                raise ValueError("unterminated block comment")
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


def _asset_rows(
    text: str,
) -> tuple[dict[str, str], dict[str, str], list[dict[str, str]]]:
    headers: dict[str, str] = {}
    opening_sources: dict[str, str] = {}
    table: list[str] = []
    for line in text.splitlines():
        if line.startswith("# opening_source_sha256\t"):
            _, label, digest = line[2:].split("\t")
            if label in opening_sources:
                raise ValueError(f"duplicate opening source header: {label}")
            opening_sources[label] = digest
        elif line.startswith("# ") and "\t" in line:
            key, value = line[2:].split("\t", 1)
            if key in headers:
                raise ValueError(f"duplicate inventory header: {key}")
            headers[key] = value
        elif not line.startswith("#"):
            table.append(line)
    reader = csv.DictReader(table, delimiter="\t")
    if tuple(reader.fieldnames or ()) != FIELDS:
        raise ValueError(f"unexpected inventory schema: {reader.fieldnames!r}")
    return headers, opening_sources, list(reader)


def _invocations(source: str) -> tuple[list[dict[str, object]], list[str]]:
    token = "sorafs_api_logical_case!("
    rows: list[dict[str, object]] = []
    errors: list[str] = []
    cursor = 0
    while (offset := source.find(token, cursor)) >= 0:
        opening = offset + len(token) - 1
        try:
            closing = _matching(source, opening)
        except (KeyError, ValueError) as error:
            errors.append(str(error))
            break
        inside = source[opening + 1 : closing]
        if inside.lstrip().startswith("@function"):
            cursor = closing + 1
            continue
        if source[closing + 1 : closing + 2] != ";":
            errors.append("logical-case invocation lacks a trailing semicolon")
            cursor = closing + 1
            continue
        match = CALL.fullmatch(source[offset : closing + 2])
        if match is None:
            errors.append("malformed Torii SoraFS API logical-case invocation")
            cursor = closing + 2
            continue
        body = match["body"]
        try:
            assertions = _assertions(body)
            attrs_actual = _sha(_compact(match["attrs"]))
            body_actual = _sha(_compact(body))
            assertion_actual = _json_sha(assertions)
        except ValueError as error:
            errors.append(str(error))
            cursor = closing + 2
            continue
        rows.append(
            {
                "start": offset,
                "end": closing + 2,
                "id": match["id"],
                "name": match["name"],
                "mode": match["mode"],
                "attrs_meta": match["attr"],
                "attrs_actual": attrs_actual,
                "body_meta": match["body_sha"],
                "body_actual": body_actual,
                "assertion_meta": match["assertion"],
                "assertion_actual": assertion_actual,
                "count_meta": int(match["count"]),
                "count_actual": len(assertions),
            }
        )
        cursor = closing + 2
    return rows, errors


def _operational_selectors(root: Path, internal: set[str]) -> set[str]:
    excluded = {
        (root / ASSET).resolve(),
        (root / CHECKER).resolve(),
        (root / MUTATION_TEST).resolve(),
        *((root / path).resolve() for path in SOURCES),
        (root / "specs/agents/env_var_inventory.json").resolve(),
        (root / "specs/agents/env_var_inventory.md").resolve(),
    }
    paths: list[Path] = []
    for name in (".github", "ci", "scripts", "formal", "specs"):
        base = root / name
        if base.exists():
            paths.extend(base.rglob("*"))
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


def _macro_body(source: str) -> str:
    marker = "macro_rules! sorafs_api_logical_case"
    start = source.find(marker)
    if start < 0:
        raise ValueError("typed registry macro is missing")
    opening = source.find("{", start + len(marker))
    if opening < 0:
        raise ValueError("typed registry macro body is missing")
    return source[start : _matching(source, opening) + 1]


def check(root: Path) -> list[str]:
    """Return deterministic Torii SoraFS API registry violations."""

    root = root.resolve()
    errors: list[str] = []
    texts: dict[Path, str] = {}
    for relative, expected in SOURCES.items():
        try:
            payload, text = _read(root, relative)
        except ValueError as error:
            errors.append(str(error))
            continue
        texts[relative] = text
        lines = len(text.splitlines())
        if lines != expected["lines"]:
            errors.append(
                f"{relative}: expected {expected['lines']} lines, found {lines}"
            )
        actual_sha = _sha(payload)
        if actual_sha != expected["sha"]:
            errors.append(
                f"{relative}: SHA-256 mismatch: expected {expected['sha']}, "
                f"found {actual_sha}"
            )
        postimage = REVIEWED_SOURCE_POSTIMAGES.get(relative)
        if postimage is not None:
            errors.extend(_check_reviewed_postimage(root, relative, text, postimage))

    try:
        asset_payload, asset_text = _read(root, ASSET)
        headers, opening_sources, rows = _asset_rows(asset_text)
    except ValueError as error:
        errors.append(str(error))
        return errors
    if len(asset_payload) != ASSET_BYTES or _sha(asset_payload) != ASSET_SHA256:
        errors.append(f"{ASSET}: byte identity drifted")

    expected_headers = {
        "opening_family_rust_lines": str(OPENING_LINES),
        "logical_case_count": str(LOGICAL_CASES),
        "external_operational_selector_count": "0",
        **{f"{key}_sha256": value for key, value in AGGREGATES.items()},
    }
    for key, expected in expected_headers.items():
        if headers.get(key) != expected:
            errors.append(f"{ASSET}: {key} header drifted")
    expected_opening_sources = {
        str(expected["label"]): str(expected["opening_sha"])
        for expected in SOURCES.values()
    }
    if opening_sources != expected_opening_sources:
        errors.append(f"{ASSET}: opening source provenance drifted")
    if len(rows) != LOGICAL_CASES:
        errors.append(f"{ASSET}: expected {LOGICAL_CASES} cases, found {len(rows)}")

    expected_ids = [f"sorafs_api_case_{index:04d}" for index in range(1, LOGICAL_CASES + 1)]
    if [row["stable_id"] for row in rows] != expected_ids:
        errors.append(f"{ASSET}: stable IDs are not sequential and complete")
    names = [row["opening_name"] for row in rows]
    if len(set(names)) != len(names):
        errors.append(f"{ASSET}: opening names are not unique")
    allowed_sources = {str(expected["label"]) for expected in SOURCES.values()}
    if any(row["source"] not in allowed_sources for row in rows):
        errors.append(f"{ASSET}: a row escapes the governed source closure")
    if Counter(row["mode"] for row in rows) != MODE_COUNTS:
        errors.append(f"{ASSET}: sync/async mode counts drifted")

    valid_rows = True
    cases: list[list[object]] = []
    for row in rows:
        if not all(
            re.fullmatch(r"[0-9a-f]{64}", row[field] or "")
            for field in ("attr_sha256", "body_sha256", "assertion_sha256")
        ):
            valid_rows = False
        try:
            assertion_count = int(row["assertion_count"])
        except (TypeError, ValueError):
            valid_rows = False
            assertion_count = -1
        cases.append(
            [
                row["stable_id"],
                row["opening_name"],
                row["source"],
                row["mode"],
                row["attr_sha256"],
                row["body_sha256"],
                row["assertion_sha256"],
                assertion_count,
            ]
        )
    if not valid_rows:
        errors.append(f"{ASSET}: malformed digest or assertion-count field")
    derived = {
        "inventory": _json_sha(cases),
        "names": _json_sha([row[1] for row in cases]),
        "attrs": _json_sha([row[4] for row in cases]),
        "bodies": _json_sha([row[5] for row in cases]),
        "assertions": _json_sha([[row[6], row[7]] for row in cases]),
        "external": _json_sha([]),
    }
    if derived != AGGREGATES:
        errors.append(f"{ASSET}: row aggregates drifted")
    if sum(int(row[7]) for row in cases) != ASSERTION_COUNT:
        errors.append(f"{ASSET}: ordered assertion count drifted")

    observed_rows: list[tuple[str, tuple[object, ...]]] = []
    internal_names = set(names)
    internal_ids = set(expected_ids)
    for relative, expected in SOURCES.items():
        source = texts.get(relative, "")
        invocations, invocation_errors = _invocations(source)
        errors.extend(f"{relative}: {error}" for error in invocation_errors)
        label = expected["label"]
        for row in invocations:
            observed_rows.append(
                (
                    str(row["id"]),
                    (
                        row["name"],
                        label,
                        row["mode"],
                        row["attrs_meta"],
                        row["body_meta"],
                        row["assertion_meta"],
                        row["count_meta"],
                    ),
                )
            )
        if any(
            row["attrs_meta"] != row["attrs_actual"]
            or row["body_meta"] != row["body_actual"]
            or row["assertion_meta"] != row["assertion_actual"]
            or row["count_meta"] != row["count_actual"]
            for row in invocations
        ):
            errors.append(f"{relative}: invocation attrs, bodies, or assertions drifted")
        residual = source
        for row in sorted(invocations, key=lambda item: int(item["start"]), reverse=True):
            residual = residual[: int(row["start"])] + residual[int(row["end"]) :]
        residual_words = set(re.findall(r"\b[A-Za-z_][A-Za-z0-9_]*\b", residual))
        if residual_words & internal_names:
            errors.append(f"{relative}: opening names became source selectors")
        if residual_words & internal_ids:
            errors.append(f"{relative}: stable IDs escaped typed invocations")

    if len(observed_rows) != LOGICAL_CASES:
        errors.append(
            f"expected {LOGICAL_CASES} typed source invocations, "
            f"found {len(observed_rows)}"
        )
    if len({stable_id for stable_id, _ in observed_rows}) != len(observed_rows):
        errors.append("typed source invocations contain duplicate stable IDs")
    observed = dict(observed_rows)
    expected = {
        row["stable_id"]: (
            row["opening_name"],
            row["source"],
            row["mode"],
            row["attr_sha256"],
            row["body_sha256"],
            row["assertion_sha256"],
            int(row["assertion_count"]),
        )
        for row in rows
        if (row["assertion_count"] or "").isdigit()
    }
    if observed != expected:
        errors.append("typed source invocations do not match the inventory")

    selectors = _operational_selectors(root, internal_names)
    if selectors:
        errors.append(
            "internal opening names became operational selectors: "
            + ", ".join(sorted(selectors))
        )

    main = texts.get(MAIN, "")
    include = 'include_str!("api/sorafs_api_logical_case_inventory.v1.tsv")'
    if main.count(include) != 1:
        errors.append("inventory must have exactly one include_str! consumer")
    try:
        macro = _macro_body(main)
    except ValueError as error:
        errors.append(f"{MAIN}: {error}")
    else:
        for label, digest in AGGREGATES.items():
            if macro.count(f'"{digest}"') != 2:
                errors.append(f"{MAIN}: {label} aggregate source binding drifted")
        if macro.count("SORAFS_API_LOGICAL_CASE_INVENTORY_V1") != 2:
            errors.append(f"{MAIN}: inventory bytes are not bound in both macro modes")
        if macro.count(f"{LOGICAL_CASES},") != 2:
            errors.append(f"{MAIN}: logical-case count source binding drifted")
    if sum(int(expected["lines"]) for expected in SOURCES.values()) != CLOSING_LINES:
        errors.append("closing family line accounting drifted")
    if OPENING_LINES - CLOSING_LINES != NET_REDUCTION:
        errors.append("opening/closing family line accounting drifted")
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
        "Torii SoraFS API logical registry passed: "
        f"{LOGICAL_CASES} cases, {ASSERTION_COUNT} ordered assertions, "
        f"{NET_REDUCTION} Rust lines removed"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
