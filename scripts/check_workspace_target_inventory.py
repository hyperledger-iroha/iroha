#!/usr/bin/env python3
"""Guard the binaries selected by an ordinary workspace build.

The check joins locked Cargo target declarations to the workspace's normal
and build dependency features and compares them with the shipping inventory.
It also pins the exact declared binary owners and count so generators, probes,
benchmarks, and evidence tools cannot silently disappear or be replaced behind explicit
non-default features such as ``dev-tools``.
"""

from __future__ import annotations

import argparse
import json
import subprocess
from pathlib import Path
from typing import Any


EXPECTED_DEFAULT_BINS = frozenset(
    {
        ("iroha_cli", "iroha"),
        # Explicit operator provisioning; serving startup opens an existing journal only.
        ("iroha_core", "kagemusha_enrollment_journal_init"),
        ("iroha_kagami", "kagami"),
        ("iroha_monitor", "iroha_monitor"),
        ("iroha_python_rs", "iroha_privacy_wallet_worker"),
        ("iroha_torii", "attachment_sanitizer"),
        ("irohad", "iroha3d"),
        ("irohad", "iroha3d_taira"),
        ("irohad", "sorafs_governance_dag"),
        ("irohad", "taira_bootle_lantern_broker"),
        ("kotodama_toolchain", "koto"),
        ("izanami", "izanami"),
        ("mochi-ui", "mochi"),
        ("musubi", "musubi"),
        ("sora-vpn-backend", "sora-vpn-backend"),
        ("sora-vpn-helper", "sora-vpn-controller"),
        ("soradns-resolver", "soradns-resolver"),
        ("sorafs_car", "sorafs_fetch"),
        ("sorafs_car", "sorafs_manifest_builder"),
        ("sorafs_node", "sorafs-node"),
        ("sorafs_orchestrator", "sorafs_cli"),
        ("soranet-puzzle-service", "soranet-puzzle-service"),
        ("soranet-relay", "directory"),
        ("soranet-relay", "soranet-relay"),
    }
)
# The isolated Kaigi worker needs both opt-ins, even when either alone
# would keep it out of the shipping set.
LOOPBACK_WORKER = ("soranet-relay", "soranet-relay-loopback")
LOOPBACK_FEATURES = frozenset({"dev-tools", "loopback-testing"})

