#!/usr/bin/env python3
"""Seal Torii's versioned static MCP descriptor asset and wrapper inventory."""

from __future__ import annotations

import hashlib
import json
import re
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
SOURCE_PATH = ROOT / "crates/iroha_torii/src/mcp.rs"
ASSET_PATH = ROOT / "crates/iroha_torii/src/mcp/manual_tool_descriptors_v1.json"
# Manual asset formatting owner: one-space JSON indentation, enforced below.
EXPECTED_ASSET_LENGTH = 129_114
EXPECTED_ASSET_SHA256 = "c3005b472cce6e824a98444e8893edac8561ea025613440fb0497ee2d3bc77c7"
EXPECTED_SEMANTIC_SHA256 = "1ab34b79cd110999cab263c79905fe55749053df63915177b33da1de8f538f6c"
EXPECTED_HISTORICAL_RUST_PREIMAGE_SHA256 = (
    "1273686f98de21c686573d399d511be7606155b9d09de21869a8c060436242b4"
)
EXPECTED_RETAINED_DIRECT_SHA256 = (
    "b622e1954eefa86e664057e20f2f8852507a4a3d2ca4c6289a1611e94a8def3d"
)
EXPECTED_LOADER_SOURCE_SHA256 = (
    "ce51da3d27f9188c601113ab0c84e3b3c7b4676935dc9cfc40dd25d0efe52c2c"
)
EXPECTED_WRAPPERS = (
    ('iroha_connect_ws_ticket_tool', 'iroha.connect.ws.ticket'),
    ('iroha_connect_session_create_tool', 'iroha.connect.session.create'),
    ('iroha_connect_session_delete_tool', 'iroha.connect.session.delete'),
    ('iroha_node_query_projection_shard_catalog_tool', 'iroha.node.query_projection_shard_catalog'),
    ('iroha_da_manifests_get_tool', 'iroha.da.manifests.get'),
    ('iroha_runtime_upgrades_cancel_tool', 'iroha.runtime.upgrades.cancel'),
    ('iroha_bridge_finality_proof_tool', 'iroha.bridge.finality.proof'),
    ('iroha_bridge_finality_bundle_tool', 'iroha.bridge.finality.bundle'),
    ('iroha_gov_contract_get_tool', 'iroha.gov.contract.get'),
    ('iroha_aliases_resolve_tool', 'iroha.aliases.resolve'),
    ('iroha_aliases_resolve_index_tool', 'iroha.aliases.resolve_index'),
    ('iroha_aliases_by_account_tool', 'iroha.aliases.by_account'),
    ('iroha_contracts_code_get_tool', 'iroha.contracts.code.get'),
    ('iroha_contracts_code_bytes_get_tool', 'iroha.contracts.code.bytes.get'),
    ('iroha_contracts_call_and_wait_tool', 'iroha.contracts.call_and_wait'),
    ('iroha_contracts_state_get_tool', 'iroha.contracts.state.get'),
    ('iroha_accounts_list_tool', 'iroha.accounts.list'),
    ('iroha_accounts_get_tool', 'iroha.accounts.get'),
    ('iroha_accounts_qr_tool', 'iroha.accounts.qr'),
    ('iroha_accounts_query_tool', 'iroha.accounts.query'),
    ('iroha_accounts_onboard_plan_tool', 'iroha.accounts.onboard.plan'),
    ('iroha_accounts_onboard_prepare_tool', 'iroha.accounts.onboard.prepare'),
    ('iroha_accounts_onboard_submit_tool', 'iroha.accounts.onboard.submit'),
    ('iroha_account_transactions_tool', 'iroha.accounts.transactions'),
    ('iroha_account_history_tool', 'iroha.accounts.history'),
    ('iroha_account_history_query_tool', 'iroha.accounts.history.query'),
    ('iroha_contracts_activity_query_tool', 'iroha.contracts.activity.query'),
    ('iroha_contracts_events_query_tool', 'iroha.contracts.events.query'),
    ('iroha_explorer_accounts_query_tool', 'iroha.explorer.accounts.query'),
    ('iroha_explorer_domains_query_tool', 'iroha.explorer.domains.query'),
    ('iroha_explorer_asset_definitions_query_tool', 'iroha.explorer.asset_definitions.query'),
    ('iroha_explorer_assets_query_tool', 'iroha.explorer.assets.query'),
    ('iroha_explorer_nfts_query_tool', 'iroha.explorer.nfts.query'),
    ('iroha_explorer_rwas_query_tool', 'iroha.explorer.rwas.query'),
    ('iroha_explorer_blocks_query_tool', 'iroha.explorer.blocks.query'),
    ('iroha_explorer_transactions_query_tool', 'iroha.explorer.transactions.query'),
    ('iroha_explorer_transactions_latest_query_tool', 'iroha.explorer.transactions.latest.query'),
    ('iroha_explorer_instructions_query_tool', 'iroha.explorer.instructions.query'),
    ('iroha_explorer_instructions_latest_query_tool', 'iroha.explorer.instructions.latest.query'),
    ('iroha_account_transactions_query_tool', 'iroha.accounts.transactions.query'),
    ('iroha_account_assets_tool', 'iroha.accounts.assets'),
    ('iroha_account_assets_query_tool', 'iroha.accounts.assets.query'),
    ('iroha_account_permissions_tool', 'iroha.accounts.permissions'),
    ('iroha_account_permissions_query_tool', 'iroha.accounts.permissions.query'),
    ('iroha_subscriptions_plans_query_tool', 'iroha.subscriptions.plans.query'),
    ('iroha_subscriptions_query_tool', 'iroha.subscriptions.query'),
    ('iroha_uaid_manifests_tool', 'iroha.space_directory.manifests'),
    ('iroha_uaid_manifests_query_tool', 'iroha.space_directory.manifests.query'),
    ('iroha_account_portfolio_tool', 'iroha.accounts.portfolio'),
    ('iroha_domains_list_tool', 'iroha.domains.list'),
    ('iroha_domains_get_tool', 'iroha.domains.get'),
    ('iroha_domains_query_tool', 'iroha.domains.query'),
    ('iroha_subscriptions_plans_list_tool', 'iroha.subscriptions.plans.list'),
    ('iroha_subscriptions_plans_create_tool', 'iroha.subscriptions.plans.create'),
    ('iroha_subscriptions_list_tool', 'iroha.subscriptions.list'),
    ('iroha_subscriptions_create_tool', 'iroha.subscriptions.create'),
    ('iroha_subscriptions_get_tool', 'iroha.subscriptions.get'),
    ('iroha_asset_definitions_tool', 'iroha.assets.definitions'),
    ('iroha_asset_definitions_get_tool', 'iroha.assets.definitions.get'),
    ('iroha_asset_definitions_query_tool', 'iroha.assets.definitions.query'),
    ('iroha_asset_holders_tool', 'iroha.assets.holders'),
    ('iroha_asset_holders_query_tool', 'iroha.assets.holders.query'),
    ('iroha_assets_list_tool', 'iroha.assets.list'),
    ('iroha_assets_get_tool', 'iroha.assets.get'),
    ('iroha_nfts_list_tool', 'iroha.nfts.list'),
    ('iroha_nfts_get_tool', 'iroha.nfts.get'),
    ('iroha_nfts_query_tool', 'iroha.nfts.query'),
    ('iroha_rwas_list_tool', 'iroha.rwas.list'),
    ('iroha_rwas_get_tool', 'iroha.rwas.get'),
    ('iroha_rwas_query_tool', 'iroha.rwas.query'),
    ('iroha_transactions_list_tool', 'iroha.transactions.list'),
    ('iroha_transactions_get_tool', 'iroha.transactions.get'),
    ('iroha_instructions_list_tool', 'iroha.instructions.list'),
    ('iroha_instructions_get_tool', 'iroha.instructions.get'),
    ('iroha_blocks_list_tool', 'iroha.blocks.list'),
    ('iroha_blocks_get_tool', 'iroha.blocks.get'),
    ('iroha_transactions_wait_tool', 'iroha.transactions.wait'),
    ('iroha_transactions_status_tool', 'iroha.transactions.status'),
)
RETAINED_DIRECT_BUILDERS = (
    "iroha_vpn_quotes_create_tool",
    "iroha_vpn_sessions_create_tool",
    "iroha_vpn_sessions_get_tool",
    "iroha_vpn_receipts_submit_tool",
    "iroha_vpn_receipts_list_tool",
    "iroha_gov_proposals_get_tool",
    "iroha_gov_locks_get_tool",
    "iroha_gov_referenda_get_tool",
    "iroha_gov_tally_get_tool",
    "iroha_queries_submit_tool",
    "iroha_transactions_submit_tool",
    "iroha_transactions_submit_and_wait_tool",
)
# Collection tools name their query shape; the Rust loader expands the marker
# into the one shared definition of the collection query controls.
COLLECTION_QUERY_MARKER = "x-iroha-mcp-collection-query"
EXPECTED_COLLECTION_SHAPES = {
    "iroha.accounts.list": ("get", None),
    "iroha.accounts.query": ("post", None),
    "iroha.domains.list": ("get", None),
    "iroha.domains.query": ("post", None),
    "iroha.assets.definitions": ("get", None),
    "iroha.assets.definitions.query": ("post", None),
    "iroha.nfts.query": ("post", None),
    "iroha.rwas.query": ("post", None),
    "iroha.accounts.transactions": ("history_get", "account_id"),
    "iroha.accounts.transactions.query": ("history_post", "account_id"),
    "iroha.accounts.assets": ("get", "account_id"),
    "iroha.accounts.assets.query": ("post", "account_id"),
    "iroha.assets.holders": ("get", "definition_id"),
    "iroha.assets.holders.query": ("post", "definition_id"),
    "iroha.accounts.history": ("history_get", "account_id"),
    "iroha.accounts.history.query": ("history_post", "account_id"),
    "iroha.contracts.activity.query": ("history_post", None),
    "iroha.contracts.events.query": ("history_post", None),
    "iroha.accounts.permissions": ("get", "account_id"),
    "iroha.accounts.permissions.query": ("post", "account_id"),
    "iroha.subscriptions.plans.list": ("get", None),
    "iroha.subscriptions.plans.query": ("post", None),
    "iroha.subscriptions.list": ("get", None),
    "iroha.subscriptions.query": ("post", None),
    "iroha.space_directory.manifests": ("get", "uaid"),
    "iroha.space_directory.manifests.query": ("post", "uaid"),
    "iroha.explorer.accounts.query": ("history_post", None),
    "iroha.explorer.domains.query": ("history_post", None),
    "iroha.explorer.asset_definitions.query": ("history_post", None),
    "iroha.explorer.assets.query": ("history_post", None),
    "iroha.explorer.nfts.query": ("history_post", None),
    "iroha.explorer.rwas.query": ("history_post", None),
    "iroha.explorer.blocks.query": ("history_post", None),
    "iroha.explorer.transactions.query": ("history_post", None),
    "iroha.explorer.transactions.latest.query": ("history_post", None),
    "iroha.explorer.instructions.query": ("history_post", None),
    "iroha.explorer.instructions.latest.query": ("history_post", None),
    "iroha.assets.list": ("history_get", None),
    "iroha.nfts.list": ("history_get", None),
    "iroha.rwas.list": ("history_get", None),
    "iroha.blocks.list": ("history_get", None),
    "iroha.transactions.list": ("history_get", None),
    "iroha.instructions.list": ("history_get", None),
}
# A history shape restricts controls; Explorer index feeds use it too. Ordering
# comes from the row owner, independently of the shared input-schema shape.
EXPECTED_NEWEST_FIRST_COLLECTIONS = {
    "iroha.accounts.transactions", "iroha.accounts.transactions.query",
    "iroha.accounts.history", "iroha.accounts.history.query",
    "iroha.contracts.activity.query", "iroha.contracts.events.query",
    "iroha.explorer.blocks.query",
    "iroha.explorer.transactions.query", "iroha.explorer.transactions.latest.query",
    "iroha.explorer.instructions.query", "iroha.explorer.instructions.latest.query",
    "iroha.blocks.list", "iroha.transactions.list", "iroha.instructions.list",
}
# `GET` Explorer feeds: like their `POST …/query` twins they read only filter,
# select, limit and cursor, so resource selectors live in `filter`.
EXPLORER_LIST_ROUTES = {
    "iroha.assets.list": "/v1/explorer/assets",
    "iroha.nfts.list": "/v1/explorer/nfts",
    "iroha.rwas.list": "/v1/explorer/rwas",
    "iroha.blocks.list": "/v1/explorer/blocks",
    "iroha.transactions.list": "/v1/explorer/transactions",
    "iroha.instructions.list": "/v1/explorer/instructions",
}
EXPECTED_RECORD_KEYS = (
    "function",
    "name",
    "effect",
    "description",
    "method",
    "path_template",
    "input_schema",
)


