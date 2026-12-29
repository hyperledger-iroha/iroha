#!/usr/bin/env python3
"""Verify the source-bound Sumeragi localnet smoke registry without execution.

The accepted opening/candidate evidence remains explicit while the current
postimage separately binds the compact child sources and reconciled operational
selector closure.
"""

from __future__ import annotations

import argparse
from collections import Counter
import csv
import hashlib
import json
import re
import sys
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
MAIN = Path("integration_tests/tests/sumeragi_localnet_smoke.rs")
IDLE = Path("integration_tests/tests/sumeragi_localnet_smoke/idle_chain.rs")
CONFIG_PATHS = Path("integration_tests/tests/sumeragi_localnet_smoke/config_paths.rs")
ASSET = Path(
    "integration_tests/tests/sumeragi_localnet_smoke/"
    "sumeragi_localnet_logical_case_inventory.v1.tsv"
)
ACCEPTED_CANDIDATE_SOURCES = {
    MAIN: (6_169, 370_290, "5e008fbc35c1c93895814c46e8845ade9c107b54a85ec33102891f8805ddf3d7"),
    IDLE: (554, 24_340, "e8e4c24aac955a121b749844bacc56aafa2634fff627a1e5d79731ccacfd1ec8"),
    CONFIG_PATHS: (42, 1_256, "20f5cac39a8a930ad08517c629da0509f7b52bf65cc0028bc6055aaba393f409"),
}
SOURCES = {
    **ACCEPTED_CANDIDATE_SOURCES,
    IDLE: (524, 24_310, "23816f3853e964c81b9d9cf2640c8afe241209cc8108d725cc6e0cde71c1a89a"),
    CONFIG_PATHS: (41, 1_255, "cdfb07cba086b81bc95a5c58b94b52d7c0e79cbcaef6f78b1a0f73005338e470"),
}
OPENING_SOURCES = {
    MAIN: (10_099, 377_264, "e17b1f5fc8d1e9b0edb4714629e8cf382f9f06e155025979ac6ee3f0e70afb11"),
    IDLE: (554, 24_340, "e8e4c24aac955a121b749844bacc56aafa2634fff627a1e5d79731ccacfd1ec8"),
    CONFIG_PATHS: (42, 1_256, "20f5cac39a8a930ad08517c629da0509f7b52bf65cc0028bc6055aaba393f409"),
}
OPENING_LINES = 10_695
OPENING_BYTES = 402_860
GROSS_DELETED_LINES = 4_221
REPLACEMENT_LINES = 291
ACCEPTED_CANDIDATE_CLOSING_LINES = 6_765
ACCEPTED_CANDIDATE_CLOSING_BYTES = 395_886
ACCEPTED_CANDIDATE_NET_REDUCTION = 3_930
POSTIMAGE_ADDITIONAL_NET_REDUCTION = 31
POSTIMAGE_REMOVED_BYTES = 31
CLOSING_LINES = 6_734
CLOSING_BYTES = 395_855
NET_REDUCTION = 3_961

ASSET_BYTES = 53_078
ASSET_LINES = 89
ASSET_SHA256 = "4e374621be5852ff5fa25bba2f8ac76e5cf9247e0630d80402d19261038032a0"
LOGICAL_CASES = 74
REGISTRY_CASES = 68
EXTERNAL_CASES = 6
ASSERTIONS = 340
BODY_BYTES = 148_544
BODY_LINES = 4_033
AGGREGATES = {
    "inventory": "3feb628de3f8e5ae486f571c373e09b0754e165612414a497d22af2b19f95477",
    "names": "b0c98a9036a541f9ea65c15c32071ce18c067514d5dedd6a85df8d79aee2fc55",
    "attrs": "3a981401875640689d8a595d9e07da409fbd492dc86f597545649bf8af05a93e",
    "signatures": "92d930148e8304e55d0fd23eff13038320779c6083db72bc68847d4b6e4fcc1a",
    "bodies": "33dd170ace09148486479f20d377b380bc2d64acbef4c7624ec4a4425677d0ea",
    "assertions": "9df0ddd485ad203271c8e740c0d2d7424fd9f8fa47ec59a65dab37f4c5f4cb6d",
    "external": "2121af7f0b809294d2cd7d539216942a4df39a40f3c8c6fb1617888bc4b351a2",
}
MODE_COUNTS = Counter({"sync": 48, "async": 11, "async_result": 10, "sync_result": 5})
ASSERTION_CALLEES = Counter({
    "assert_eq": 172, "assert": 65, "expect": 35, "panic": 28, "ensure": 25,
    "unwrap_or_else": 8, "assert_ne": 4, "bail": 2, "unwrap": 1,
})
FIELDS = (
    "target_id", "opening_name", "full_name", "source_path", "path_ordinal",
    "mode", "disposition", "opening_line", "attrs_json", "attr_sha256",
    "signature", "signature_sha256", "body_bytes", "body_lines",
    "body_raw_sha256", "body_token_sha256", "assertion_sha256",
    "assertion_count", "assertion_callees_json",
)
OPENING_MANIFEST_SHA256 = "ceca1c313f3f9e4d4755120cdfd5d99f12eabe5e56066e010a96315b6290c5cd"
RESIDUAL_TOKENS = 32_741
RESIDUAL_TOKEN_SHA256 = "58f88282375e94fcf9a58f4935bdf9e9205a8f3e425772252a544c649deffd1e"
SEMANTIC_BODY_INVENTORY_SHA256 = (
    "695d8d22098ac1c302729d562470475f65ac61afb53977b9509d26cfbedca27c"
)

