#!/usr/bin/env python3
"""Authenticate the source-bound ``iroha_core::block`` logical-test closure.

The guard is deliberately stdlib-only.  The opening tree was captured before
the compact test-only wrappers were introduced.  A syntax-tree audit proved
exact expanded-token parity for that candidate and exact raw-byte parity for
all 239 production functions.  This guard preserves that accepted evidence and
separately authenticates the reconciled postimage: eight changed test bodies,
one added test, the current bound sources, and the five operational selectors.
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
MAIN = Path("crates/iroha_core/src/block.rs")
ASSET = Path("crates/iroha_core/src/block/logical_case_inventory.v1.tsv")
POSTIMAGE_SOURCE = Path("crates/iroha_core/src/block/autonomous_anchor_network_test.rs")

# Live opening evidence preserved by the tranche audit.  The source-manifest
# digest is also authenticated by the first inventory row.
OPENING_SOURCES = {
    MAIN: (33_144, 1_465_732, "0d1a6b48d4ea24e133834aaa329ec82fa3b57305167ea912587adba868963233"),
    Path("crates/iroha_core/src/block/bootstrap_and_genesis_tests.rs"): (
        471, 19_268, "7a1e79da58f3bf39224cfff04501f8ed626cdfa8afd62e4d08c2df5f14276e66",
    ),
    Path("crates/iroha_core/src/block/commit_signature_tail_tests.rs"): (
        132, 5_311, "58d7d81ccea86cde36dd8444c9ce72124786937bd0a7f2efd84ea8e5b0d5a23b",
    ),
    Path("crates/iroha_core/src/block/commit_signature_tally_tests.rs"): (
        217, 9_282, "4ead9d5bca2a398f3855b7fd3edc0c59030088ef8b65061f5f889fd73a39e18b",
    ),
    Path("crates/iroha_core/src/block/fee_admission_tests.rs"): (
        1_982, 80_939, "87f0af3bad4ace272ae034e734c0854f8063dd80b40e4892acc6a3f8f1b635b0",
    ),
    Path("crates/iroha_core/src/block/native_amx_and_dag_tests.rs"): (
        711, 27_240, "bb132e5e2fe1e4636e4d8954d7ce3d1007ef28c9ba0f469f78eb2c614e796cf6",
    ),
    Path("crates/iroha_core/src/block/scheduler_variant_tests.rs"): (
        159, 5_636, "b6a943ba4511b0d12d9be1b733eb9edd148907994cfee1203bcbdf15d1948fe0",
    ),
}

ACCEPTED_CANDIDATE_SOURCES = {
    MAIN: (25_444, 1_374_379, "336a9194c69eafb7b0797aa803c48f9d1c39cfe43a5e49e36149b7fad1bb0662"),
    Path("crates/iroha_core/src/block/bootstrap_and_genesis_tests.rs"): (
        197, 17_110, "908b094608dff4c6f15563340d33c60cc42852d113a549f8d18956cbe9add20d",
    ),
    Path("crates/iroha_core/src/block/commit_signature_tail_tests.rs"): (
        98, 5_310, "8558eba22dbf7059c3918775c39417f437f643bac16d0da4a263c864fa12970f",
    ),
    Path("crates/iroha_core/src/block/commit_signature_tally_tests.rs"): (
        147, 9_323, "ab368e55957706f0b69b55cbc0c516769d49eb349cdbb8ac90b73c570b907d1a",
    ),
    Path("crates/iroha_core/src/block/fee_admission_tests.rs"): (
        912, 76_965, "a3401be564096ef14031908ef822921dfa7299359886432c3cc25f0b5d67219a",
    ),
    Path("crates/iroha_core/src/block/native_amx_and_dag_tests.rs"): (
        353, 25_381, "5f95df095b298ecde99c7ba5706bd87eaff150cc938ddd6a3ae21592589cdccb",
    ),
    Path("crates/iroha_core/src/block/scheduler_variant_tests.rs"): (
        134, 5_489, "8d2aabb09a56c0126a2e4259e16e7566d51df659b8c941363a2e82888146b946",
    ),
}

# The accepted candidate remains explicit above.  These are the exact current
# postimage bytes after the NetworkId reconciliation and the new network-lineage
# regression test were applied.
SOURCES = {
    **ACCEPTED_CANDIDATE_SOURCES,
    MAIN: (25_445, 1_374_015, "1fffaac8019a75135c845dc2441e5fa3784a9164a04197edec0917d7994080ac"),
    POSTIMAGE_SOURCE: (
        23, 952, "2aa7cfe9ebf4b7f206d13db2785092024d1aed245ff0df1dd0c6b12227cdde17",
    ),
}

OPENING_LINES = 36_816
OPENING_BYTES = 1_613_408
GROSS_DELETED_LINES = 11_352
REPLACEMENT_LINES = 1_821
ACCEPTED_CANDIDATE_CLOSING_LINES = 27_285
ACCEPTED_CANDIDATE_CLOSING_BYTES = 1_513_957
ACCEPTED_CANDIDATE_NET_REDUCTION = 9_531
POSTIMAGE_ADDED_LINES = 24
POSTIMAGE_ADDED_BYTES = 588
CLOSING_LINES = 27_309
CLOSING_BYTES = 1_514_545
NET_REDUCTION = 9_507

# The pre-binding candidate had exact expanded-token parity with the opening.
# The three-line include_str! binding is intentionally additional test-only
# metadata and is pinned independently below.
PARITY_EVIDENCE = {
    MAIN: (1_425, 201_640, "47bcf20e2d145afbb50ae10e244a3c389d4978d977bc2002d6b1b51560b9903a"),
    Path("crates/iroha_core/src/block/bootstrap_and_genesis_tests.rs"): (
        51, 3_148, "6c7be7138a4cbebca9ea289931bb54a6501791326925a0cc6ee39e86099e9dc0",
    ),
    Path("crates/iroha_core/src/block/commit_signature_tail_tests.rs"): (
        10, 1_049, "644bb955df3e7fe61378657411288780ad38de33a1711dd1496c4799f6592422",
    ),
    Path("crates/iroha_core/src/block/commit_signature_tally_tests.rs"): (
        21, 1_957, "d40b52e881fb4e89617b7161fed8ac7285d63313441da99d82b4348a0c570d08",
    ),
    Path("crates/iroha_core/src/block/fee_admission_tests.rs"): (
        218, 15_474, "e9d07bc2922a1520704b5f4d48db8663999ef7f37a46bf85adc29e15c5c2fde5",
    ),
    Path("crates/iroha_core/src/block/native_amx_and_dag_tests.rs"): (
        62, 5_068, "7ac5438e75b160d42e419a2716e9b51d9b5544dd2718e9d32586825fdecc17ab",
    ),
    Path("crates/iroha_core/src/block/scheduler_variant_tests.rs"): (
        7, 1_315, "9b0d7bcdfe7d59e4ac897e7890041d96027531167c5efb504c9fe0c033abb8ed",
    ),
}
ACCEPTED_CANDIDATE_SEMANTIC_WRAPPER_REPLAYS = 1_794
SEMANTIC_WRAPPER_REPLAYS = 1_793
ACCEPTED_CANDIDATE_CASE_WRAPPER_REPLAYS = 1_572
CASE_WRAPPER_REPLAYS = 1_571
SUPPORT_WRAPPER_REPLAYS = 222

# A syntax-tree comparison over the accepted opening and the pre-binding
# candidate produced the same ordered manifest of raw production functions.
PRODUCTION_FUNCTIONS = 239
PRODUCTION_FUNCTION_BYTES = 650_412
PRODUCTION_FUNCTION_MANIFEST_SHA256 = (
    "033ae762ad394a1b454f3836620ad03556e4d8c5ec4f2c9be0ba6bd4af02a50b"
)
PRODUCTION_PREFIX_BYTES = 5_435
PRODUCTION_PREFIX_SHA256 = "d454a91c810b606cc5b86214ce701a79e19d78596cdf24fbebbcb2041984125d"

MACRO_ROWS = {
    MAIN: {
        "check:bool": 184,
        "check:eq": 99,
        "check:ne": 3,
        "expr:value": 738,
        "result:err": 66,
        "result:ok": 329,
        "result:unwrap_err": 5,
    },
    Path("crates/iroha_core/src/block/bootstrap_and_genesis_tests.rs"): {
        "check:bool": 11, "check:eq": 3, "expr:value": 25,
        "result:ok": 11, "result:unwrap_err": 1,
    },
    Path("crates/iroha_core/src/block/commit_signature_tail_tests.rs"): {
        "check:bool": 3, "expr:value": 7,
    },
    Path("crates/iroha_core/src/block/commit_signature_tally_tests.rs"): {
        "check:bool": 4, "expr:value": 17,
    },
    Path("crates/iroha_core/src/block/fee_admission_tests.rs"): {
        "check:bool": 10, "check:eq": 49, "expr:value": 123,
        "result:err": 2, "result:ok": 34,
    },
    Path("crates/iroha_core/src/block/native_amx_and_dag_tests.rs"): {
        "check:bool": 12, "check:eq": 3, "expr:value": 34,
        "result:err": 2, "result:ok": 10, "result:unwrap": 1,
    },
    Path("crates/iroha_core/src/block/scheduler_variant_tests.rs"): {
        "expr:value": 3, "result:ok": 4,
    },
    POSTIMAGE_SOURCE: {},
}
INVOCATION_RE = re.compile(
    rb"block_test_(check|result|expr)!\(\s*"
    rb"(bool|eq|ne|ok|err|unwrap|unwrap_err|value)\s*=>"
)
POSTIMAGE_OUTCOME_RE = re.compile(
    rb"\b(assert|assert_eq|assert_ne|expect|expect_err|panic|unwrap|"
    rb"unwrap_err|unwrap_or_else)\s*(?:!|\()"
)

EXPECTED_EDGES = Counter({
    'include!("block/autonomous_anchor_network_test.rs")': 1,
    'include!("block/scheduler_variant_tests.rs")': 1,
    'include!("block/native_amx_and_dag_tests.rs")': 1,
    'include!("block/fee_admission_tests.rs")': 1,
    'include!("block/bootstrap_and_genesis_tests.rs")': 1,
    '#[path = "block/commit_signature_tally_tests.rs"]': 1,
    'include!("commit_signature_tail_tests.rs")': 1,
})
EDGE_RE = re.compile(r'include!\s*\(\s*"[^"]+"\s*\)|#\[path\s*=\s*"[^"]+"\]')

ACCEPTED_CANDIDATE_EXTERNAL_WRAPPERS = {
    "autonomous_anchor_admission_uses_lane_slot_author_not_global_leader":
        "e05132a6d811babdda5c560417694f076a0057007a78d78e0ff40440f535e4a5",
    "autonomous_merge_carrier_content_gate_accepts_only_exact_empty_carrier":
        "1bde73a61b1deb0f5d30bd41730c8c239c80378879d464c9dd868d3688090d3f",
    "merge_capable_validation_paths_source_bind_post_effect_authorization":
        "68aa38751ab0dabdb7d97b2e40c66494b633568ca9673b07e2656eafdf69dd63",
    "historical_native_amx_source_bundle_authenticates_every_evidence_layer":
        "e7a3a0e96536f52d4cf071c1aae5a254c869f1dda70a53b540b2f3ea10306c98",
    "historical_native_amx_validation_uses_frozen_merge_routes_across_participant_drift":
        "369d490c709b32fa15bbf0d3ca53ebb182a38ee45b92cc7fc27f628bc6418844",
}
POSTIMAGE_EXTERNAL_WRAPPER_OVERRIDES = {
    "historical_native_amx_validation_uses_frozen_merge_routes_across_participant_drift": (
        "369d490c709b32fa15bbf0d3ca53ebb182a38ee45b92cc7fc27f628bc6418844",
        "40cdf60295f45f79df0aa5318336978dd92f11b8a08b4c9a8e017c120fa11c74",
    ),
}
EXTERNAL_WRAPPERS = {
    **ACCEPTED_CANDIDATE_EXTERNAL_WRAPPERS,
    **{
        name: current
        for name, (_, current) in POSTIMAGE_EXTERNAL_WRAPPER_OVERRIDES.items()
    },
}

# Raw function-item hashes make each reconciled test-body change explicit.  The
# first digest is the accepted candidate; the second is the current postimage.
POSTIMAGE_FUNCTION_OVERRIDES = {
    "rejected_block_emits_rejection_event": (
        "e39607ee5cb4509883a145402ba8462d5b83cb5b2d019f7667c807cb560c5110",
        "7226fc0d54818e6f5185393899a8bdbb4cd7379d026ea4cf07948024d3ea1761",
    ),
    "native_amx_receipt_validation_accepts_signed_participant_qcs": (
        "4a43f63f8c5cbc46ed4f19c4f28fa92d38aad6a030695c43481b35a4bf48678a",
        "099c130f994ae4df1cfcec8371cde6569e3d9f22097994eaa0d40486dee77d5f",
    ),
    "historical_native_amx_validation_checks_later_forged_leg_after_stale_predecessor": (
        "5d090983949f9c8f4f7d5ae90b717f5bf9e1416069571750afd559e8c69ddd41",
        "c5d4317fcf2708c22ba36c82d804f9f9045cb1289e0cafa4de07821bd86b1867",
    ),
    "historical_native_amx_validation_uses_frozen_merge_routes_across_participant_drift": (
        "369d490c709b32fa15bbf0d3ca53ebb182a38ee45b92cc7fc27f628bc6418844",
        "40cdf60295f45f79df0aa5318336978dd92f11b8a08b4c9a8e017c120fa11c74",
    ),
    "native_amx_receipt_retains_pop_evidence_after_key_retirement": (
        "c77c3ef2ce91ade0b9329a84ead2eb76b3306c6b3ba5a9f70e30caadd7be7f9f",
        "8a7a3f797c31562ec63c6a06bc541d85f85fb9e4d61ab01f55d0a09683175fac",
    ),
    "native_amx_receipt_validation_accepts_quorum_signed_four_member_qcs": (
        "8266917c3fe812a19e77f1edb60ce24bec2a8b51f8afcbcaf47bc9780ad0179d",
        "546170aed13468c7923ce559bb5ecfe4ccb8b7a92fd4523fdf9d4bbb6afef835",
    ),
    "native_amx_receipt_validation_rejects_malformed_qcs": (
        "534845ea27f93abe03d050a445e3f449e2bd8be979d0e4fb15d93e0b4c929dd6",
        "19c70ac040a923a4ef25e699652dbed6b19a62ad9e735e6d6b71e19c6852c95c",
    ),
    "native_amx_receipt_validation_rejects_participant_set_drift": (
        "eea601d59e06b9595fd8624127ae006e68fb8de0158ac7914a689b00c13b147e",
        "8f88d1a12fd5cfdfe13716619b0932a99c2fc5c864f958bc90066ae0e1303f9f",
    ),
}

POSTIMAGE_CASES = {
    "autonomous_anchor_admission_rejects_same_label_different_network": {
        "stable_id": "iroha-core-block-postimage-0001",
        "source": POSTIMAGE_SOURCE,
        "line": 2,
        "attrs": ["#[test]"],
        "signature": (
            "fn autonomous_anchor_admission_rejects_same_label_different_network()"
        ),
        "function_sha256": (
            "00bb57400247f8f141b4bf46107ff718274d8fca0d0fcafb19c296a5822c22f3"
        ),
        "outcomes": {
            "assert": 1,
            "assert_eq": 1,
            "assert_ne": 1,
            "expect_err": 1,
        },
    },
}
CURRENT_CASE_BINDING_SHA256 = (
    "eee2ca6d1b6d87a661ef4cef4a62907f65b09b39ac7f21e76212370f1cd6e29d"
)
SELECTOR_FILE = "scripts/run_sumeragi_v2_release_gates.sh"
OPERATIONAL_ROOTS = (".github", "ci", "scripts", "formal", "specs", "pytests")

ASSET_BYTES = 237_332
ASSET_LINES = 311
ASSET_SHA256 = "f6d831166b85a8368c0be7287ad9e78ff8136db42ecf6f4b586491963f66b185"
INVENTORY_INCLUDE = 'include_str!("block/logical_case_inventory.v1.tsv")'
HEADER_PREFIX = "iroha-core-block-logical-case-inventory-v1"
HEADER_FIELDS = (
    ("schema", "1"),
    ("accepted_opening_root_sha256", "0d1a6b48d4ea24e133834aaa329ec82fa3b57305167ea912587adba868963233"),
    ("accepted_opening_source_manifest_sha256", "dd0da5217943d4146519fafbfc4aed5b92dda4c597881d089b6fbc1f332b25ea"),
    ("accepted_opening_test_name_order_sha256", "3e4a46d96d88c1c0ee926bf891d9b6909548e2446753cce7dce5e550a35195e3"),
    ("accepted_opening_test_inventory_sha256", "eb069dc3e60bbdcfdbbd1d853b91d05043560ef816975029a527a34e2e4090bf"),
    ("logical_cases", "309"),
    ("final_candidate_root_sha256", "345bdfa66e574bcef2e9bb46b289d68b48bad9dead0213b0f1bf9c5fa824697f"),
    ("final_candidate_freeze_manifest_sha256", "2f88ab24a62b235060b9f1c5f9d2cbf294c7d9bcf9a9f09393208ce613ef3045"),
    ("final_candidate_source_manifest_sha256", "06c61c4961fe241f153d6aaae32aeb2ecd26148959d9c32d73f987708e6dcf85"),
    ("final_candidate_parity_sha256", "ec9a8a2132e1d53b3ac45bba7493bc6047cefef1f040d6375c43e58f9eb0ec5e"),
    ("final_candidate_test_name_order_sha256", "3e4a46d96d88c1c0ee926bf891d9b6909548e2446753cce7dce5e550a35195e3"),
    ("final_candidate_tests", "309"),
    ("semantic_wrapper_replays", "1794"),
)
COLUMNS = (
    "stable_id", "logical_order", "opening_full_name", "candidate_full_name",
    "mapping_class", "exposure", "opening_source", "opening_line",
    "candidate_source", "candidate_line", "attrs_json", "effective_cfg_json",
    "ignore_json", "should_panic_json", "opening_body_bytes", "opening_body_lines",
    "opening_body_raw_sha256", "opening_body_token_sha256",
    "opening_body_shape_sha256", "outcome_count", "outcome_callee_counts_json",
    "outcome_inventory_sha256", "candidate_wrapper_invocation_count",
    "candidate_raw_body_token_sha256", "candidate_semantic_body_token_sha256",
)
LOGICAL_CASES = 309
CURRENT_LOGICAL_CASES = 310
SOURCE_COUNTS = Counter({
    str(MAIN): 266,
    "crates/iroha_core/src/block/fee_admission_tests.rs": 14,
    "crates/iroha_core/src/block/native_amx_and_dag_tests.rs": 10,
    "crates/iroha_core/src/block/commit_signature_tally_tests.rs": 7,
    "crates/iroha_core/src/block/scheduler_variant_tests.rs": 5,
    "crates/iroha_core/src/block/bootstrap_and_genesis_tests.rs": 4,
    "crates/iroha_core/src/block/commit_signature_tail_tests.rs": 3,
})
EXPOSURES = Counter({
    "internal": 304,
    "release-selector": 3,
    "release-selector+self-source-contract": 1,
    "release-selector+derived-inventory-contract": 1,
})
ATTRIBUTES = Counter({
    '["#[test]"]': 287,
    '["#[cfg(feature = \\"bls\\")]","#[test]"]': 14,
    '["#[tokio::test]"]': 7,
    '["#[test]","#[allow(clippy::too_many_lines)]"]': 1,
})
EFFECTIVE_CFGS = Counter({
    '["#[cfg(test)]"]': 258,
    '["#[cfg(all(test, feature = \\"app_api\\"))]"]': 35,
    '["#[cfg(test)]","#[cfg(feature = \\"bls\\")]"]': 14,
    "[]": 2,
})
SIGNATURE_COUNTS = Counter({"sync": 301, "async": 7, "public_sync": 1})
SIGNATURE_AGGREGATE_SHA256 = "f6b48db842ac17814b856ce80064c86d0d5e6ad59b965c3e5c26c5fba13cade7"

ROW_AGGREGATES = {
    "identity": "205158ef64aae5d65c7793cff3480edb568bbb21557aed29d644175ebe2b195a",
    "attrs": "a0456488bdaa9bf35d8af9e8734b5c62eeaf0e1e5667ebb50e750e1847d2a326",
    "names": "d88a3899ddabbbbc9600aeffeac33236df34b5d2ebaaf136038f4f5a2b15aa85",
    "bodies": "440014b678e9f71858653741236a071af37d1d9d02aebbd28d11ad367d4c6cf2",
    "outcomes": "48ddf43486f789e3c5626438ca579aa12d011df3d1c505b34f66b36c58625556",
    "all": "d7835cd3e0558ef4cb781a522e339dddf5c7262565fdf3cb427b08ea6c585aaf",
}
OUTCOME_COUNTS = Counter({
    "expect": 500, "assert_eq": 333, "assert": 310, "expect_err": 73,
    "unwrap": 45, "unwrap_err": 44, "panic": 27, "assert_ne": 8,
    "unwrap_or_else": 3,
})
OUTCOMES = 1_343
OPENING_BODY_BYTES = 696_934
OPENING_BODY_LINES = 16_369

SIGNATURE_RE_TEMPLATE = (
    r"(?m)^[ \t]*(?P<sig>(?:pub(?:\([^)]*\))?[ \t]+)?"
    r"(?:async[ \t]+)?fn[ \t]+{name}[ \t]*\([^\n{{;]*\)[^{{;]*?)\s*\{{"
)


def _sha256(payload: bytes) -> str:
    return hashlib.sha256(payload).hexdigest()


def _json_sha(value: object) -> str:
    return _sha256(json.dumps(value, separators=(",", ":")).encode())


def _postimage_outcomes(payload: bytes) -> Counter[str]:
    """Return the assertion/outcome inventory for one exact postimage body."""

    return Counter(name.decode() for name in POSTIMAGE_OUTCOME_RE.findall(payload))


def _read_regular(root: Path, relative: Path) -> tuple[bytes, str]:
    path = root / relative
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"missing or non-regular input: {relative}")
    payload = path.read_bytes()
    try:
        return payload, payload.decode("utf-8")
    except UnicodeDecodeError as error:
        raise ValueError(f"non-UTF-8 input: {relative}") from error


def _extract_function(source: bytes, name: str) -> tuple[int, int]:
    """Locate one function item and balance its body through literals/comments."""

    pattern = rb"\bfn\s+" + re.escape(name.encode()) + rb"\s*\("
    matches = list(re.finditer(pattern, source))
    if len(matches) != 1:
        raise ValueError(f"external wrapper {name!r} occurs {len(matches)} times, expected 1")
    start = matches[0].start()
    brace = source.find(b"{", matches[0].end())
    if brace < 0:
        raise ValueError(f"external wrapper {name!r} has no body")
    depth = 0
    index = brace
    mode = "code"
    raw_hashes = 0
    comment_depth = 0
    while index < len(source):
        char = source[index:index + 1]
        pair = source[index:index + 2]
        if mode == "code":
            if pair == b"//":
                mode = "line"; index += 2; continue
            if pair == b"/*":
                mode = "block"; comment_depth = 1; index += 2; continue
            raw = re.match(rb'r(#{0,255})"', source[index:])
            if raw:
                raw_hashes = len(raw.group(1)); mode = "raw"; index += raw.end(); continue
            char_literal = re.match(rb"'(?:\\.|[^'\\\n])'", source[index:])
            if char_literal:
                index += char_literal.end(); continue
            if char == b'"':
                mode = "string"; index += 1; continue
            if char == b"{":
                depth += 1
            elif char == b"}":
                depth -= 1
                if depth == 0:
                    return start, index + 1
        elif mode == "line":
            if char == b"\n":
                mode = "code"
        elif mode == "block":
            if pair == b"/*":
                comment_depth += 1; index += 2; continue
            if pair == b"*/":
                comment_depth -= 1; index += 2
                if comment_depth == 0:
                    mode = "code"
                continue
        elif mode == "string":
            if char == b"\\":
                index += 2; continue
            if char == b'"':
                mode = "code"
        elif mode == "raw":
            terminator = b'"' + b"#" * raw_hashes
            if source.startswith(terminator, index):
                mode = "code"; index += len(terminator); continue
        index += 1
    raise ValueError(f"external wrapper {name!r} has an unterminated body")


def _load_inventory(text: str) -> tuple[list[tuple[str, str]], list[dict[str, str]]]:
    lines = text.splitlines()
    if len(lines) < 2:
        raise ValueError("block logical inventory is truncated")
    header_parts = lines[0].split("\t")
    if header_parts[0] != HEADER_PREFIX:
        raise ValueError("block logical inventory header prefix drifted")
    fields: list[tuple[str, str]] = []
    for part in header_parts[1:]:
        if "=" not in part:
            raise ValueError("block logical inventory has malformed header metadata")
        fields.append(tuple(part.split("=", 1)))  # type: ignore[arg-type]
    reader = csv.DictReader(lines[1:], delimiter="\t")
    if tuple(reader.fieldnames or ()) != COLUMNS:
        raise ValueError(f"block logical inventory schema drifted: {reader.fieldnames!r}")
    return fields, list(reader)


def _signature_inventory(
    text: str, short_names: set[str]
) -> dict[str, list[tuple[str, list[str], int]]]:
    """Index the governed signatures in one source with a single scan."""

    alternatives = "|".join(re.escape(name) for name in sorted(short_names, key=len, reverse=True))
    named = f"(?P<name>{alternatives})"
    pattern = re.compile(SIGNATURE_RE_TEMPLATE.format(name=named))
    lines = text.splitlines()
    inventory: dict[str, list[tuple[str, list[str], int]]] = {}
    for match in pattern.finditer(text):
        signature = " ".join(match.group("sig").split())
        line_index = text.count("\n", 0, match.start())
        cursor = line_index - 1
        while cursor >= 0 and not lines[cursor].strip():
            cursor -= 1
        attrs: list[str] = []
        while cursor >= 0 and lines[cursor].strip().startswith("#["):
            attrs.append(lines[cursor].strip())
            cursor -= 1
        attrs.reverse()
        inventory.setdefault(match.group("name"), []).append(
            (signature, attrs, line_index + 1)
        )
    return inventory


def _selector_hits(root: Path, names: set[str]) -> dict[str, set[str]]:
    excluded = {
        (root / ASSET).resolve(),
        (root / "scripts/check_block_logical_registry.py").resolve(),
        (root / "scripts/tests/check_block_logical_registry_test.py").resolve(),
    }
    hits: dict[str, set[str]] = {}
    for base_name in OPERATIONAL_ROOTS:
        base = root / base_name
        if not base.exists():
            continue
        paths = [base] if base.is_file() else base.rglob("*")
        for path in paths:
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


def check(root: Path) -> list[str]:
    """Return deterministic violations for the block logical registry."""

    root = root.resolve()
    errors: list[str] = []
    texts: dict[Path, str] = {}
    payloads: dict[Path, bytes] = {}

    if sum(row[0] for row in OPENING_SOURCES.values()) != OPENING_LINES:
        errors.append("opening source-line evidence is internally inconsistent")
    if sum(row[1] for row in OPENING_SOURCES.values()) != OPENING_BYTES:
        errors.append("opening source-byte evidence is internally inconsistent")
    if (
        OPENING_LINES - GROSS_DELETED_LINES + REPLACEMENT_LINES
        != ACCEPTED_CANDIDATE_CLOSING_LINES
    ):
        errors.append("accepted candidate gross/replacement/closing accounting drifted")
    if (
        GROSS_DELETED_LINES - REPLACEMENT_LINES
        != ACCEPTED_CANDIDATE_NET_REDUCTION
    ):
        errors.append("accepted candidate gross/replacement/net accounting drifted")
    if ACCEPTED_CANDIDATE_CLOSING_LINES + POSTIMAGE_ADDED_LINES != CLOSING_LINES:
        errors.append("candidate/postimage/current line accounting drifted")
    if ACCEPTED_CANDIDATE_CLOSING_BYTES + POSTIMAGE_ADDED_BYTES != CLOSING_BYTES:
        errors.append("candidate/postimage/current byte accounting drifted")
    if OPENING_LINES - CLOSING_LINES != NET_REDUCTION:
        errors.append("opening/current net line accounting drifted")
    if (
        sum(row[0] for row in ACCEPTED_CANDIDATE_SOURCES.values())
        != ACCEPTED_CANDIDATE_CLOSING_LINES
    ):
        errors.append("accepted candidate source-line evidence is internally inconsistent")
    if (
        sum(row[1] for row in ACCEPTED_CANDIDATE_SOURCES.values())
        != ACCEPTED_CANDIDATE_CLOSING_BYTES
    ):
        errors.append("accepted candidate source-byte evidence is internally inconsistent")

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
        observed: Counter[str] = Counter(
            f"{kind.decode()}:{marker.decode()}"
            for kind, marker in INVOCATION_RE.findall(payload)
        )
        if observed != Counter(MACRO_ROWS[relative]):
            errors.append(f"{relative}: compact-wrapper rows drifted")

    if sum(row[0] for row in SOURCES.values()) != CLOSING_LINES:
        errors.append("closing source-line evidence is internally inconsistent")
    if sum(row[1] for row in SOURCES.values()) != CLOSING_BYTES:
        errors.append("closing source-byte evidence is internally inconsistent")
    if sum(sum(rows.values()) for rows in MACRO_ROWS.values()) != SEMANTIC_WRAPPER_REPLAYS:
        errors.append("semantic wrapper replay accounting drifted")

    if any(
        ACCEPTED_CANDIDATE_EXTERNAL_WRAPPERS.get(name) != accepted
        for name, (accepted, _) in POSTIMAGE_EXTERNAL_WRAPPER_OVERRIDES.items()
    ):
        errors.append("external-wrapper candidate/postimage provenance drifted")

    if len(payloads) == len(SOURCES):
        joined = "\n".join(texts[path] for path in SOURCES)
        edges = Counter(match.group(0) for match in EDGE_RE.finditer(joined))
        if edges != EXPECTED_EDGES:
            errors.append(f"recursive closure edges drifted: {dict(edges)!r}")
        main_payload = payloads[MAIN]
        if main_payload.count(INVENTORY_INCLUDE.encode()) != 1:
            errors.append("inventory include consumer must occur exactly once")
        for name, expected_sha in EXTERNAL_WRAPPERS.items():
            try:
                start, end = _extract_function(main_payload, name)
            except ValueError as error:
                errors.append(str(error)); continue
            if _sha256(main_payload[start:end]) != expected_sha:
                errors.append(f"external wrapper {name!r} changed")
        try:
            _, prefix_end = _extract_function(main_payload, "validate_external_entrypoint_count")
            if prefix_end != PRODUCTION_PREFIX_BYTES:
                errors.append("production prefix byte extent drifted")
            if _sha256(main_payload[:prefix_end]) != PRODUCTION_PREFIX_SHA256:
                errors.append("production prefix bytes drifted")
        except ValueError as error:
            errors.append(str(error))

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
        header_fields, rows = _load_inventory(asset_text)
    except ValueError as error:
        errors.append(str(error)); return errors
    if header_fields != list(HEADER_FIELDS):
        errors.append("block logical inventory header evidence drifted")
    if len(rows) != LOGICAL_CASES:
        errors.append(f"block logical inventory has {len(rows)} cases, expected {LOGICAL_CASES}")
        return errors

    expected_ids = [f"iroha-core-block-logical-{index:04d}" for index in range(1, LOGICAL_CASES + 1)]
    if [row["stable_id"] for row in rows] != expected_ids:
        errors.append("block logical stable IDs drifted")
    if [row["logical_order"] for row in rows] != [str(index) for index in range(1, LOGICAL_CASES + 1)]:
        errors.append("block logical order drifted")
    if any(row["opening_full_name"] != row["candidate_full_name"] for row in rows):
        errors.append("block logical test-name identity drifted")
    if any(row["mapping_class"] != "identity" for row in rows):
        errors.append("block logical mapping class drifted")
    if len({row["candidate_full_name"] for row in rows}) != LOGICAL_CASES:
        errors.append("block logical test names are not unique")
    if Counter(row["exposure"] for row in rows) != EXPOSURES:
        errors.append("block logical exposure classes drifted")
    if Counter(row["opening_source"] for row in rows) != SOURCE_COUNTS:
        errors.append("block opening source distribution drifted")
    if Counter(row["candidate_source"] for row in rows) != SOURCE_COUNTS:
        errors.append("block candidate source distribution drifted")
    if any(row["opening_source"] != row["candidate_source"] for row in rows):
        errors.append("block logical source identity drifted")
    if Counter(row["attrs_json"] for row in rows) != ATTRIBUTES:
        errors.append("block logical attribute inventory drifted")
    if Counter(row["effective_cfg_json"] for row in rows) != EFFECTIVE_CFGS:
        errors.append("block logical effective-cfg inventory drifted")
    if any(row["ignore_json"] != "[]" for row in rows):
        errors.append("block logical ignore inventory drifted")
    if any(row["should_panic_json"] != "[]" for row in rows):
        errors.append("block logical should-panic inventory drifted")

    outcome_counts: Counter[str] = Counter()
    numeric_fields = (
        "logical_order", "opening_line", "candidate_line", "opening_body_bytes",
        "opening_body_lines", "outcome_count", "candidate_wrapper_invocation_count",
    )
    sha_fields = (
        "opening_body_raw_sha256", "opening_body_token_sha256",
        "opening_body_shape_sha256", "outcome_inventory_sha256",
        "candidate_raw_body_token_sha256", "candidate_semantic_body_token_sha256",
    )
    for row in rows:
        try:
            numbers = {field: int(row[field]) for field in numeric_fields}
        except ValueError:
            errors.append(f"{row['stable_id']}: invalid numeric evidence"); continue
        if any(value < 0 for value in numbers.values()):
            errors.append(f"{row['stable_id']}: negative numeric evidence")
        for field in ("attrs_json", "effective_cfg_json", "ignore_json", "should_panic_json"):
            try:
                value = json.loads(row[field])
            except json.JSONDecodeError:
                errors.append(f"{row['stable_id']}: invalid {field}"); continue
            if not isinstance(value, list) or not all(isinstance(item, str) for item in value):
                errors.append(f"{row['stable_id']}: {field} is not a string list")
        try:
            outcomes = json.loads(row["outcome_callee_counts_json"])
        except json.JSONDecodeError:
            errors.append(f"{row['stable_id']}: invalid outcome inventory"); outcomes = {}
        if not isinstance(outcomes, dict) or not all(
            isinstance(key, str) and isinstance(value, int) and value >= 0
            for key, value in outcomes.items()
        ):
            errors.append(f"{row['stable_id']}: malformed outcome counts")
        else:
            if sum(outcomes.values()) != numbers["outcome_count"]:
                errors.append(f"{row['stable_id']}: outcome count is inconsistent")
            outcome_counts.update(outcomes)
        if any(not re.fullmatch(r"[0-9a-f]{64}", row[field]) for field in sha_fields):
            errors.append(f"{row['stable_id']}: invalid SHA-256 evidence")
        if row["opening_body_token_sha256"] != row["candidate_semantic_body_token_sha256"]:
            errors.append(f"{row['stable_id']}: semantic body parity drifted")

    if outcome_counts != OUTCOME_COUNTS:
        errors.append("block logical outcome/assertion inventory drifted")
    if sum(outcome_counts.values()) != OUTCOMES:
        errors.append("block logical outcome/assertion total drifted")
    if sum(int(row["opening_body_bytes"]) for row in rows) != OPENING_BODY_BYTES:
        errors.append("block logical opening body-byte total drifted")
    if sum(int(row["opening_body_lines"]) for row in rows) != OPENING_BODY_LINES:
        errors.append("block logical opening body-line total drifted")
    if (
        sum(int(row["candidate_wrapper_invocation_count"]) for row in rows)
        != ACCEPTED_CANDIDATE_CASE_WRAPPER_REPLAYS
    ):
        errors.append("accepted candidate logical case-wrapper total drifted")
    if (
        ACCEPTED_CANDIDATE_CASE_WRAPPER_REPLAYS + SUPPORT_WRAPPER_REPLAYS
        != ACCEPTED_CANDIDATE_SEMANTIC_WRAPPER_REPLAYS
    ):
        errors.append("accepted candidate support-wrapper accounting drifted")
    if CASE_WRAPPER_REPLAYS + SUPPORT_WRAPPER_REPLAYS != SEMANTIC_WRAPPER_REPLAYS:
        errors.append("current postimage support-wrapper accounting drifted")
    if ACCEPTED_CANDIDATE_CASE_WRAPPER_REPLAYS - CASE_WRAPPER_REPLAYS != 1:
        errors.append("candidate/postimage case-wrapper delta drifted")

    aggregate_values = {
        "identity": [[
            row["stable_id"], row["logical_order"], row["opening_full_name"],
            row["candidate_full_name"], row["mapping_class"], row["exposure"],
            row["opening_source"], row["candidate_source"],
        ] for row in rows],
        "attrs": [[
            row["attrs_json"], row["effective_cfg_json"], row["ignore_json"],
            row["should_panic_json"],
        ] for row in rows],
        "names": [[row["opening_full_name"], row["candidate_full_name"]] for row in rows],
        "bodies": [[
            row["opening_body_bytes"], row["opening_body_lines"],
            row["opening_body_raw_sha256"], row["opening_body_token_sha256"],
            row["opening_body_shape_sha256"], row["candidate_raw_body_token_sha256"],
            row["candidate_semantic_body_token_sha256"],
            row["candidate_wrapper_invocation_count"],
        ] for row in rows],
        "outcomes": [[
            row["outcome_count"], row["outcome_callee_counts_json"],
            row["outcome_inventory_sha256"],
        ] for row in rows],
        "all": [[row[column] for column in COLUMNS] for row in rows],
    }
    observed_aggregates = {key: _json_sha(value) for key, value in aggregate_values.items()}
    if observed_aggregates != ROW_AGGREGATES:
        errors.append("block logical row aggregates drifted")

    names_by_source: dict[Path, set[str]] = {}
    for row in rows:
        source = Path(row["candidate_source"])
        names_by_source.setdefault(source, set()).add(
            row["candidate_full_name"].rsplit("::", 1)[-1]
        )
    indexed_signatures = {
        source: _signature_inventory(texts[source], names)
        for source, names in names_by_source.items()
        if source in texts
    }
    signatures: list[list[str]] = []
    signature_counts: Counter[str] = Counter()
    current_bindings: list[list[object]] = []
    rows_by_name: dict[str, dict[str, str]] = {}
    for row in rows:
        source = Path(row["candidate_source"])
        text = texts.get(source)
        if text is None:
            continue
        short_name = row["candidate_full_name"].rsplit("::", 1)[-1]
        matches = indexed_signatures.get(source, {}).get(short_name, [])
        if len(matches) != 1:
            errors.append(
                f"{row['stable_id']}: candidate test {short_name!r} occurs "
                f"{len(matches)} times, expected 1"
            )
            continue
        signature, attrs, actual_line = matches[0]
        if attrs != json.loads(row["attrs_json"]):
            errors.append(f"{row['stable_id']}: source attributes do not match inventory")
        if signature.startswith("pub fn "):
            signature_counts["public_sync"] += 1
        elif signature.startswith("async fn "):
            signature_counts["async"] += 1
        elif signature.startswith("fn "):
            signature_counts["sync"] += 1
        else:
            errors.append(f"{row['stable_id']}: unsupported test signature {signature!r}")
        signatures.append([row["stable_id"], signature])
        current_bindings.append(
            [row["stable_id"], str(source), actual_line, signature, attrs]
        )
        rows_by_name[short_name] = row
    if signature_counts != SIGNATURE_COUNTS:
        errors.append("block logical signature classes drifted")
    if _json_sha(signatures) != SIGNATURE_AGGREGATE_SHA256:
        errors.append("block logical signature aggregate drifted")

    if set(POSTIMAGE_FUNCTION_OVERRIDES) - set(rows_by_name):
        errors.append("postimage function override escapes the accepted logical inventory")
    for name, (accepted_sha, current_sha) in POSTIMAGE_FUNCTION_OVERRIDES.items():
        row = rows_by_name.get(name)
        if row is None:
            continue
        if not re.fullmatch(r"[0-9a-f]{64}", accepted_sha):
            errors.append(f"postimage function {name!r} has malformed candidate provenance")
        source = Path(row["candidate_source"])
        payload = payloads.get(source)
        if payload is None:
            continue
        try:
            start, end = _extract_function(payload, name)
        except ValueError as error:
            errors.append(str(error)); continue
        if _sha256(payload[start:end]) != current_sha:
            errors.append(f"postimage function {name!r} changed")

    for name, evidence in POSTIMAGE_CASES.items():
        source = evidence["source"]
        assert isinstance(source, Path)
        text = texts.get(source)
        payload = payloads.get(source)
        if text is None or payload is None:
            continue
        matches = _signature_inventory(text, {name}).get(name, [])
        if len(matches) != 1:
            errors.append(
                f"postimage case {name!r} occurs {len(matches)} times, expected 1"
            )
            continue
        signature, attrs, actual_line = matches[0]
        expected_binding = (
            evidence["signature"], evidence["attrs"], evidence["line"]
        )
        if (signature, attrs, actual_line) != expected_binding:
            errors.append(f"postimage case {name!r} binding drifted")
        try:
            start, end = _extract_function(payload, name)
        except ValueError as error:
            errors.append(str(error)); continue
        function = payload[start:end]
        if _sha256(function) != evidence["function_sha256"]:
            errors.append(f"postimage case {name!r} function body changed")
        if _postimage_outcomes(function) != Counter(evidence["outcomes"]):
            errors.append(f"postimage case {name!r} assertion/outcome inventory drifted")
        current_bindings.append(
            [
                evidence["stable_id"], str(source), actual_line, signature, attrs,
            ]
        )

    if len(current_bindings) != CURRENT_LOGICAL_CASES:
        errors.append("current logical-case binding cardinality drifted")
    if _json_sha(current_bindings) != CURRENT_CASE_BINDING_SHA256:
        errors.append("current logical-case path/line/signature/attribute bindings drifted")

    short_names = {row["candidate_full_name"].rsplit("::", 1)[-1] for row in rows}
    short_names.update(POSTIMAGE_CASES)
    expected_selector_hits = {name: {SELECTOR_FILE} for name in EXTERNAL_WRAPPERS}
    selector_hits = _selector_hits(root, short_names)
    if selector_hits != expected_selector_hits:
        errors.append(
            "block operational selectors drifted: "
            + json.dumps({key: sorted(value) for key, value in sorted(selector_hits.items())})
        )
    external_rows = {
        row["candidate_full_name"].rsplit("::", 1)[-1]: row["exposure"]
        for row in rows if row["exposure"] != "internal"
    }
    if set(external_rows) != set(EXTERNAL_WRAPPERS):
        errors.append("block release-selector row set drifted")

    return errors


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT)
    errors = check(parser.parse_args().root)
    if errors:
        print("iroha_core block logical-registry violations:", file=sys.stderr)
        for error in errors:
            print(f"  - {error}", file=sys.stderr)
        return 1
    print(
        "iroha_core block logical registry passed: "
        f"{CURRENT_LOGICAL_CASES} current cases ({LOGICAL_CASES} accepted), "
        f"{OUTCOMES} accepted outcomes, "
        f"{SEMANTIC_WRAPPER_REPLAYS} exact wrapper replays, "
        f"{NET_REDUCTION} Rust lines removed"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