class GuardError(AssertionError):
    """The static descriptor asset or its source projection drifted."""


def _strict_object(pairs: list[tuple[str, object]]) -> dict[str, object]:
    result: dict[str, object] = {}
    for key, value in pairs:
        if key in result:
            raise GuardError(f"duplicate JSON object key: {key}")
        result[key] = value
    return result


def _normalized_rust_tokens(source: str) -> bytes:
    """Discard Rust layout and comments while preserving literal bytes."""

    output: list[str] = []
    index = 0
    state = "code"
    block_depth = 0
    raw_hashes = 0
    while index < len(source):
        if state == "code":
            if source.startswith("//", index):
                state = "line_comment"
                index += 2
                continue
            if source.startswith("/*", index):
                state = "block_comment"
                block_depth = 1
                index += 2
                continue
            raw = re.match(r'(?:br|rb|r)(#*)"', source[index:])
            if raw:
                token = raw.group(0)
                output.append(token)
                raw_hashes = len(raw.group(1))
                index += len(token)
                state = "raw_string"
                continue
            if source.startswith('b"', index):
                output.append('b"')
                index += 2
                state = "string"
                continue
            if source[index] == '"':
                output.append('"')
                index += 1
                state = "string"
                continue
            if source[index].isspace():
                index += 1
                continue
            output.append(source[index])
            index += 1
            continue
        if state == "line_comment":
            if source[index] == "\n":
                state = "code"
            index += 1
            continue
        if state == "block_comment":
            if source.startswith("/*", index):
                block_depth += 1
                index += 2
            elif source.startswith("*/", index):
                block_depth -= 1
                index += 2
                if block_depth == 0:
                    state = "code"
            else:
                index += 1
            continue
        if state == "string":
            output.append(source[index])
            if source[index] == "\\" and index + 1 < len(source):
                output.append(source[index + 1])
                index += 2
            elif source[index] == '"':
                state = "code"
                index += 1
            else:
                index += 1
            continue
        raw_end = '"' + "#" * raw_hashes
        if source.startswith(raw_end, index):
            output.append(raw_end)
            index += len(raw_end)
            state = "code"
        else:
            output.append(source[index])
            index += 1
    return "".join(output).encode()