EXTERNAL_WRAPPERS = {
    "permissioned_localnet_produces_blocks_within_bound",
    "permissioned_idle_chain_advances_only_for_external_or_internal_work",
    "sumeragi_status_json_endpoint_decodes_to_wire_end_to_end",
    "permissioned_localnet_soak_thousands",
    "permissioned_localnet_throughput_10k_tps",
    "npos_localnet_throughput_10k_tps",
}
ACCEPTED_CANDIDATE_EXPECTED_SELECTOR_HITS = {
    "permissioned_localnet_produces_blocks_within_bound": {str(IDLE)},
    "permissioned_idle_chain_advances_only_for_external_or_internal_work": {str(IDLE)},
    "sumeragi_status_json_endpoint_decodes_to_wire_end_to_end": {
        "ci/check_nexus_cross_lane_proofs.sh",
        "ci/nexus_pr_qualification.json",
        "pytests/scripts/nexus_pr_helpers_test.py",
        "scripts/run_authenticated_nexus_pr.py",
    },
    "permissioned_localnet_soak_thousands": {"specs/sumeragi.md"},
    "permissioned_localnet_throughput_10k_tps": {
        "scripts/run_localnet_throughput.sh",
        "specs/sumeragi_localnet_throughput.md",
    },
    "npos_localnet_throughput_10k_tps": {"specs/sumeragi_localnet_throughput.md"},
}
EXPECTED_SELECTOR_HITS = {
    name: set(paths)
    for name, paths in ACCEPTED_CANDIDATE_EXPECTED_SELECTOR_HITS.items()
}
POSTIMAGE_SELECTOR_ADDITIONS = {
    "npos_localnet_throughput_10k_tps": {
        "specs/agents/env_var_inventory.json",
        "specs/agents/env_var_inventory.md",
    },
    "permissioned_localnet_reaches_100_blocks": {
        "specs/agents/env_var_inventory.json",
        "specs/agents/env_var_inventory.md",
    },
    "permissioned_localnet_soak_thousands": {
        "specs/agents/env_var_inventory.json",
        "specs/agents/env_var_inventory.md",
    },
    "permissioned_localnet_throughput_10k_tps": {
        "specs/agents/env_var_inventory.json",
        "specs/agents/env_var_inventory.md",
    },
    "sumeragi_status_json_endpoint_decodes_to_wire_end_to_end": {
        "scripts/authenticated_nexus_handoff.py"
    },
}
for _name, _paths in POSTIMAGE_SELECTOR_ADDITIONS.items():
    EXPECTED_SELECTOR_HITS.setdefault(_name, set()).update(_paths)
SELECTOR_INPUTS = {
    Path(path)
    for paths in EXPECTED_SELECTOR_HITS.values()
    for path in paths
    if path not in {str(IDLE), str(CONFIG_PATHS)}
}
OPERATIONAL_ROOTS = (".github", "ci", "scripts", "formal", "specs", "pytests")