# Operator commands, generators, probes and evidence tools retain explicit ownership.
EXPECTED_DECLARED_BINS = EXPECTED_DEFAULT_BINS | frozenset(
    {
        ("build-support", "clippy-inventory"),
        ("build-support", "sumeragi_baseline_report"),
        ("build-support", "sumeragi_da_report"),
        ("connect_norito_bridge", "soracloud_request_signer"),
        ("connect_norito_bridge", "swift_parity_regen"),
        ("fastpq_prover", "fastpq_cuda_bench"),
        ("fastpq_prover", "fastpq_fixture_rebind"),
        ("fastpq_prover", "fastpq_json"),
        ("fastpq_prover", "fastpq_metal_bench"),
        ("integration_tests", "refresh_nexus_streaming_fixtures"),
        ("integration_tests", "sorafs-gateway-fixtures"),
        ("iroha_adoption_import", "taira-checkpoint-check"),
        ("iroha_adoption_import", "taira-cut-run"),
        ("iroha_adoption_import", "taira-cut-transactions"),
        ("iroha_adoption_import", "taira-observe-boundary"),
        ("iroha_adoption_import", "taira-proof-export"),
        ("iroha_adoption_import", "taira-replay-parliament"),
        ("iroha_adoption_import", "taira-review-manifests"),
        ("iroha_adoption_import", "taira-review-runtime"),
        ("iroha_adoption_import", "taira-seat-sign"),
        ("iroha_adoption_import", "taira-verify-history"),
        ("iroha_adoption_import", "taira-verify-snapshot"),
        ("iroha_cli", "account_literal_reencode"),
        ("iroha_cli", "gov_instruction"),
        ("iroha_cli", "iroha-stock"),
        ("iroha_cli", "taira_fee_sponsor_program"),
        ("iroha_cli", "taira_stock_race_fees"),
        ("iroha_core", "fastpq_fixture_capture"),
        # Read-only governance preflights run from a source checkout, never shipped.
        ("iroha_core", "ironwood_activation_preflight"),
        ("iroha_core", "privacy_exact12_action_driver"),
        ("iroha_core", "trigger_lifecycle_preflight"),
        ("iroha_core", "validation_fee_rewards_evidence_verify"),
        ("iroha_core_zk", "kagemusha_wallet_artifacts"),
        ("iroha_crypto", "gost_perf_check"),
        ("iroha_crypto", "sm_perf_check"),
        ("iroha_crypto", "soranet_handshake_check"),
        ("iroha_data_model", "axt_fixtures"),
        ("iroha_data_model", "cancel_asset_lock_fixtures"),
        ("iroha_data_model", "musubi_fixtures"),
        ("iroha_data_model", "privacy_exact12_fixtures"),
        ("iroha_genesis", "account_literal"),
        ("iroha_genesis", "genesis_dump"),
        ("iroha_genesis", "genesis_inspect"),
        ("iroha_genesis", "genesis_resign"),
        ("iroha_kagami", "iroha_authenticated_tool_controller"),
        ("iroha_kaigi_route", "kaigi-hub"),
        ("iroha_native_source_delivery", "iroha_native_source_delivery"),
        ("iroha_release_bundle", "iroha_release_bundle"),
        ("iroha_test_network", "taira_beacon_bootstrap"),
        ("iroha_torii", "iroha-taira-connect"),
        ("iroha_torii", "iroha-verify-iso-native-payment"),
        ("irohad", "iroha3d_pq"),
        ("irohad", "iroha_test_amx_crash"),
        ("irohad", "iroha_test_runtime_provider_broker"),
        ("irohad", "sorafs_external_software_signer"),
        ("ivm", "gas_probe"),
        ("ivm", "gen_abi_hash_doc"),
        ("ivm", "gen_header_doc"),
        ("ivm", "gen_pointer_types_doc"),
        ("ivm", "gen_proof_coverage_inventory"),
        ("ivm", "gen_syscalls_doc"),
        ("ivm", "ivm_fixture_export"),
        ("ivm", "ivm_prebuild"),
        ("ivm", "ivm_predecoder_export"),
        ("ivm_artifact_admission", "ivm_artifact_admit"),
        ("kotlin-fixture-gen", "kotlin-fixture-gen"),
        ("kotodama_toolchain", "dump_program"),
        ("norito", "norito_regen_goldens"),
        ("norito_codegen_exporter", "norito-schema-inventory"),
        ("norito_codegen_exporter", "norito_codegen_exporter"),
        ("oss-scanner-build-features", "oss-scanner-build-features"),
        ("soradns-resolver", "soradns_transparency_report"),
        ("soradns-resolver", "soradns_transparency_tail"),
        ("sorafs_car", "da_reconstruct"),
        ("sorafs_car", "provider_admission_fixtures"),
        ("sorafs_car", "sorafs_chunk_store"),
        ("sorafs_car", "sorafs_manifest_chunk_store"),
        ("sorafs_car", "sorafs_provider_advert"),
        ("sorafs_car", "soranet_trustless_verifier"),
        ("sorafs_car", "taikai_car"),
        ("sorafs_chunker", "export_vectors"),
        ("sorafs_chunker", "sorafs_chunk_digest"),
        ("sorafs_chunker", "sorafs_chunk_dump"),
        ("sorafs_manifest", "generate_hedging_fixtures"),
        ("sorafs_manifest", "generate_orderbook_fixtures"),
        ("sorafs_manifest", "generate_pdp_fixtures"),
        ("sorafs_manifest", "generate_por_fixtures"),
        ("sorafs_manifest", "generate_replication_order_fixture"),
        ("sorafs_orchestrator", "taikai_viewer"),
        ("soranet-handshake-harness", "soranet-handshake-harness"),
        ("soranet-relay", "soranet-popctl"),
        LOOPBACK_WORKER,
        ("soranet-relay", "soranet_admission_token"),
        ("soranet-relay", "soranet_vpn_settlement"),
        ("telemetry-schema-diff", "telemetry-schema-diff"),
        ("xtask", "compute_gateway"),
        ("xtask", "control-plane-mock"),
        ("xtask", "torii-mock-harness"),
        ("xtask", "xtask"),
    }
)

FORBIDDEN_COMPATIBILITY_BINS = frozenset(
    {"iroha2", "iroha2d", "iroha3", "iroha_cli", "irohad"}
)
# Ceiling on the shipping set: raising it is a reviewed release decision.
MAX_DEFAULT_BIN_COUNT = 24
EXPECTED_DECLARED_BIN_COUNT = len(EXPECTED_DECLARED_BINS)


def load_metadata(root: Path) -> dict[str, Any]:
    """Load workspace targets with the features selected by an ordinary build."""

    result = subprocess.run(
        ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"],
        cwd=root,
        check=True,
        text=True,
        stdout=subprocess.PIPE,
    )
    metadata = json.loads(result.stdout)
    # Cargo metadata unifies dev-dependency features, including Torii's test
    # fixtures. Ask Cargo for the ordinary graph across all supported targets.
    tree = subprocess.run(
        [
            "cargo", "tree", "--locked", "--workspace", "--target", "all",
            "--edges", "normal,build", "--depth", "0", "--no-dedupe",
            "--prefix", "none", "--format", "{p}\t{f}", "--color", "never",
        ],
        cwd=root,
        check=True,
        text=True,
        stdout=subprocess.PIPE,
    )
    metadata["resolve"] = {"nodes": workspace_feature_nodes(metadata, tree.stdout)}
    return metadata