def _sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def _parse_asset(asset_bytes: bytes) -> dict[str, object]:
    if len(asset_bytes) != EXPECTED_ASSET_LENGTH:
        raise GuardError("descriptor asset byte length drifted")
    if _sha256(asset_bytes) != EXPECTED_ASSET_SHA256:
        raise GuardError("descriptor asset byte digest drifted")
    try:
        asset = json.loads(asset_bytes, object_pairs_hook=_strict_object)
    except (GuardError, json.JSONDecodeError) as error:
        raise GuardError(f"descriptor asset is not strict JSON: {error}") from error
    if not isinstance(asset, dict):
        raise GuardError("descriptor asset root is not an object")
    if tuple(asset) != (
        "schema_version",
        "historical_rust_preimage_sha256",
        "descriptors",
    ):
        raise GuardError("descriptor asset root field order drifted")
    if type(asset["schema_version"]) is not int or asset["schema_version"] != 1:
        raise GuardError("descriptor asset version drifted")
    if (
        asset["historical_rust_preimage_sha256"]
        != EXPECTED_HISTORICAL_RUST_PREIMAGE_SHA256
    ):
        raise GuardError("historical Rust preimage digest drifted")
    descriptors = asset["descriptors"]
    if not isinstance(descriptors, list) or len(descriptors) != len(EXPECTED_WRAPPERS):
        raise GuardError("descriptor asset inventory size drifted")
    seen_functions: set[str] = set()
    seen_names: set[str] = set()
    actual_inventory: list[tuple[str, str]] = []
    for index, descriptor in enumerate(descriptors):
        if not isinstance(descriptor, dict) or tuple(descriptor) != EXPECTED_RECORD_KEYS:
            raise GuardError(f"descriptor record {index} fields/order drifted")
        function = descriptor["function"]
        name = descriptor["name"]
        if not isinstance(function, str) or not re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", function):
            raise GuardError(f"descriptor record {index} function is invalid")
        if not isinstance(name, str) or not name:
            raise GuardError(f"descriptor record {index} name is invalid")
        if function in seen_functions or name in seen_names:
            raise GuardError(f"descriptor record {index} duplicates a function or name")
        seen_functions.add(function)
        seen_names.add(name)
        if descriptor["effect"] not in {"read", "build_instruction", "write", "operator"}:
            raise GuardError(f"descriptor record {index} effect is invalid")
        if not isinstance(descriptor["description"], str) or not descriptor["description"]:
            raise GuardError(f"descriptor record {index} description is invalid")
        if descriptor["method"] not in {"GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"}:
            raise GuardError(f"descriptor record {index} method is invalid")
        path = descriptor["path_template"]
        if not isinstance(path, str) or not path.startswith("/"):
            raise GuardError(f"descriptor record {index} path is invalid")
        if not isinstance(descriptor["input_schema"], dict):
            raise GuardError(f"descriptor record {index} schema is not an object")
        actual_inventory.append((function, name))
    if tuple(actual_inventory) != EXPECTED_WRAPPERS:
        raise GuardError("descriptor function/name/order inventory drifted")
    canonical = json.dumps(
        asset,
        ensure_ascii=False,
        sort_keys=True,
        separators=(",", ":"),
    ).encode()
    if _sha256(canonical) != EXPECTED_SEMANTIC_SHA256:
        raise GuardError("descriptor semantic projection drifted")
    return asset