CRITICAL_COUNTS = {
    "with_peers(4)": 5,
    "with_peers(7)": 2,
    "with_peers(REALISTIC_30TPS_PEERS)": 1,
    "with_permissioned_consensus": 6,
    "with_npos_consensus": 3,
    "DaProofPolicyBundle": 2,
    "rbc": 67,
    "commit_quorum": 9,
    "NetworkBuilder": 11,
    "NetworkId": 0,
    "network_id": 0,
}
EXPECTED_EDGES = Counter({
    '#[path = "sumeragi_localnet_smoke/idle_chain.rs"]': 1,
    'include!("sumeragi_localnet_smoke/config_paths.rs")': 1,
})
EDGE_RE = re.compile(r'include!\s*\(\s*"[^"]+"\s*\)|#\[path\s*=\s*"[^"]+"\]')
INVENTORY_INCLUDE = (
    'include_str!("sumeragi_localnet_smoke/'
    'sumeragi_localnet_logical_case_inventory.v1.tsv")'
)

INTERNAL_CALL = re.compile(
    r'sumeragi_localnet_logical_case!\((?P<attrs>.*?)\s+'
    r'(?P<mode>async_result|sync_result|async|sync)\s+'
    r'(?P<id>sumeragi_localnet_case_\d{4}),\s*'
    r'"(?P<name>[A-Za-z_][A-Za-z0-9_]*)",\s*'
    r'"(?P<path>integration_tests/tests/sumeragi_localnet_smoke\.rs)",\s*'
    r'"(?P<attr>[0-9a-f]{64})",\s*"(?P<signature>[0-9a-f]{64})",\s*'
    r'"(?P<body>[0-9a-f]{64})",\s*"(?P<assertion>[0-9a-f]{64})",\s*'
    r'(?P<count>\d+)\s*=>',
    re.DOTALL,
)
EXTERNAL_CALL = re.compile(
    r'sumeragi_localnet_external_case_body!\(\s*'
    r'"(?P<name>[A-Za-z_][A-Za-z0-9_]*)",\s*'
    r'"(?P<path>integration_tests/tests/sumeragi_localnet_smoke\.rs)",\s*'
    r'"(?P<attr>[0-9a-f]{64})",\s*"(?P<signature>[0-9a-f]{64})",\s*'
    r'"(?P<body>[0-9a-f]{64})",\s*"(?P<assertion>[0-9a-f]{64})",\s*'
    r'(?P<count>\d+)\s*=>',
    re.DOTALL,
)
SIGNATURE_TEMPLATE = (
    r"(?m)^[ \t]*(?P<signature>(?:pub(?:\([^)]*\))?[ \t]+)?"
    r"(?:async[ \t]+)?fn[ \t]+{name}[ \t]*\([^\n{{;]*\)[^{{;]*?)\s*\{{"
)


def _sha256(payload: bytes) -> str:
    return hashlib.sha256(payload).hexdigest()


def _json_sha(value: object) -> str:
    return _sha256(json.dumps(value, separators=(",", ":")).encode())


def _read_regular(root: Path, relative: Path) -> tuple[bytes, str]:
    path = root / relative
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"missing or non-regular input: {relative}")
    payload = path.read_bytes()
    try:
        return payload, payload.decode("utf-8")
    except UnicodeDecodeError as error:
        raise ValueError(f"non-UTF-8 input: {relative}") from error


def _asset(text: str) -> tuple[dict[str, str], list[dict[str, str]]]:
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
        raise ValueError(f"unexpected Sumeragi localnet inventory schema: {reader.fieldnames!r}")
    return headers, list(reader)


def _selector_hits(root: Path, names: set[str]) -> dict[str, set[str]]:
    excluded = {
        (root / ASSET).resolve(),
        (root / "scripts/check_sumeragi_localnet_logical_registry.py").resolve(),
        (root / "scripts/tests/check_sumeragi_localnet_logical_registry_test.py").resolve(),
    }
    hits: dict[str, set[str]] = {}
    candidates: list[Path] = [root / IDLE, root / CONFIG_PATHS]
    for base_name in OPERATIONAL_ROOTS:
        base = root / base_name
        if base.exists():
            candidates.extend(path for path in base.rglob("*") if path.is_file())
    for path in candidates:
        if not path.is_file() or path.resolve() in excluded:
            continue
        if any(part in {".git", "target", "vendor", "node_modules", "__pycache__"} for part in path.parts):
            continue
        try:
            words = set(re.findall(r"\b[A-Za-z_][A-Za-z0-9_]*\b", path.read_text()))
        except (OSError, UnicodeDecodeError):
            continue
        relative = str(path.relative_to(root))
        for name in words & names:
            hits.setdefault(name, set()).add(relative)
    return hits


