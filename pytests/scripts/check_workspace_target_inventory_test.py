"""Tests for the ordinary-workspace target inventory guard."""

from __future__ import annotations

import copy
import importlib.util
from pathlib import Path

import pytest

try:
    import tomllib
except ModuleNotFoundError:  # pragma: no cover - Python 3.10 compatibility
    import tomli as tomllib


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts" / "check_workspace_target_inventory.py"
SPEC = importlib.util.spec_from_file_location("check_workspace_target_inventory", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
TARGET_INVENTORY = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(TARGET_INVENTORY)

# Pin the default ceiling independently of the implementation.
DEFAULTS = 24
# The reviewed owner set fixes the declared count.
DECLARED = TARGET_INVENTORY.EXPECTED_DECLARED_BIN_COUNT


def test_repository_target_inventory() -> None:
    metadata = TARGET_INVENTORY.load_metadata(ROOT)

    assert TARGET_INVENTORY.check_metadata(metadata) == []


def test_iroha_rustdoc_preserves_both_public_libraries() -> None:
    """Reserve doc/iroha for the client and doc/iroha_cli for the CLI implementation."""
    client = tomllib.loads((ROOT / "crates/iroha/Cargo.toml").read_text())
    cli = ROOT / "crates/iroha_cli"
    implementation = tomllib.loads((cli / "Cargo.toml").read_text())
    executables = tomllib.loads((cli / "bins/Cargo.toml").read_text())
    assert client["package"]["name"] == "iroha"
    assert client.get("lib", {}).get("name", "iroha") == "iroha"
    assert client.get("lib", {}).get("doc", True)
    assert implementation["lib"]["name"] == "iroha_cli"
    assert implementation["lib"].get("doc", True)

    launcher, = (target for target in executables["bin"] if target["name"] == "iroha")
    assert launcher.get("doc", True) is False
    assert launcher.get("test", True) is True
    assert launcher["required-features"] == ["cli"]
    # Any new API or example in the entry point requires a fresh documentation decision.
    assert (cli / "bins" / launcher["path"]).read_text().split() == (
        "//! Iroha client CLI executable.\n"
        "fn main() -> std::process::ExitCode { "
        "iroha_cli::main_entry(iroha_core::compiled_build_metadata!()) }"
    ).split()


def test_kaigi_hub_keeps_its_declared_owner_behind_hub_cli() -> None:
    metadata = TARGET_INVENTORY.load_metadata(ROOT)
    owner = ("iroha_kaigi_route", "kaigi-hub")
    assert owner in TARGET_INVENTORY.EXPECTED_DECLARED_BINS
    defaults = TARGET_INVENTORY.resolved_default_bins(metadata)
    assert owner not in defaults

    # A replacement behind the same feature evades both count checks.
    package = next(p for p in metadata["packages"] if p["name"] == owner[0])
    binary = next(t for t in package["targets"] if t["name"] == owner[1])
    assert binary["required-features"] == ["hub-cli"]
    binary["name"] = "unreviewed-hub"
    assert TARGET_INVENTORY.resolved_default_bins(metadata) == defaults
    assert len(TARGET_INVENTORY.all_workspace_bins(metadata)) == DECLARED
    errors = TARGET_INVENTORY.check_metadata(metadata)
    assert any("reviewed binary owners are no longer declared" in e and repr(owner) in e for e in errors)
    assert any("unreviewed binary owners are declared" in e and "unreviewed-hub" in e for e in errors)


def test_kaigi_loopback_worker_requires_both_qualification_features() -> None:
    """Neither opt-in by itself may build the isolated relay worker."""
    metadata = TARGET_INVENTORY.load_metadata(ROOT)
    owner = ("soranet-relay", "soranet-relay-loopback")
    package = next(p for p in metadata["packages"] if p["name"] == owner[0])
    worker = next(t for t in package["targets"] if t["name"] == owner[1])
    node = next(n for n in metadata["resolve"]["nodes"] if n["id"] == package["id"])
    features = {"loopback-testing", "dev-tools"}
    assert not features.intersection(node["features"])
    assert set(worker["required-features"]) == features
    assert Path(worker["src_path"]) == ROOT / "tools/soranet-relay/src/bin/soranet-relay-loopback.rs"
    assert owner not in TARGET_INVENTORY.resolved_default_bins(metadata)
    assert owner in TARGET_INVENTORY.EXPECTED_DECLARED_BINS
    assert TARGET_INVENTORY.check_metadata(metadata) == []

    # The owner, declared count and default set all survive a lost prerequisite.
    for remaining in sorted(features):
        worker["required-features"] = [remaining]
        assert TARGET_INVENTORY.resolved_default_bins(metadata) == TARGET_INVENTORY.EXPECTED_DEFAULT_BINS
        errors = TARGET_INVENTORY.check_metadata(metadata)
        assert any("requires both" in error and repr(owner) in error for error in errors)

    # dev-tools also selects three other relay utilities.
    worker["required-features"] = sorted(features)
    original = node["features"]
    for feature in sorted(features):
        node["features"] = [*original, feature]
        assert owner not in TARGET_INVENTORY.resolved_default_bins(metadata)
    node["features"] = [*original, *sorted(features)]
    added = {
        owner,
        ("soranet-relay", "soranet-popctl"),
        ("soranet-relay", "soranet_admission_token"),
        ("soranet-relay", "soranet_vpn_settlement"),
    }
    assert TARGET_INVENTORY.resolved_default_bins(metadata) == TARGET_INVENTORY.EXPECTED_DEFAULT_BINS | added
    errors = TARGET_INVENTORY.check_metadata(metadata)
    for binary in added:
        assert any("non-shipping binaries enabled by default" in e and repr(binary) in e for e in errors)
    assert any(f"default binary count {DEFAULTS + 4} exceeds {DEFAULTS}" in e for e in errors)


def test_operator_and_adoption_tools_require_their_own_build_selection() -> None:
    metadata = TARGET_INVENTORY.load_metadata(ROOT)
    defaults = TARGET_INVENTORY.resolved_default_bins(metadata)
    packages = {p["name"]: p for p in metadata["packages"] if p["id"] in metadata["workspace_members"]}
    for owner, feature, requires, binaries in (
        ("irohad", "pq-launcher-bin", ["daemon"], {"iroha3d_pq"}),
        ("iroha_cli", "stock-operator-bin", ["cli"], {"iroha-stock"}),
        ("iroha_kaigi_route", "hub-cli", ["dep:clap", "dep:tracing-subscriber"], {"kaigi-hub"}),
        ("iroha_torii", "taira-connect-bin", ["connect"], {"iroha-taira-connect"}),
        ("iroha_adoption_import", "adoption-tools", [], {
            "taira-checkpoint-check", "taira-observe-boundary", "taira-proof-export", "taira-replay-parliament",
            "taira-review-manifests", "taira-verify-history", "taira-verify-snapshot",
        }),
        ("iroha_adoption_import", "native-successor", [
            "adoption-tools", "dep:base64", "dep:iroha_core", "dep:iroha_core_privacy",
            "dep:ivm_abi", "dep:ivm_artifact_admission",
        ], {"taira-cut-transactions", "taira-review-runtime"}),
        ("iroha_adoption_import", "seat-sign", [
            "adoption-tools", "dep:iroha_config", "dep:iroha_config_base", "dep:rustix",
        ], {"taira-seat-sign"}),
        ("iroha_adoption_import", "cut-run", [
            "native-successor", "dep:iroha_config", "dep:iroha_config_base", "dep:iroha_futures",
            "dep:iroha_p2p", "dep:rustix", "dep:tempfile", "dep:tokio", "dep:tracing-subscriber",
            "iroha_core/taira-cut", "rustix/fs",
        ], {"taira-cut-run"}),
    ):
        package = packages[owner]
        assert package["features"][feature] == requires
        declared = {
            target["name"] for target in package["targets"]
            if "bin" in target["kind"] and target.get("required-features") == [feature]
        }
        assert declared == binaries
        selected = {(owner, name) for name in binaries}
        assert selected <= TARGET_INVENTORY.EXPECTED_DECLARED_BINS
        assert selected.isdisjoint(defaults)
        node = next(row for row in metadata["resolve"]["nodes"] if row["id"] == package["id"])
        node["features"].append(feature)
        try:
            assert TARGET_INVENTORY.resolved_default_bins(metadata) == defaults | selected
            errors = TARGET_INVENTORY.check_metadata(metadata)
            assert any(
                "non-shipping binaries enabled by default" in error
                and all(repr(pair) in error for pair in selected)
                for error in errors
            )
        finally:
            node["features"].pop()


def test_workspace_feature_nodes_include_host_and_target_and_reject_incomplete_trees() -> None:
    metadata = {
        "workspace_members": ["a", "b"],
        "packages": [
            {"id": "a", "name": "one", "version": "1.0.0"},
            {"id": "b", "name": "two", "version": "2.0.0"},
        ],
    }
    tree = "one v1.0.0 (/a path)\tdefault\n\none v1.0.0 (/a path)\tbuild,default\n"
    complete = tree + "two v2.0.0 (/two)\t\n"
    assert TARGET_INVENTORY.workspace_feature_nodes(metadata, complete) == [
        {"id": "a", "features": ["build", "default"]},
        {"id": "b", "features": []},
    ]
    for invalid in (tree, complete.replace("v2", "v3"), complete.replace("\t", " ")):
        with pytest.raises(ValueError):
            TARGET_INVENTORY.workspace_feature_nodes(metadata, invalid)


def test_musubi_fixture_owner_is_declared_but_never_default() -> None:
    metadata = TARGET_INVENTORY.load_metadata(ROOT)
    target = ("iroha_data_model", "musubi_fixtures")

    assert TARGET_INVENTORY.EXPECTED_DECLARED_BIN_COUNT == len(TARGET_INVENTORY.EXPECTED_DECLARED_BINS)
    assert target in TARGET_INVENTORY.all_workspace_bins(metadata)
    assert target not in TARGET_INVENTORY.resolved_default_bins(metadata)


def test_iso_payment_verifier_is_available_to_operators_and_notary_tests() -> None:
    metadata = TARGET_INVENTORY.load_metadata(ROOT)
    owner = ("iroha_torii", "iroha-verify-iso-native-payment")
    package = next(package for package in metadata["packages"] if package["name"] == owner[0])
    binary = next(target for target in package["targets"] if target["name"] == owner[1])
    feature = "iso-native-payment-verifier"

    assert binary["required-features"] == [feature]
    assert package["features"][feature] == []
    assert feature in package["features"]["test-fixtures"]
    assert owner not in TARGET_INVENTORY.resolved_default_bins(metadata)
    node = next(row for row in metadata["resolve"]["nodes"] if row["id"] == package["id"])
    assert "test-fixtures" not in node["features"]
    node["features"].append(feature)
    errors = TARGET_INVENTORY.check_metadata(metadata)
    assert any("non-shipping binaries enabled by default" in e and repr(owner) in e for e in errors)
    assert any(f"default binary count {DEFAULTS + 1} exceeds {DEFAULTS}" in e for e in errors)


def test_external_software_signer_is_declared_but_never_default() -> None:
    metadata = TARGET_INVENTORY.load_metadata(ROOT)
    target = ("irohad", "sorafs_external_software_signer")

    assert target in TARGET_INVENTORY.all_workspace_bins(metadata)
    assert target not in TARGET_INVENTORY.resolved_default_bins(metadata)


def test_native_amx_crash_launcher_requires_explicit_disposable_selection() -> None:
    metadata = TARGET_INVENTORY.load_metadata(ROOT)
    owner = ("irohad", "iroha_test_amx_crash")
    package = next(row for row in metadata["packages"] if row["name"] == owner[0])
    target = next(row for row in package["targets"] if row["name"] == owner[1])
    assert target["required-features"] == ["test-network-disposable-broker"]
    assert owner in TARGET_INVENTORY.EXPECTED_DECLARED_BINS
    assert owner not in TARGET_INVENTORY.resolved_default_bins(metadata)
    launcher = Path(target["src_path"])
    assert launcher == ROOT / "crates/irohad/bins/src/bin/iroha_test_amx_crash.rs"
    assert "install_test_amx_crash" in launcher.read_text()
    for name in ("iroha3d.rs", "iroha3d_taira.rs"):
        stock = launcher.with_name(name).read_text()
        assert "install_test_amx_crash" not in stock
        assert "IROHA_TEST_AMX_CRASH_" not in stock
    target["required-features"] = []
    errors = TARGET_INVENTORY.check_metadata(metadata)
    assert any("non-shipping binaries enabled by default" in e and repr(owner) in e for e in errors)


def test_disposable_beacon_conductor_requires_explicit_dev_tools_opt_in() -> None:
    metadata = TARGET_INVENTORY.load_metadata(ROOT)
    owner = ("iroha_test_network", "taira_beacon_bootstrap")
    package = next(row for row in metadata["packages"] if row["name"] == owner[0])
    target = next(row for row in package["targets"] if row["name"] == owner[1])
    manifest = tomllib.loads(
        (ROOT / "crates/iroha_test_network/Cargo.toml").read_text(encoding="utf-8")
    )
    declared = next(row for row in manifest["bin"] if row["name"] == owner[1])
    assert manifest["features"]["default"] == []
    assert manifest["features"]["dev-tools"] == []
    assert declared["path"] == "src/bin/taira_beacon_bootstrap.rs"
    assert declared["required-features"] == target["required-features"] == ["dev-tools"]
    assert owner in TARGET_INVENTORY.all_workspace_bins(metadata)
    assert owner not in TARGET_INVENTORY.resolved_default_bins(metadata)
    assert len(TARGET_INVENTORY.resolved_default_bins(metadata)) == DEFAULTS


@pytest.mark.parametrize("mutation", ("missing", "replaced", "ungated", "default-feature"))
def test_disposable_beacon_conductor_cannot_escape_its_development_inventory(
    mutation: str,
) -> None:
    metadata = TARGET_INVENTORY.load_metadata(ROOT)
    modified = copy.deepcopy(metadata)
    owner = ("iroha_test_network", "taira_beacon_bootstrap")
    package = next(row for row in modified["packages"] if row["name"] == owner[0])
    target = next(row for row in package["targets"] if row["name"] == owner[1])
    if mutation == "missing":
        package["targets"].remove(target)
    elif mutation == "replaced":
        target["name"] = "unreviewed_beacon_conductor"
    elif mutation == "ungated":
        target["required-features"] = []
    else:
        node = next(row for row in modified["resolve"]["nodes"] if row["id"] == package["id"])
        node["features"].append("dev-tools")
    errors = TARGET_INVENTORY.check_metadata(modified)
    assert errors
    if mutation in ("missing", "replaced"):
        assert any("reviewed binary owners are no longer declared" in e and repr(owner) in e
                   for e in errors)
        assert TARGET_INVENTORY.resolved_default_bins(modified) == (
            TARGET_INVENTORY.resolved_default_bins(metadata)
        )
        if mutation == "missing":
            assert any(f"declared binary count {DECLARED - 1} differs from the expected {DECLARED}" in e for e in errors)
        else:
            assert len(TARGET_INVENTORY.all_workspace_bins(modified)) == DECLARED
            assert any("unreviewed binary owners are declared" in e for e in errors)
            assert not any("declared binary count" in e for e in errors)
    else:
        assert TARGET_INVENTORY.all_workspace_bins(modified) == (
            TARGET_INVENTORY.all_workspace_bins(metadata)
        )
        assert any("non-shipping binaries enabled by default" in e and repr(owner) in e
                   for e in errors)
        assert len(TARGET_INVENTORY.resolved_default_bins(modified)) == DEFAULTS + 1
        assert any(f"default binary count {DEFAULTS + 1} exceeds {DEFAULTS}" in e for e in errors)
        assert not any("declared binary count" in e for e in errors)


def test_external_software_signer_requires_explicit_release_opt_in() -> None:
    manifest = tomllib.loads(
        (ROOT / "crates" / "irohad" / "bins" / "Cargo.toml").read_text(encoding="utf-8")
    )
    marker = "external-software-signer-bin"
    signer = next(
        target
        for target in manifest["bin"]
        if target["name"] == "sorafs_external_software_signer"
    )

    assert manifest["features"][marker] == ["daemon"]
    assert marker not in manifest["features"]["default"]
    assert signer["required-features"] == [marker]

    caller_markers = {
        "scripts/build_canonical_binaries.sh": (
            'daemon_features="irohad/external-software-signer-bin,iroha_cli/cli"'
        ),
        "ci/check_sorafs_cli_release.sh": "--features external-software-signer-bin",
        ".github/workflows/sorafs-cli-release.yml": (
            "--features external-software-signer-bin"
        ),
        "Dockerfile": 'ARG FEATURES="external-software-signer-bin"',
    }
    for relative, expected in caller_markers.items():
        assert expected in (ROOT / relative).read_text(encoding="utf-8")

    # The bundle packages authenticated prebuilt artifacts; it verifies their
    # explicit signer feature instead of launching its own Cargo build.
    bundle = (ROOT / "scripts/build_release_bundle.sh").read_text(encoding="utf-8")
    for expected in (
        'provenance_features+=",irohad/external-software-signer-bin"',
        'provenance_features="irohad/external-software-signer-bin"',
        '"$repo_root/scripts/verify_release_prebuilt_provenance.py"',
        '--features "$provenance_features"',
    ):
        assert expected in bundle


def test_parliament_lifecycle_qualification_uses_the_explicit_parliament_boundary() -> None:
    manifest = tomllib.loads(
        (ROOT / "integration_tests" / "Cargo.toml").read_text(encoding="utf-8")
    )
    target = next(
        target
        for target in manifest["test"]
        if target["name"] == "sora_parliament_lifecycle_smoke"
    )
    assert target["path"] == "tests/sora_parliament_lifecycle_smoke.rs"
    assert target["required-features"] == ["parliament-test-signers"]
    assert "parliament-test-signers" not in manifest["features"]["default"]
    assert all(
        target["name"] != "sora_parliament_lifecycle_smoke"
        for target in manifest["bin"]
    )
    assert all(
        target["name"] != "sorafs_publication_governance"
        for target in manifest["test"]
    )
    core_api = (ROOT / "integration_tests/tests/core_api.rs").read_text(encoding="utf-8")
    assert "mod sorafs_publication;" in core_api


def test_rejects_default_tool_and_retired_alias() -> None:
    metadata = TARGET_INVENTORY.load_metadata(ROOT)
    modified = copy.deepcopy(metadata)
    package = next(
        package for package in modified["packages"] if package["name"] == "iroha_cli"
    )
    package["targets"].extend(
        [
            {
                "kind": ["bin"],
                "name": "fixture_refresher",
                "required-features": [],
            },
            {
                "kind": ["bin"],
                "name": "iroha3",
                "required-features": ["dev-tools"],
            },
        ]
    )

    errors = TARGET_INVENTORY.check_metadata(modified)

    assert any("non-shipping binaries enabled by default" in error for error in errors)
    assert any("declared binary count" in error for error in errors)
    assert any("retired compatibility binaries are declared" in error for error in errors)


def test_rejects_removed_developer_tool() -> None:
    metadata = TARGET_INVENTORY.load_metadata(ROOT)
    modified = copy.deepcopy(metadata)
    package = next(
        package for package in modified["packages"] if package["name"] == "ivm"
    )
    package["targets"] = [
        target
        for target in package["targets"]
        if target["name"] != "ivm_fixture_export"
    ]

    errors = TARGET_INVENTORY.check_metadata(modified)

    assert any("declared binary count" in error for error in errors)


def test_rejects_retired_irohad_daemon_alias() -> None:
    metadata = TARGET_INVENTORY.load_metadata(ROOT)
    modified = copy.deepcopy(metadata)
    package = next(
        package for package in modified["packages"] if package["name"] == "irohad"
    )
    daemon = next(target for target in package["targets"] if target["name"] == "iroha3d")
    daemon["name"] = "irohad"

    errors = TARGET_INVENTORY.check_metadata(modified)

    assert any("shipping binaries no longer enabled by default" in error for error in errors)
    assert any("non-shipping binaries enabled by default" in error for error in errors)
    assert any("retired compatibility binaries are declared" in error for error in errors)


def test_reviewed_inventory_preserves_the_existing_default_ceiling() -> None:
    assert TARGET_INVENTORY.MAX_DEFAULT_BIN_COUNT == DEFAULTS
    assert len(TARGET_INVENTORY.EXPECTED_DEFAULT_BINS) == DEFAULTS
    assert len(TARGET_INVENTORY.EXPECTED_DECLARED_BINS) == DECLARED
    assert TARGET_INVENTORY.EXPECTED_DEFAULT_BINS <= TARGET_INVENTORY.EXPECTED_DECLARED_BINS


def test_taira_custody_launcher_is_an_explicit_shipping_owner() -> None:
    metadata = TARGET_INVENTORY.load_metadata(ROOT)
    target = ("irohad", "iroha3d_taira")
    assert target in TARGET_INVENTORY.all_workspace_bins(metadata)
    assert target in TARGET_INVENTORY.resolved_default_bins(metadata)
    manifest = tomllib.loads((ROOT / "crates/irohad/bins/Cargo.toml").read_text())
    launcher = next(row for row in manifest["bin"] if row["name"] == target[1])
    assert launcher["path"] == "src/bin/iroha3d_taira.rs"
    assert launcher["required-features"] == ["daemon"]
    assert "daemon" in manifest["features"]["default"]
    assert "irohad::taira_runtime_signer::main_entry(iroha_core::compiled_build_metadata!());" in (
        ROOT / "crates/irohad/bins/src/bin/iroha3d_taira.rs"
    ).read_text()


def test_validator_capability_has_only_the_canonical_iroha_binary() -> None:
    metadata = TARGET_INVENTORY.load_metadata(ROOT)
    assert ("sorafs_manifest", "sorafs-validate") not in (
        TARGET_INVENTORY.all_workspace_bins(metadata)
    )
    assert ("iroha_cli", "iroha") in TARGET_INVENTORY.resolved_default_bins(metadata)


def test_rejects_developer_owner_replacement_at_unchanged_count() -> None:
    metadata = TARGET_INVENTORY.load_metadata(ROOT)
    modified = copy.deepcopy(metadata)
    package = next(row for row in modified["packages"] if row["name"] == "ivm")
    target = next(row for row in package["targets"] if row["name"] == "ivm_fixture_export")
    target["name"] = "unreviewed_fixture_export"
    assert len(TARGET_INVENTORY.all_workspace_bins(modified)) == DECLARED
    assert TARGET_INVENTORY.resolved_default_bins(modified) == (
        TARGET_INVENTORY.resolved_default_bins(metadata)
    )
    errors = TARGET_INVENTORY.check_metadata(modified)
    assert any("reviewed binary owners are no longer declared" in error for error in errors)
    assert any("unreviewed binary owners are declared" in error for error in errors)
    assert not any("declared binary count" in error for error in errors)


def test_rejects_new_default_enablement_of_an_existing_developer_owner() -> None:
    metadata = TARGET_INVENTORY.load_metadata(ROOT)
    modified = copy.deepcopy(metadata)
    package = next(row for row in modified["packages"] if row["name"] == "ivm")
    target = next(row for row in package["targets"] if row["name"] == "ivm_fixture_export")
    target["required-features"] = []
    second_target = next(row for row in package["targets"] if row["name"] == "gas_probe")
    second_target["required-features"] = []
    assert TARGET_INVENTORY.all_workspace_bins(modified) == (
        TARGET_INVENTORY.all_workspace_bins(metadata)
    )
    errors = TARGET_INVENTORY.check_metadata(modified)
    assert any("non-shipping binaries enabled by default" in error for error in errors)
    assert any(f"default binary count {DEFAULTS + 2} exceeds {DEFAULTS}" in error for error in errors)
    assert not any("declared binary count" in error for error in errors)


def test_instruction_builder_has_only_the_canonical_iroha_binary() -> None:
    metadata = TARGET_INVENTORY.load_metadata(ROOT)
    assert ("sorafs_car", "sorafs_tx_stdin_builder") not in (
        TARGET_INVENTORY.all_workspace_bins(metadata)
    )
    assert ("iroha_cli", "iroha") in TARGET_INVENTORY.resolved_default_bins(metadata)


def test_rejects_unreviewed_default_owner_above_unchanged_ceiling() -> None:
    metadata = TARGET_INVENTORY.load_metadata(ROOT)
    modified = copy.deepcopy(metadata)
    package = next(row for row in modified["packages"] if row["name"] == "ivm")
    target = next(row for row in package["targets"] if row["name"] == "ivm_fixture_export")
    target["required-features"] = []
    assert len(TARGET_INVENTORY.resolved_default_bins(modified)) == DEFAULTS + 1
    errors = TARGET_INVENTORY.check_metadata(modified)
    assert any("non-shipping binaries enabled by default" in error for error in errors)
    assert any(f"default binary count {DEFAULTS + 1} exceeds {DEFAULTS}" in error for error in errors)
    assert not any("declared binary count" in error for error in errors)


def test_runtime_libraries_do_not_capture_executable_source_revisions() -> None:
    metadata = TARGET_INVENTORY.load_metadata(ROOT)
    packages = {package["name"]: package for package in metadata["packages"]}
    for package_name, crate_name in (("irohad", "irohad"), ("iroha_cli", "iroha_cli")):
        library = packages[package_name + "_lib"]
        executable = packages[package_name]
        library_builds = [
            target for target in library["targets"] if "custom-build" in target["kind"]
        ]
        if package_name == "irohad":
            # The daemon library owns test-only mutation selection. Its build
            # script must stay independent of executable source revision metadata.
            mutation_build = ROOT / "crates" / package_name / "build.rs"
            assert [Path(target["src_path"]) for target in library_builds] == [mutation_build]
            mutation_source = mutation_build.read_text(encoding="utf-8")
            assert "CARGO_FEATURE_MUTATION_TESTING" in mutation_source
            assert "SUMERAGI_DAEMON_MUTATION" in mutation_source
            assert "VERGEN" not in mutation_source
            assert "IROHA_GIT_COMMIT_HASH" not in mutation_source
            assert "build-support" not in mutation_source
        else:
            assert library_builds == []
        assert any(target["name"] == crate_name and target["kind"] == ["lib"]
                   for target in library["targets"])
        assert any("custom-build" in target["kind"] for target in executable["targets"])
        assert not any("lib" in target["kind"] for target in executable["targets"])
        source_root = ROOT / "crates" / package_name / "src"
        for source in source_root.rglob("*.rs"):
            text = source.read_text(encoding="utf-8")
            assert "compiled_build_metadata!" not in text, source
            assert "compiled_build_identity!" not in text, source
            assert 'option_env!("VERGEN_GIT_SHA")' not in text, source
            assert 'option_env!("IROHA_GIT_COMMIT_HASH")' not in text, source


def test_beacon_bootstrap_requires_explicit_developer_artifact_selection() -> None:
    metadata = TARGET_INVENTORY.load_metadata(ROOT)
    owner = ("iroha_test_network", "taira_beacon_bootstrap")
    package = next(row for row in metadata["packages"] if row["name"] == owner[0])
    target = next(row for row in package["targets"] if row["name"] == owner[1])
    manifest = tomllib.loads((ROOT / "crates/iroha_test_network/Cargo.toml").read_text())
    declared = next(row for row in manifest["bin"] if row["name"] == owner[1])
    assert declared["path"] == "src/bin/taira_beacon_bootstrap.rs"
    assert declared["required-features"] == target["required-features"] == ["dev-tools"]
    assert "dev-tools" not in manifest["features"]["default"]
    assert owner in TARGET_INVENTORY.all_workspace_bins(metadata)
    assert owner not in TARGET_INVENTORY.resolved_default_bins(metadata)
    modified = copy.deepcopy(metadata)
    package = next(row for row in modified["packages"] if row["name"] == owner[0])
    next(row for row in package["targets"] if row["name"] == owner[1])["required-features"] = []
    assert any("non-shipping binaries enabled by default" in error and repr(owner) in error
               for error in TARGET_INVENTORY.check_metadata(modified))


def test_unreviewed_owner_is_refused_behind_dev_tools() -> None:
    metadata = TARGET_INVENTORY.load_metadata(ROOT)
    modified = copy.deepcopy(metadata)
    package = next(row for row in modified["packages"] if row["name"] == "iroha_data_model")
    node = next(row for row in modified["resolve"]["nodes"] if row["id"] == package["id"])
    assert "dev-tools" not in node["features"]
    unknown = (package["name"], "unreviewed_model_tool")
    package["targets"].append({"kind": ["bin"], "name": unknown[1], "required-features": ["dev-tools"]})
    assert TARGET_INVENTORY.resolved_default_bins(modified) == TARGET_INVENTORY.resolved_default_bins(metadata)
    assert len(TARGET_INVENTORY.all_workspace_bins(modified)) == DECLARED + 1
    errors = TARGET_INVENTORY.check_metadata(modified)
    assert any("unreviewed binary owners are declared" in e and repr(unknown) in e for e in errors)
    assert any(f"declared binary count {DECLARED + 1} differs from the expected {DECLARED}" in e for e in errors)
    assert not any("non-shipping binaries enabled by default" in e for e in errors)


def test_declared_count_is_derived_from_the_complete_closed_owner_set() -> None:
    assert TARGET_INVENTORY.EXPECTED_DECLARED_BIN_COUNT == len(TARGET_INVENTORY.EXPECTED_DECLARED_BINS)
    assert TARGET_INVENTORY.MAX_DEFAULT_BIN_COUNT == DEFAULTS
    assert len(TARGET_INVENTORY.EXPECTED_DEFAULT_BINS) == DEFAULTS


def test_fee_rewards_evidence_verifier_requires_explicit_dev_tools_opt_in() -> None:
    """The native evidence verifier is retained as a non-default development tool."""

    metadata = TARGET_INVENTORY.load_metadata(ROOT)
    owner = ("iroha_core", "validation_fee_rewards_evidence_verify")
    package = next(row for row in metadata["packages"] if row["name"] == owner[0])
    target = next(row for row in package["targets"] if row["name"] == owner[1])
    node = next(row for row in metadata["resolve"]["nodes"] if row["id"] == package["id"])
    manifest = tomllib.loads((ROOT / "crates/iroha_core/Cargo.toml").read_text())
    declared = next(row for row in manifest["bin"] if row["name"] == owner[1])

    assert manifest["package"]["autobins"] is False
    assert declared["path"] == "src/bin/validation_fee_rewards_evidence_verify.rs"
    assert declared["required-features"] == target["required-features"] == ["dev-tools"]
    assert manifest["features"]["dev-tools"] == []
    assert "dev-tools" not in manifest["features"]["default"]
    assert "dev-tools" not in node["features"]
    assert owner in TARGET_INVENTORY.EXPECTED_DECLARED_BINS
    assert owner not in TARGET_INVENTORY.EXPECTED_DEFAULT_BINS
    assert owner in TARGET_INVENTORY.all_workspace_bins(metadata)
    assert owner not in TARGET_INVENTORY.resolved_default_bins(metadata)
    assert len(TARGET_INVENTORY.all_workspace_bins(metadata)) == DECLARED
    assert len(TARGET_INVENTORY.resolved_default_bins(metadata)) == DEFAULTS
    assert TARGET_INVENTORY.MAX_DEFAULT_BIN_COUNT == DEFAULTS
    assert TARGET_INVENTORY.check_metadata(metadata) == []


@pytest.mark.parametrize(
    "mutation", ("missing", "replaced", "ungated", "default-feature", "shipping-context")
)
def test_fee_rewards_evidence_verifier_cannot_escape_development_inventory(
    mutation: str,
) -> None:
    """Retain the verifier's owner and reject accidental default/shipping exposure."""

    metadata = TARGET_INVENTORY.load_metadata(ROOT)
    assert TARGET_INVENTORY.check_metadata(metadata) == []
    modified = copy.deepcopy(metadata)
    owner = ("iroha_core", "validation_fee_rewards_evidence_verify")
    package = next(row for row in modified["packages"] if row["name"] == owner[0])
    target = next(row for row in package["targets"] if row["name"] == owner[1])
    node = next(row for row in modified["resolve"]["nodes"] if row["id"] == package["id"])
    assert target["required-features"] == ["dev-tools"]
    assert "dev-tools" not in node["features"]
    assert "node" in node["features"]
    replacement = (owner[0], "unreviewed_fee_rewards_evidence_verifier")
    if mutation == "missing":
        package["targets"].remove(target)
    elif mutation == "replaced":
        target["name"] = replacement[1]
    elif mutation == "ungated":
        target["required-features"] = []
    elif mutation == "default-feature":
        node["features"].append("dev-tools")
    else:
        target["required-features"] = ["node"]

    errors = TARGET_INVENTORY.check_metadata(modified)
    assert errors
    if mutation in ("missing", "replaced"):
        assert TARGET_INVENTORY.resolved_default_bins(modified) == (
            TARGET_INVENTORY.resolved_default_bins(metadata)
        )
        assert any(
            "reviewed binary owners are no longer declared" in error and repr(owner) in error
            for error in errors
        )
        if mutation == "missing":
            assert len(TARGET_INVENTORY.all_workspace_bins(modified)) == DECLARED - 1
            assert any(f"declared binary count {DECLARED - 1} differs from the expected {DECLARED}" in e for e in errors)
        else:
            assert len(TARGET_INVENTORY.all_workspace_bins(modified)) == DECLARED
            assert any("unreviewed binary owners are declared" in e and repr(replacement) in e for e in errors)
            assert not any("declared binary count" in e for e in errors)
    else:
        assert TARGET_INVENTORY.all_workspace_bins(modified) == (
            TARGET_INVENTORY.all_workspace_bins(metadata)
        )
        enabled = {owner}
        if mutation == "default-feature":
            # Every Core `dev-tools` executable would ship with the feature.
            enabled |= {
                ("iroha_core", "fastpq_fixture_capture"),
                ("iroha_core", "ironwood_activation_preflight"),
                ("iroha_core", "trigger_lifecycle_preflight"),
            }
        assert TARGET_INVENTORY.resolved_default_bins(modified) == (
            TARGET_INVENTORY.resolved_default_bins(metadata) | enabled
        )
        assert len(TARGET_INVENTORY.resolved_default_bins(modified)) == DEFAULTS + len(enabled)
        assert any("non-shipping binaries enabled by default" in e and repr(owner) in e for e in errors)
        assert not any("declared binary count" in e for e in errors)
        assert any(f"exceeds {DEFAULTS}" in e for e in errors)


ARTIFACT_ADMISSION_TOOL = ("ivm_artifact_admission", "ivm_artifact_admit")
ARTIFACT_ADMISSION_TOOL_BUILD = (
    "-p ivm_artifact_admission --features ivm_artifact_admission/dev-tools --bin ivm_artifact_admit"
)


def test_artifact_admission_tool_requires_explicit_dev_tools_opt_in() -> None:
    """The golden-regeneration admission tool is a non-default development target."""

    metadata = TARGET_INVENTORY.load_metadata(ROOT)
    owner = ARTIFACT_ADMISSION_TOOL
    package = next(row for row in metadata["packages"] if row["name"] == owner[0])
    target = next(row for row in package["targets"] if row["name"] == owner[1])
    node = next(row for row in metadata["resolve"]["nodes"] if row["id"] == package["id"])
    manifest = tomllib.loads(
        (ROOT / "crates/ivm_artifact_admission/Cargo.toml").read_text(encoding="utf-8")
    )
    declared = next(row for row in manifest["bin"] if row["name"] == owner[1])

    assert declared["path"] == "src/bin/ivm_artifact_admit.rs"
    assert declared["required-features"] == target["required-features"] == ["dev-tools"]
    assert manifest["features"]["dev-tools"] == []
    assert "dev-tools" not in manifest["features"].get("default", [])
    assert "dev-tools" not in node["features"]
    assert owner in TARGET_INVENTORY.EXPECTED_DECLARED_BINS
    assert owner not in TARGET_INVENTORY.EXPECTED_DEFAULT_BINS
    assert owner in TARGET_INVENTORY.all_workspace_bins(metadata)
    assert owner not in TARGET_INVENTORY.resolved_default_bins(metadata)
    assert len(TARGET_INVENTORY.all_workspace_bins(metadata)) == DECLARED
    assert len(TARGET_INVENTORY.resolved_default_bins(metadata)) == DEFAULTS
    assert TARGET_INVENTORY.check_metadata(metadata) == []
    # The release gate and the fixture regeneration guide build the tool explicitly.
    for relative in (
        ".github/workflows/kotodama_perf.yml",
        "crates/iroha/tests/fixtures/contract_code_readback/README.md",
    ):
        assert ARTIFACT_ADMISSION_TOOL_BUILD in (ROOT / relative).read_text(encoding="utf-8")


@pytest.mark.parametrize("mutation", ("missing", "replaced", "ungated", "default-feature"))
def test_artifact_admission_tool_cannot_escape_development_inventory(mutation: str) -> None:
    """Retain the admission tool's owner and reject accidental default exposure."""

    metadata = TARGET_INVENTORY.load_metadata(ROOT)
    assert TARGET_INVENTORY.check_metadata(metadata) == []
    modified = copy.deepcopy(metadata)
    owner = ARTIFACT_ADMISSION_TOOL
    package = next(row for row in modified["packages"] if row["name"] == owner[0])
    target = next(row for row in package["targets"] if row["name"] == owner[1])
    replacement = (owner[0], "unreviewed_artifact_admit")
    if mutation == "missing":
        package["targets"].remove(target)
    elif mutation == "replaced":
        target["name"] = replacement[1]
    elif mutation == "ungated":
        target["required-features"] = []
    else:
        node = next(row for row in modified["resolve"]["nodes"] if row["id"] == package["id"])
        node["features"].append("dev-tools")

    errors = TARGET_INVENTORY.check_metadata(modified)
    assert errors
    if mutation in ("missing", "replaced"):
        assert TARGET_INVENTORY.resolved_default_bins(modified) == (
            TARGET_INVENTORY.resolved_default_bins(metadata)
        )
        assert any(
            "reviewed binary owners are no longer declared" in error and repr(owner) in error
            for error in errors
        )
        if mutation == "missing":
            assert len(TARGET_INVENTORY.all_workspace_bins(modified)) == DECLARED - 1
            assert any(f"declared binary count {DECLARED - 1} differs from the expected {DECLARED}" in e for e in errors)
        else:
            assert len(TARGET_INVENTORY.all_workspace_bins(modified)) == DECLARED
            assert any("unreviewed binary owners are declared" in e and repr(replacement) in e for e in errors)
            assert not any("declared binary count" in e for e in errors)
    else:
        assert TARGET_INVENTORY.all_workspace_bins(modified) == (
            TARGET_INVENTORY.all_workspace_bins(metadata)
        )
        assert TARGET_INVENTORY.resolved_default_bins(modified) == (
            TARGET_INVENTORY.resolved_default_bins(metadata) | {owner}
        )
        assert len(TARGET_INVENTORY.resolved_default_bins(modified)) == DEFAULTS + 1
        assert any("non-shipping binaries enabled by default" in e and repr(owner) in e for e in errors)
        assert any(f"default binary count {DEFAULTS + 1} exceeds {DEFAULTS}" in e for e in errors)
        assert not any("declared binary count" in e for e in errors)


@pytest.mark.parametrize(
    "owner",
    (
        ("connect_norito_bridge", "kagemusha_sender_release_parser"),
        ("iroha", "iroha_ordinary_native_inventory_assemble"),
        ("iroha", "hardware_evidence_bootstrap_prepare"),
    ),
)
def test_retired_tools_cannot_reenter_development_inventory(
    owner: tuple[str, str],
) -> None:
    """Retired tool implementations cannot return through non-default features."""

    metadata = TARGET_INVENTORY.load_metadata(ROOT)
    assert owner not in TARGET_INVENTORY.EXPECTED_DECLARED_BINS
    assert owner not in TARGET_INVENTORY.all_workspace_bins(metadata)
    modified = copy.deepcopy(metadata)
    package = next(row for row in modified["packages"] if row["name"] == owner[0])
    package["targets"].append({
        "kind": ["bin"], "name": owner[1], "required-features": ["dev-tools"],
    })
    assert TARGET_INVENTORY.resolved_default_bins(modified) == (
        TARGET_INVENTORY.resolved_default_bins(metadata)
    )
    errors = TARGET_INVENTORY.check_metadata(modified)
    assert any(
        "unreviewed binary owners are declared" in error and repr(owner) in error
        for error in errors
    )
    assert any(
        (
            f"declared binary count {len(TARGET_INVENTORY.EXPECTED_DECLARED_BINS) + 1} "
            f"differs from the expected {len(TARGET_INVENTORY.EXPECTED_DECLARED_BINS)}"
        ) in error
        for error in errors
    )


@pytest.mark.parametrize("mutation", (None, "missing", "replaced", "ungated", "default-feature"))
def test_wallet_artifact_generator_requires_exact_nondefault_owner(mutation: str | None) -> None:
    """Offline signing originals remain explicitly selected and inventory-bound."""
    metadata = TARGET_INVENTORY.load_metadata(ROOT)
    owner = ("iroha_core_zk", "kagemusha_wallet_artifacts")
    manifest = tomllib.loads((ROOT / "crates/iroha_core_zk/Cargo.toml").read_text())
    declared = next(row for row in manifest["bin"] if row["name"] == owner[1])
    assert declared["path"] == "src/bin/kagemusha_wallet_artifacts.rs"
    assert declared["required-features"] == ["dev-tools"]
    assert manifest["features"]["dev-tools"] == []
    assert "dev-tools" not in manifest["features"]["default"]
    assert owner in TARGET_INVENTORY.all_workspace_bins(metadata)
    assert owner not in TARGET_INVENTORY.resolved_default_bins(metadata)
    if mutation is None:
        assert TARGET_INVENTORY.check_metadata(metadata) == []
        return
    package = next(row for row in metadata["packages"] if row["name"] == owner[0])
    target = next(row for row in package["targets"] if row["name"] == owner[1])
    if mutation == "missing":
        package["targets"].remove(target)
    elif mutation == "replaced":
        target["name"] = "unreviewed_wallet_artifact_generator"
    elif mutation == "ungated":
        target["required-features"] = []
    else:
        node = next(row for row in metadata["resolve"]["nodes"] if row["id"] == package["id"])
        node["features"].append("dev-tools")
    errors = TARGET_INVENTORY.check_metadata(metadata)
    marker = ("reviewed binary owners are no longer declared" if mutation in ("missing", "replaced")
              else "non-shipping binaries enabled by default")
    assert any(marker in error and repr(owner) in error for error in errors)
    if mutation == "replaced":
        assert any("unreviewed binary owners are declared" in error for error in errors)
        assert not any("declared binary count" in error for error in errors)


ENROLLMENT_JOURNAL_TOOL = ("iroha_core", "kagemusha_enrollment_journal_init")


def test_enrollment_journal_provisioner_is_an_explicit_node_shipping_owner() -> None:
    """Serving opens existing custody; the documented operator tool provisions it."""

    metadata = TARGET_INVENTORY.load_metadata(ROOT)
    package = next(row for row in metadata["packages"] if row["name"] == ENROLLMENT_JOURNAL_TOOL[0])
    target = next(row for row in package["targets"] if row["name"] == ENROLLMENT_JOURNAL_TOOL[1])
    manifest = tomllib.loads((ROOT / "crates/iroha_core/Cargo.toml").read_text())
    declared = next(row for row in manifest["bin"] if row["name"] == ENROLLMENT_JOURNAL_TOOL[1])
    assert manifest["package"]["autobins"] is False
    assert declared["path"] == "src/bin/kagemusha_enrollment_journal_init.rs"
    assert declared["required-features"] == target["required-features"] == ["node"]
    assert "node" in manifest["features"]["default"]
    assert ENROLLMENT_JOURNAL_TOOL in TARGET_INVENTORY.EXPECTED_DEFAULT_BINS
    assert ENROLLMENT_JOURNAL_TOOL in TARGET_INVENTORY.EXPECTED_DECLARED_BINS
    assert ENROLLMENT_JOURNAL_TOOL in TARGET_INVENTORY.resolved_default_bins(metadata)
    assert ENROLLMENT_JOURNAL_TOOL in TARGET_INVENTORY.all_workspace_bins(metadata)
    assert TARGET_INVENTORY.check_metadata(metadata) == []
    documented_build = "scripts/cargo_fast.sh -- build -p iroha_core --bin kagemusha_enrollment_journal_init"
    assert documented_build in (
        ROOT / "crates/iroha_core/src/kagemusha_wallet_v1/enrollment_issuer/README.md"
    ).read_text()


@pytest.mark.parametrize("mutation", ("missing", "renamed", "developer-gated", "wrong-owner"))
def test_enrollment_journal_provisioner_cannot_disappear_or_change_owner(mutation: str) -> None:
    """Exact ownership remains required even when target counts do not change."""

    metadata = TARGET_INVENTORY.load_metadata(ROOT)
    assert TARGET_INVENTORY.check_metadata(metadata) == []
    modified = copy.deepcopy(metadata)
    owner = ENROLLMENT_JOURNAL_TOOL
    package = next(row for row in modified["packages"] if row["name"] == owner[0])
    target = next(row for row in package["targets"] if row["name"] == owner[1])
    if mutation == "missing":
        package["targets"].remove(target)
    elif mutation == "renamed":
        target["name"] = "unreviewed_enrollment_journal_init"
    elif mutation == "developer-gated":
        node = next(row for row in modified["resolve"]["nodes"] if row["id"] == package["id"])
        assert "dev-tools" not in node["features"]
        target["required-features"] = ["dev-tools"]
    else:
        package["targets"].remove(target)
        foreign = next(row for row in modified["packages"] if row["name"] == "iroha_cli")
        target["required-features"] = []
        foreign["targets"].append(target)
    errors = TARGET_INVENTORY.check_metadata(modified)
    assert any("shipping binaries no longer enabled by default" in e and repr(owner) in e for e in errors)
    if mutation == "developer-gated":
        assert TARGET_INVENTORY.all_workspace_bins(modified) == TARGET_INVENTORY.all_workspace_bins(metadata)
        assert not any("declared binary count" in e or "unreviewed binary owners" in e for e in errors)
    else:
        assert any("reviewed binary owners are no longer declared" in e and repr(owner) in e for e in errors)
        if mutation == "missing":
            assert len(TARGET_INVENTORY.all_workspace_bins(modified)) == DECLARED - 1
            assert any(f"declared binary count {DECLARED - 1} differs from the expected {DECLARED}" in e for e in errors)
        else:
            assert len(TARGET_INVENTORY.all_workspace_bins(modified)) == DECLARED
            assert any("unreviewed binary owners are declared" in e for e in errors)
            assert any("non-shipping binaries enabled by default" in e for e in errors)
            assert len(TARGET_INVENTORY.resolved_default_bins(modified)) == DEFAULTS
            assert not any("declared binary count" in e or "exceeds" in e for e in errors)


def test_oss_scanner_feature_owner_is_explicit_and_never_default() -> None:
    metadata = TARGET_INVENTORY.load_metadata(ROOT)
    owner = ("oss-scanner-build-features", "oss-scanner-build-features")
    package = next(row for row in metadata["packages"] if row["name"] == owner[0])
    target = next(row for row in package["targets"] if row["name"] == owner[1])
    manifest = tomllib.loads((ROOT / ".oss-scanner/build-features/Cargo.toml").read_text())
    assert manifest["features"]["default"] == []
    assert manifest["bin"][0]["required-features"] == target["required-features"] == ["scanner"]
    assert manifest["bin"][0]["path"] == "main.rs"
    assert owner in TARGET_INVENTORY.all_workspace_bins(metadata)
    assert owner not in TARGET_INVENTORY.resolved_default_bins(metadata)
    assert len(TARGET_INVENTORY.resolved_default_bins(metadata)) == DEFAULTS


@pytest.mark.parametrize("mutation", ("missing", "replaced", "ungated", "default-feature"))
def test_oss_scanner_feature_owner_cannot_escape_inventory(mutation: str) -> None:
    metadata = copy.deepcopy(TARGET_INVENTORY.load_metadata(ROOT))
    owner = ("oss-scanner-build-features", "oss-scanner-build-features")
    package = next(row for row in metadata["packages"] if row["name"] == owner[0])
    target = next(row for row in package["targets"] if row["name"] == owner[1])
    if mutation == "missing":
        package["targets"].remove(target)
    elif mutation == "replaced":
        target["name"] = "unreviewed_scanner"
    elif mutation == "ungated":
        target["required-features"] = []
    else:
        node = next(row for row in metadata["resolve"]["nodes"] if row["id"] == package["id"])
        node["features"].append("scanner")
    errors = TARGET_INVENTORY.check_metadata(metadata)
    marker = ("reviewed binary owners are no longer declared" if mutation in ("missing", "replaced")
              else "non-shipping binaries enabled by default")
    assert any(marker in error and repr(owner) in error for error in errors)
    if mutation == "missing":
        assert any(f"declared binary count {DECLARED - 1} differs from the expected {DECLARED}" in error for error in errors)
    elif mutation == "replaced":
        assert any("unreviewed binary owners are declared" in error for error in errors)
    else:
        assert any(f"default binary count {DEFAULTS + 1} exceeds {DEFAULTS}" in error for error in errors)