def _extract_direct_builder(source: str, function: str) -> str:
    match = re.search(
        rf"(?m)^fn {re.escape(function)}\(\) -> ToolSpec \{{",
        source,
    )
    if match is None:
        raise GuardError(f"retained direct builder `{function}` is missing or changed signature")
    opening = source.index("{", match.start())
    depth = 0
    index = opening
    state = "code"
    block_depth = 0
    while index < len(source):
        char = source[index]
        if state == "code":
            if source.startswith("//", index):
                state = "line_comment"
                index += 2
                continue
            if source.startswith("/*", index):
                state = "block_comment"
                block_depth = 1
                index += 2
                continue
            if char == '"':
                state = "string"
                index += 1
                continue
            if char == "{":
                depth += 1
            elif char == "}":
                depth -= 1
                if depth == 0:
                    return source[match.start() : index + 1]
            index += 1
            continue
        if state == "line_comment":
            if char == "\n":
                state = "code"
            index += 1
            continue
        if state == "block_comment":
            if source.startswith("/*", index):
                block_depth += 1
                index += 2
            elif source.startswith("*/", index):
                block_depth -= 1
                index += 2
                if block_depth == 0:
                    state = "code"
            else:
                index += 1
            continue
        if char == "\\":
            index += 2
        elif char == '"':
            state = "code"
            index += 1
        else:
            index += 1
    raise GuardError(f"retained direct builder `{function}` is unterminated")