def workspace_feature_nodes(metadata: dict[str, Any], tree: str) -> list[dict[str, Any]]:
    """Join Cargo roots to workspace IDs and include both host and target features."""
    packages = {
        (package["name"], "v" + package["version"]): package["id"]
        for package in metadata["packages"]
    }
    enabled: dict[str, set[str]] = {}
    for line in tree.splitlines():
        if not line:
            continue
        label, separator, members = line.partition("\t")
        key = tuple(label.split(maxsplit=2)[:2])
        if not separator or key not in packages:
            raise ValueError(f"unexpected Cargo workspace root: {line!r}")
        # A package can occur as both a build dependency and a target.
        enabled.setdefault(packages[key], set()).update(filter(None, members.split(",")))
    if enabled.keys() != set(metadata["workspace_members"]):
        raise ValueError("Cargo tree did not cover the complete workspace")
    return [{"id": key, "features": sorted(features)} for key, features in enabled.items()]


def resolved_default_bins(metadata: dict[str, Any]) -> set[tuple[str, str]]:
    """Return workspace binaries enabled by the resolved default feature graph."""

    workspace_members = set(metadata["workspace_members"])
    resolved_features = {
        node["id"]: set(node.get("features", ()))
        for node in metadata["resolve"]["nodes"]
    }
    enabled: set[tuple[str, str]] = set()
    for package in metadata["packages"]:
        package_id = package["id"]
        if package_id not in workspace_members:
            continue
        features = resolved_features.get(package_id, set())
        for target in package["targets"]:
            if "bin" not in target["kind"]:
                continue
            required = set(target.get("required-features") or ())
            if required <= features:
                enabled.add((package["name"], target["name"]))
    return enabled


def all_workspace_bins(metadata: dict[str, Any]) -> set[tuple[str, str]]:
    """Return every binary target declared by workspace packages."""

    workspace_members = set(metadata["workspace_members"])
    return {
        (package["name"], target["name"])
        for package in metadata["packages"]
        if package["id"] in workspace_members
        for target in package["targets"]
        if "bin" in target["kind"]
    }


def check_metadata(metadata: dict[str, Any]) -> list[str]:
    """Return deterministic target-inventory violations."""

    errors: list[str] = []
    actual = resolved_default_bins(metadata)
    missing = sorted(EXPECTED_DEFAULT_BINS - actual)
    unexpected = sorted(actual - EXPECTED_DEFAULT_BINS)
    if missing:
        errors.append(f"shipping binaries no longer enabled by default: {missing!r}")
    if unexpected:
        errors.append(f"non-shipping binaries enabled by default: {unexpected!r}")
    if len(actual) > MAX_DEFAULT_BIN_COUNT:
        errors.append(
            f"default binary count {len(actual)} exceeds {MAX_DEFAULT_BIN_COUNT}"
        )

    declared = all_workspace_bins(metadata)
    missing_declared = sorted(EXPECTED_DECLARED_BINS - declared)
    unexpected_declared = sorted(declared - EXPECTED_DECLARED_BINS)
    if missing_declared:
        errors.append(f"reviewed binary owners are no longer declared: {missing_declared!r}")
    if unexpected_declared:
        errors.append(f"unreviewed binary owners are declared: {unexpected_declared!r}")
    if len(declared) != EXPECTED_DECLARED_BIN_COUNT:
        errors.append(
            f"declared binary count {len(declared)} differs from the expected "
            f"{EXPECTED_DECLARED_BIN_COUNT} in the reviewed first-release inventory"
        )

    for package in metadata["packages"]:
        if package["name"] != LOOPBACK_WORKER[0] or package["id"] not in metadata["workspace_members"]:
            continue
        for target in package["targets"]:
            if "bin" in target["kind"] and target["name"] == LOOPBACK_WORKER[1]:
                if set(target.get("required-features") or ()) != LOOPBACK_FEATURES:
                    errors.append(
                        f"{LOOPBACK_WORKER!r} requires both dev-tools and loopback-testing exclusively"
                    )

    forbidden = sorted(
        target
        for target in declared
        if target[1] in FORBIDDEN_COMPATIBILITY_BINS
    )
    if forbidden:
        errors.append(f"retired compatibility binaries are declared: {forbidden!r}")
    return errors


def main() -> int:
    """Run the workspace target-inventory guard."""

    parser = argparse.ArgumentParser(
        description="Reject non-shipping default binaries and retired aliases."
    )
    parser.add_argument(
        "--root",
        type=Path,
        default=Path(__file__).resolve().parents[1],
        help="repository root containing Cargo.toml (default: inferred)",
    )
    args = parser.parse_args()

    errors = check_metadata(load_metadata(args.root.resolve()))
    if errors:
        print("Workspace target inventory violations:")
        for error in errors:
            print(f"  - {error}")
        return 1

    print(
        "Workspace target inventory passed: "
        f"{len(EXPECTED_DEFAULT_BINS)} default binaries, "
        f"{EXPECTED_DECLARED_BIN_COUNT} total declared binaries"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