def _literal_signature(text: str, name: str) -> tuple[str, list[str]]:
    pattern = re.compile(SIGNATURE_TEMPLATE.format(name=re.escape(name)))
    matches = list(pattern.finditer(text))
    if len(matches) != 1:
        raise ValueError(f"external wrapper {name!r} occurs {len(matches)} times, expected 1")
    match = matches[0]
    signature = " ".join(match.group("signature").split())
    lines = text.splitlines()
    cursor = text.count("\n", 0, match.start()) - 1
    while cursor >= 0 and not lines[cursor].strip():
        cursor -= 1
    attrs: list[str] = []
    while cursor >= 0 and lines[cursor].strip().startswith("#["):
        attrs.append(lines[cursor].strip()); cursor -= 1
    attrs.reverse()
    return signature, attrs


def check(root: Path) -> list[str]:
    """Return deterministic Sumeragi localnet registry violations."""

    root = root.resolve()
    errors: list[str] = []
    texts: dict[Path, str] = {}
    payloads: dict[Path, bytes] = {}
    opening_manifest = [
        [str(path), lines, size, digest]
        for path, (lines, size, digest) in OPENING_SOURCES.items()
    ]
    if _json_sha(opening_manifest) != OPENING_MANIFEST_SHA256:
        errors.append("opening source manifest evidence drifted")
    if sum(item[0] for item in OPENING_SOURCES.values()) != OPENING_LINES:
        errors.append("opening line evidence drifted")
    if sum(item[1] for item in OPENING_SOURCES.values()) != OPENING_BYTES:
        errors.append("opening byte evidence drifted")
    if (
        OPENING_LINES - GROSS_DELETED_LINES + REPLACEMENT_LINES
        != ACCEPTED_CANDIDATE_CLOSING_LINES
    ):
        errors.append("accepted candidate gross/replacement/closing accounting drifted")
    if (
        GROSS_DELETED_LINES - REPLACEMENT_LINES
        != ACCEPTED_CANDIDATE_NET_REDUCTION
    ):
        errors.append("accepted candidate net line accounting drifted")
    if (
        ACCEPTED_CANDIDATE_CLOSING_LINES - CLOSING_LINES
        != POSTIMAGE_ADDITIONAL_NET_REDUCTION
    ):
        errors.append("candidate/postimage/current line accounting drifted")
    if ACCEPTED_CANDIDATE_CLOSING_BYTES - CLOSING_BYTES != POSTIMAGE_REMOVED_BYTES:
        errors.append("candidate/postimage/current byte accounting drifted")
    if OPENING_LINES - CLOSING_LINES != NET_REDUCTION:
        errors.append("opening/current net line accounting drifted")
    if (
        sum(item[0] for item in ACCEPTED_CANDIDATE_SOURCES.values())
        != ACCEPTED_CANDIDATE_CLOSING_LINES
    ):
        errors.append("accepted candidate source-line evidence drifted")
    if (
        sum(item[1] for item in ACCEPTED_CANDIDATE_SOURCES.values())
        != ACCEPTED_CANDIDATE_CLOSING_BYTES
    ):
        errors.append("accepted candidate source-byte evidence drifted")

    for relative, (expected_lines, expected_bytes, expected_sha) in SOURCES.items():
        try:
            payload, text = _read_regular(root, relative)
        except ValueError as error:
            errors.append(str(error)); continue
        payloads[relative] = payload
        texts[relative] = text
        if payload.count(b"\n") != expected_lines:
            errors.append(f"{relative}: line count drifted")
        if len(payload) != expected_bytes:
            errors.append(f"{relative}: byte count drifted")
        if _sha256(payload) != expected_sha:
            errors.append(f"{relative}: SHA-256 mismatch")
    if sum(item[0] for item in SOURCES.values()) != CLOSING_LINES:
        errors.append("closing line evidence drifted")
    if sum(item[1] for item in SOURCES.values()) != CLOSING_BYTES:
        errors.append("closing byte evidence drifted")

    if len(texts) == len(SOURCES):
        closure = "\n".join(texts[path] for path in SOURCES)
        edges = Counter(match.group(0) for match in EDGE_RE.finditer(closure))
        if edges != EXPECTED_EDGES:
            errors.append(f"recursive closure edges drifted: {dict(edges)!r}")
        for marker, expected in CRITICAL_COUNTS.items():
            actual = closure.count(marker)
            if actual != expected:
                errors.append(
                    f"critical DA/RBC/network marker {marker!r} occurs {actual}, expected {expected}"
                )
        main = texts[MAIN]
        if main.count(INVENTORY_INCLUDE) != 1:
            errors.append("logical inventory must have exactly one source consumer")
        if main.count("macro_rules! sumeragi_localnet_case_binding") != 1:
            errors.append("case-binding macro cardinality drifted")
        if main.count("macro_rules! sumeragi_localnet_logical_case") != 1:
            errors.append("logical-case macro cardinality drifted")
        if main.count("macro_rules! sumeragi_localnet_external_case_body") != 1:
            errors.append("external-body macro cardinality drifted")

    try:
        asset_payload, asset_text = _read_regular(root, ASSET)
    except ValueError as error:
        errors.append(str(error)); return errors
    if len(asset_payload) != ASSET_BYTES:
        errors.append(f"{ASSET}: byte count drifted")
    if len(asset_payload.splitlines()) != ASSET_LINES:
        errors.append(f"{ASSET}: line count drifted")
    if _sha256(asset_payload) != ASSET_SHA256:
        errors.append(f"{ASSET}: SHA-256 mismatch")
    try:
        headers, rows = _asset(asset_text)
    except ValueError as error:
        errors.append(str(error)); return errors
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
        errors.append("registry/external partition drifted")
    if any(row["disposition"] not in {"registry", "external_wrapper"} for row in rows):
        errors.append("unsupported logical-case disposition")
    expected_ids = [f"sumeragi_localnet_case_{index:04d}" for index in range(1, REGISTRY_CASES + 1)]
    if [row["target_id"] for row in registry] != expected_ids:
        errors.append("stable internal IDs drifted")
    if {row["opening_name"] for row in external} != EXTERNAL_WRAPPERS:
        errors.append("external wrapper inventory drifted")
    if any(row["target_id"] != row["opening_name"] for row in external):
        errors.append("external wrappers no longer retain literal names")
    if [row["path_ordinal"] for row in rows] != [str(index) for index in range(1, LOGICAL_CASES + 1)]:
        errors.append("logical opening order drifted")
    if len({row["opening_name"] for row in rows}) != LOGICAL_CASES:
        errors.append("logical opening names are not unique")
    if any(row["source_path"] != str(MAIN) for row in rows):
        errors.append("a logical row escapes the governed main source")
    if Counter(row["mode"] for row in rows) != MODE_COUNTS:
        errors.append("logical signature-mode inventory drifted")

    assertion_callees: Counter[str] = Counter()
    sha_fields = (
        "attr_sha256", "signature_sha256", "body_raw_sha256",
        "body_token_sha256", "assertion_sha256",
    )
    numeric_fields = (
        "path_ordinal", "opening_line", "body_bytes", "body_lines", "assertion_count",
    )
    for row in rows:
        try:
            numbers = {field: int(row[field]) for field in numeric_fields}
        except ValueError:
            errors.append(f"{row['opening_name']}: invalid numeric evidence"); continue
        if any(value < 0 for value in numbers.values()):
            errors.append(f"{row['opening_name']}: negative numeric evidence")
        if any(not re.fullmatch(r"[0-9a-f]{64}", row[field]) for field in sha_fields):
            errors.append(f"{row['opening_name']}: invalid SHA-256 evidence")
        try:
            attrs = json.loads(row["attrs_json"])
            callees = json.loads(row["assertion_callees_json"])
        except json.JSONDecodeError:
            errors.append(f"{row['opening_name']}: malformed JSON evidence"); continue
        if not isinstance(attrs, list) or not all(isinstance(attr, str) for attr in attrs):
            errors.append(f"{row['opening_name']}: attribute evidence is not a string list")
        elif _json_sha(attrs) != row["attr_sha256"]:
            errors.append(f"{row['opening_name']}: attribute digest drifted")
        if _sha256(row["signature"].encode()) != row["signature_sha256"]:
            errors.append(f"{row['opening_name']}: signature digest drifted")
        if not isinstance(callees, dict) or not all(
            isinstance(key, str) and isinstance(value, int) and value >= 0
            for key, value in callees.items()
        ):
            errors.append(f"{row['opening_name']}: malformed assertion callee inventory")
        elif sum(callees.values()) != numbers["assertion_count"]:
            errors.append(f"{row['opening_name']}: assertion count drifted")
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
        "signatures": _json_sha([[row["mode"], row["signature"], row["signature_sha256"]] for row in rows]),
        "bodies": _json_sha([[row["body_bytes"], row["body_lines"], row["body_raw_sha256"], row["body_token_sha256"]] for row in rows]),
        "assertions": _json_sha([[row["assertion_sha256"], row["assertion_count"], row["assertion_callees_json"]] for row in rows]),
        "external": _json_sha(sorted(EXTERNAL_WRAPPERS)),
    }
    if derived != AGGREGATES:
        errors.append("logical inventory aggregate hashes drifted")
    semantic_body_inventory = _sha256(
        b"\0".join(bytes.fromhex(row["body_token_sha256"]) for row in rows)
    )
    if semantic_body_inventory != SEMANTIC_BODY_INVENTORY_SHA256:
        errors.append("semantic body inventory evidence drifted")

    main_text = texts.get(MAIN, "")
    internal_matches = list(INTERNAL_CALL.finditer(main_text))
    external_matches = list(EXTERNAL_CALL.finditer(main_text))
    if len(internal_matches) != REGISTRY_CASES:
        errors.append(f"found {len(internal_matches)} typed internal cases, expected {REGISTRY_CASES}")
    if len(external_matches) != EXTERNAL_CASES:
        errors.append(f"found {len(external_matches)} typed external bodies, expected {EXTERNAL_CASES}")
    observed_internal = {
        match["id"]: (
            match["name"], match["path"], match["mode"], match["attr"],
            match["signature"], match["body"], match["assertion"], int(match["count"]),
        )
        for match in internal_matches
    }
    expected_internal = {
        row["target_id"]: (
            row["opening_name"], row["source_path"], row["mode"], row["attr_sha256"],
            row["signature_sha256"], row["body_token_sha256"], row["assertion_sha256"],
            int(row["assertion_count"]),
        )
        for row in registry
    }
    if observed_internal != expected_internal:
        errors.append("typed internal source invocations do not match inventory")
    observed_external = {
        match["name"]: (
            match["path"], match["attr"], match["signature"], match["body"],
            match["assertion"], int(match["count"]),
        )
        for match in external_matches
    }
    expected_external = {
        row["opening_name"]: (
            row["source_path"], row["attr_sha256"], row["signature_sha256"],
            row["body_token_sha256"], row["assertion_sha256"], int(row["assertion_count"]),
        )
        for row in external
    }
    if observed_external != expected_external:
        errors.append("typed external source bodies do not match inventory")

    for row in external:
        try:
            signature, attrs = _literal_signature(main_text, row["opening_name"])
        except ValueError as error:
            errors.append(str(error)); continue
        if signature != row["signature"]:
            errors.append(f"external wrapper {row['opening_name']!r} signature drifted")
        if attrs != json.loads(row["attrs_json"]):
            errors.append(f"external wrapper {row['opening_name']!r} attributes drifted")
    for row in registry:
        name = row["opening_name"]
        if re.search(rf"(?m)^[ \t]*(?:pub\s+)?(?:async\s+)?fn\s+{re.escape(name)}\s*\(", main_text):
            errors.append(f"internal opening name {name!r} remains a literal function")

    all_names = {row["opening_name"] for row in rows}
    selector_hits = _selector_hits(root, all_names)
    if selector_hits != EXPECTED_SELECTOR_HITS:
        errors.append(
            "operational/source selectors drifted: "
            + json.dumps({key: sorted(value) for key, value in sorted(selector_hits.items())})
        )
    selector_additions = {
        name: EXPECTED_SELECTOR_HITS[name]
        - ACCEPTED_CANDIDATE_EXPECTED_SELECTOR_HITS.get(name, set())
        for name in POSTIMAGE_SELECTOR_ADDITIONS
    }
    if selector_additions != POSTIMAGE_SELECTOR_ADDITIONS:
        errors.append("candidate/postimage operational-selector provenance drifted")
    for digest in (*AGGREGATES.values(), ASSET_SHA256):
        if main_text.count(digest) != 1:
            errors.append(f"source binding for digest {digest} drifted")
    return errors


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT)
    errors = check(parser.parse_args().root)
    if errors:
        print("Sumeragi localnet logical-registry violations:", file=sys.stderr)
        for error in errors:
            print(f"  - {error}", file=sys.stderr)
        return 1
    print(
        "Sumeragi localnet logical registry passed: "
        f"{LOGICAL_CASES} cases, {REGISTRY_CASES} stable IDs, "
        f"{ASSERTIONS} assertion/outcome sites, {NET_REDUCTION} Rust lines removed"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