def validate(source: str, asset_bytes: bytes) -> None:
    asset = _parse_asset(asset_bytes)
    loader_start = source.find("const MANUAL_STATIC_TOOL_ASSET_VERSION")
    first_wrapper = source.find("manual_tool! {", loader_start)
    if loader_start < 0 or first_wrapper <= loader_start:
        raise GuardError("static descriptor loader boundaries drifted")
    loader = source[loader_start:first_wrapper]
    if _sha256(_normalized_rust_tokens(loader)) != EXPECTED_LOADER_SOURCE_SHA256:
        raise GuardError("static descriptor loader or wrapper macro drifted")

    wrapper_pattern = re.compile(
        r"\bmanual_tool!\s*(?:"
        r"\(\s*([A-Za-z_][A-Za-z0-9_]*)\s*,\s*"
        r'("(?:\\.|[^"\\])*")\s*\);|'
        r"\{(.*?)\})",
        re.DOTALL,
    )
    group_entry_pattern = re.compile(
        r"([A-Za-z_][A-Za-z0-9_]*)\s*=>\s*"
        r'("(?:\\.|[^"\\])*")\s*;',
        re.DOTALL,
    )
    wrappers_list: list[tuple[str, str]] = []
    for match in wrapper_pattern.finditer(source):
        if match.group(1) is not None:
            wrappers_list.append((match.group(1), json.loads(match.group(2))))
            continue
        group = match.group(3)
        assert group is not None
        entries = tuple(group_entry_pattern.finditer(group))
        cursor = 0
        if not entries:
            raise GuardError("manual wrapper group syntax drifted")
        for entry in entries:
            if group[cursor : entry.start()].strip():
                raise GuardError("manual wrapper group syntax drifted")
            cursor = entry.end()
        if group[cursor:].strip():
            raise GuardError("manual wrapper group syntax drifted")
        wrappers_list.extend(
            (entry.group(1), json.loads(entry.group(2))) for entry in entries
        )
    wrappers = tuple(wrappers_list)
    if wrappers != EXPECTED_WRAPPERS:
        raise GuardError("source wrapper function/name/order inventory drifted")
    asset_inventory = tuple(
        (record["function"], record["name"])
        for record in asset["descriptors"]
    )
    if wrappers != asset_inventory:
        raise GuardError("source wrappers and descriptor asset diverged")
    for function, _ in EXPECTED_WRAPPERS:
        if re.search(rf"(?m)^fn {re.escape(function)}\(", source):
            raise GuardError(f"asset-backed builder `{function}` escaped its wrapper macro")

    catalog_calls = tuple(
        match.group(1)
        for match in re.finditer(
            r"tools\.push\(([A-Za-z_][A-Za-z0-9_]*)\(\)\);",
            source,
        )
        if match.group(1) in {function for function, _ in EXPECTED_WRAPPERS}
    )
    if catalog_calls != tuple(function for function, _ in EXPECTED_WRAPPERS):
        raise GuardError("asset-backed manual tool catalog order drifted")

    retained = b"\0".join(
        _normalized_rust_tokens(_extract_direct_builder(source, function))
        for function in RETAINED_DIRECT_BUILDERS
    )
    if _sha256(retained) != EXPECTED_RETAINED_DIRECT_SHA256:
        raise GuardError("dynamic/postprocessed direct builder preimage drifted")


class ToriiMcpManualDescriptorAssetTest(unittest.TestCase):
    """Exercise the descriptor seal and representative fail-closed mutations."""

    @classmethod
    def setUpClass(cls) -> None:
        cls.source = SOURCE_PATH.read_text(encoding="utf-8")
        cls.asset = ASSET_PATH.read_bytes()

    def test_current_asset_and_source_match_the_historical_inventory(self) -> None:
        validate(self.source, self.asset)

    def test_asset_format_and_runtime_byte_limit_are_preserved(self) -> None:
        # This asset is edited directly; there is no separate generator. Keep
        # regeneration deterministic without growing the production byte cap.
        canonical = (
            json.dumps(json.loads(self.asset, object_pairs_hook=_strict_object), ensure_ascii=False, indent=1)
            + "\n"
        ).encode()
        self.assertEqual(self.asset, canonical)
        self.assertRegex(
            self.source,
            r"const MANUAL_STATIC_TOOL_ASSET_MAX_BYTES: usize = 128 \* 1024;",
        )
        self.assertLessEqual(len(self.asset), 128 * 1024)

    def test_prepared_account_schemas_are_closed_and_fully_typed(self) -> None:
        asset = json.loads(self.asset)
        descriptors = {
            descriptor["name"]: descriptor for descriptor in asset["descriptors"]
        }
        names = (
            "iroha.accounts.onboard.prepare",
            "iroha.accounts.onboard.submit",
        )

        def assert_exact_schema(schema: object, path: str) -> None:
            self.assertIsInstance(schema, dict, f"{path} schema must be an object")
            assert isinstance(schema, dict)
            self.assertTrue(schema, f"{path} must not admit arbitrary JSON")
            if schema.get("type") == "object":
                self.assertIs(
                    schema.get("additionalProperties"),
                    False,
                    f"{path} must reject unknown fields",
                )
                properties = schema.get("properties")
                required = schema.get("required")
                self.assertIsInstance(properties, dict, f"{path}.properties")
                self.assertIsInstance(required, list, f"{path}.required")
                assert isinstance(properties, dict)
                assert isinstance(required, list)
                self.assertEqual(
                    set(required),
                    set(properties),
                    f"{path} must require every first-release slot",
                )
                for field, child in properties.items():
                    assert_exact_schema(child, f"{path}.{field}")
            if "items" in schema:
                assert_exact_schema(schema["items"], f"{path}.items")
            for keyword in ("oneOf", "anyOf", "allOf"):
                if keyword not in schema:
                    continue
                branches = schema[keyword]
                self.assertIsInstance(branches, list, f"{path}.{keyword}")
                self.assertTrue(branches, f"{path}.{keyword} must not be empty")
                for index, branch in enumerate(branches):
                    assert_exact_schema(branch, f"{path}.{keyword}[{index}]")

        for name in names:
            schema = descriptors[name]["input_schema"]
            self.assertIs(schema.get("x-iroha-mcp-strict-body"), True)
            body = schema["properties"]["body"]
            assert_exact_schema(body, f"{name}.body")
            fee = body["properties"]["fee_payment"]
            payer_branches = fee.get("oneOf")
            self.assertEqual(
                [branch["properties"]["payer"]["const"] for branch in payer_branches],
                ["authority", "sponsor"],
            )

        for name in names[:2]:
            receipt_body = descriptors[name]["input_schema"]["properties"]["body"][
                "properties"
            ]["receipt"]["properties"]["body"]
            resource = receipt_body["properties"]["resource"]["properties"]
            self.assertEqual(
                resource["intent"]["properties"]["kind"]["const"],
                "account_alias",
            )
            for nullable in (
                resource["quote"],
                resource["instruction_index"],
                receipt_body["properties"]["acquisition"]["properties"][
                    "pricing_class_hint"
                ],
                receipt_body["properties"]["owner_auto_renew_instruction"],
            ):
                self.assertIn("null", {branch.get("type") for branch in nullable["oneOf"]})

    def test_explorer_list_descriptors_read_the_shared_feed_query(self) -> None:
        descriptors = {
            record["name"]: record for record in _parse_asset(self.asset)["descriptors"]
        }
        for name, path in EXPLORER_LIST_ROUTES.items():
            with self.subTest(name=name):
                record = descriptors[name]
                self.assertEqual((record["method"], record["path_template"]), ("GET", path))
                self.assertEqual(
                    EXPECTED_COLLECTION_SHAPES.get(name), ("history_get", None)
                )
                description = record["description"]
                for needle in (
                    f"`GET {path}`",
                    "Use filter, select, limit, cursor",
                    "Optional canonical target authentication",
                ):
                    self.assertIn(needle, description)
                self.assertNotIn("flat filters", description)

    def test_collection_descriptors_declare_only_their_query_shape(self) -> None:
        descriptors = {
            record["name"]: record for record in _parse_asset(self.asset)["descriptors"]
        }
        for name, (shape, path_key) in EXPECTED_COLLECTION_SHAPES.items():
            with self.subTest(name=name):
                record = descriptors[name]
                schema = record["input_schema"]
                self.assertEqual(schema.get(COLLECTION_QUERY_MARKER), shape)
                self.assertIs(schema.get("additionalProperties"), False)
                self.assertEqual(
                    record["method"], "POST" if shape.endswith("post") else "GET"
                )
                transport = {"headers", "accept"}
                if path_key is None:
                    self.assertNotIn("required", schema)
                    self.assertEqual(set(schema["properties"]), transport)
                else:
                    self.assertEqual(schema.get("required"), ["path"])
                    self.assertEqual(set(schema["properties"]), transport | {"path"})
                    path = schema["properties"]["path"]
                    self.assertEqual(path.get("required"), [path_key])
                    self.assertIs(path.get("additionalProperties"), False)
                for needle in ("Fields:", "Example:", "`next_cursor` as `cursor`"):
                    self.assertIn(needle, record["description"])
                self.assertEqual(
                    "newest first" in record["description"],
                    name in EXPECTED_NEWEST_FIRST_COLLECTIONS,
                )
                if name in (
                    "iroha.explorer.instructions.query",
                    "iroha.explorer.instructions.latest.query",
                    "iroha.instructions.list",
                ):
                    for field in ("box.wire_id", "box.framed_sha256", "box.instruction"):
                        self.assertIn(field, record["description"])
                    for retired in ("box.encoded", "box.json"):
                        self.assertNotIn(retired, record["description"])
                if name.startswith("iroha.explorer.") or name in EXPLORER_LIST_ROUTES:
                    # Block summaries are fixed-size rows: only the block feed pages 1,000.
                    maximum = (
                        "default limit 25, maximum 1,000"
                        if name in ("iroha.explorer.blocks.query", "iroha.blocks.list")
                        else "default limit 25, maximum 100"
                    )
                    for needle in ("Fixed bounded order:", maximum):
                        self.assertIn(needle, record["description"])
        for name, record in descriptors.items():
            if name not in EXPECTED_COLLECTION_SHAPES:
                self.assertNotIn(COLLECTION_QUERY_MARKER, record["input_schema"], name)

    def test_contract_artifacts_require_exact_dataspace_and_hash(self) -> None:
        descriptors = {record["name"]: record for record in _parse_asset(self.asset)["descriptors"]}
        for name, suffix in (("iroha.contracts.code.get", ""), ("iroha.contracts.code.bytes.get", "/bytes")):
            with self.subTest(name=name):
                record = descriptors[name]
                self.assertEqual(record["method"], "GET")
                self.assertEqual(record["effect"], "read")
                self.assertEqual(record["path_template"], "/v1/contracts/artifacts/{dataspace_id}/{code_hash}" + suffix)
                schema = record["input_schema"]
                self.assertEqual(schema["required"], ["path"])
                self.assertIs(schema["additionalProperties"], False)
                path = schema["properties"]["path"]
                self.assertEqual(path["required"], ["dataspace_id", "code_hash"])
                self.assertIs(path["additionalProperties"], False)
                self.assertEqual(path["properties"], {
                    "dataspace_id": {"type": "string", "pattern": "^(0|[1-9][0-9]{0,19})$"},
                    # A canonical Iroha hash always has its lowest bit set.
                    "code_hash": {"type": "string", "pattern": "^[0-9a-f]{63}[13579bdf]$"},
                })
        for old, new in (
            (b'/v1/contracts/artifacts/{dataspace_id}/{code_hash}', b'/v1/contracts/code/{code_hash}'),
            (b'"dataspace_id",', b''),
            (b'^(0|[1-9][0-9]{0,19})$', b'^[0-9]+$'),
            (b'^[0-9a-f]{63}[13579bdf]$', b'^[0-9a-f]{64}$'),
        ):
            with self.subTest(old=old):
                self.assertIn(old, self.asset)
                with self.assertRaises(GuardError):
                    validate(self.source, self.asset.replace(old, new, 1))

    def test_source_mutations_fail_closed(self) -> None:
        mutations = (
            (
                'iroha_account_history_query_tool => "iroha.accounts.history.query";',
                'iroha_account_history_query_tool => "iroha.accounts.transactions.query";',
            ),
            (
                'iroha_explorer_accounts_query_tool => "iroha.explorer.accounts.query";',
                '',
            ),
            (
                'MANUAL_STATIC_TOOL_ASSET_DESCRIPTOR_COUNT: usize = 78;',
                'MANUAL_STATIC_TOOL_ASSET_DESCRIPTOR_COUNT: usize = 60;',
            ),
            (
                'iroha_connect_ws_ticket_tool => "iroha.connect.ws.ticket";',
                'iroha_connect_ws_ticket_tool => "iroha.connect.session.create";',
            ),
            (
                '        descriptor.effect,',
                '        ToolEffect::Read,',
            ),
            (
                'include_bytes!("mcp/manual_tool_descriptors_v1.json")',
                'include_bytes!("mcp/manual_tool_descriptors_v2.json")',
            ),
            (
                '"Create a Sora VPN XOR escrow quote.',
                '"Alter a Sora VPN XOR escrow quote.',
            ),
            (
                'tools.push(iroha_connect_ws_ticket_tool());',
                'tools.push(iroha_connect_session_create_tool());',
            ),
        )
        for old, new in mutations:
            with self.subTest(old=old, new=new):
                self.assertIn(old, self.source)
                with self.assertRaises(GuardError):
                    validate(self.source.replace(old, new, 1), self.asset)

    def test_asset_mutations_fail_closed(self) -> None:
        mutations = (
            self.asset[:-1],
            self.asset.replace(b'"schema_version": 1', b'"schema_version": 2', 1),
            self.asset.replace(b'"effect": "read"', b'"effect": "write"', 1),
            self.asset.replace(b'"type": "object"', b'"type": "array" ', 1),
            self.asset.replace(b"box.wire_id", b"box.encoded", 1),
            self.asset.replace(b"box.instruction", b"box.json", 1),
        )
        for mutated in mutations:
            with self.subTest(digest=hashlib.sha256(mutated).hexdigest()):
                self.assertNotEqual(mutated, self.asset)
                with self.assertRaises(GuardError):
                    validate(self.source, mutated)

    def test_pipeline_builders_bind_the_current_canonical_route_owner(self) -> None:
        for function, route in (
            ("iroha_queries_submit_tool", "QUERY"),
            ("iroha_transactions_submit_tool", "TRANSACTION"),
            ("iroha_transactions_submit_and_wait_tool", "TRANSACTION"),
        ):
            with self.subTest(function=function):
                builder = _extract_direct_builder(self.source, function)
                current = f"iroha_torii_shared::route_catalog::pipeline::{route}"
                self.assertIn(current, builder)
                self.assertNotIn("iroha_torii_shared::uri::", builder)
                for replacement in (
                    "iroha_torii_shared::uri::" + route,
                    "iroha_torii_shared::route_catalog::pipeline::"
                    + ("TRANSACTION" if route == "QUERY" else "QUERY"),
                ):
                    changed = builder.replace(current, replacement, 1)
                    self.assertNotEqual(changed, builder)
                    with self.assertRaises(GuardError):
                        validate(self.source.replace(builder, changed, 1), self.asset)


if __name__ == "__main__":
    unittest.main()
