"""Tests for the ordinary-workspace target inventory guard."""

from __future__ import annotations

import copy
import importlib.util
import inspect
from collections import defaultdict
from pathlib import Path
from typing import Any

try:
    import tomllib
except ModuleNotFoundError:  # pragma: no cover - Python 3.10 compatibility
    import tomli as tomllib  # type: ignore[no-redef]


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts" / "check_workspace_target_inventory.py"
SPEC = importlib.util.spec_from_file_location("check_workspace_target_inventory", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
TARGET_INVENTORY = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(TARGET_INVENTORY)


def _bin_target(
    name: str, *, required_features: tuple[str, ...] = ()
) -> dict[str, Any]:
    return {
        "kind": ["bin"],
        "name": name,
        "required-features": list(required_features),
    }


def _developer_target(kind: str, name: str) -> dict[str, Any]:
    return {
        "kind": [kind],
        "name": name,
        "required-features": ["dev-tools"],
    }


def _metadata() -> dict[str, Any]:
    """Return deterministic metadata without consulting the repository lock."""

    targets_by_package: dict[str, list[dict[str, Any]]] = defaultdict(list)
    for package, target in sorted(TARGET_INVENTORY.EXPECTED_WORKSPACE_DEFAULT_BINS):
        targets_by_package[package].append(_bin_target(target))

    targets_by_package["iroha_data_model"].append(
        _bin_target("musubi_fixtures", required_features=("dev-tools",))
    )
    targets_by_package["ivm"].append(
        _bin_target("ivm_fixture_export", required_features=("dev-tools",))
    )

    filler_count = TARGET_INVENTORY.EXPECTED_DECLARED_BIN_COUNT - sum(
        len(targets) for targets in targets_by_package.values()
    )
    assert filler_count >= 0
    targets_by_package["iroha_data_model"].extend(
        _bin_target(f"opt_in_evidence_{index:03d}", required_features=("dev-tools",))
        for index in range(filler_count)
    )
    targets_by_package["iroha_data_model"].extend(
        _developer_target("example", f"dev_example_{index:03d}")
        for index in range(TARGET_INVENTORY.EXPECTED_DEV_TOOL_EXAMPLE_COUNT)
    )
    targets_by_package["iroha_data_model"].extend(
        _developer_target("bench", f"dev_bench_{index:03d}")
        for index in range(TARGET_INVENTORY.EXPECTED_DEV_TOOL_BENCH_COUNT)
    )

    packages: list[dict[str, Any]] = []
    nodes: list[dict[str, Any]] = []
    for package_name in sorted(targets_by_package):
        package_id = f"path+file:///workspace/{package_name}#0.1.0"
        packages.append(
            {
                "id": package_id,
                "name": package_name,
                "has-dev-tools": package_name == "iroha_data_model",
                "targets": targets_by_package[package_name],
            }
        )
        nodes.append({"id": package_id, "features": []})

    workspace_members = [package["id"] for package in packages]
    workspace_default_members = [
        package["id"]
        for package in packages
        if package["name"] in TARGET_INVENTORY.EXPECTED_DEFAULT_MEMBERS
    ]
    return {
        "packages": packages,
        "resolve": {"nodes": nodes},
        "workspace_default_members": workspace_default_members,
        "workspace_members": workspace_members,
    }


def _manifest(relative: str) -> dict[str, Any]:
    with (ROOT / relative).open("rb") as source:
        return tomllib.load(source)


def test_valid_inventory_fixture() -> None:
    assert TARGET_INVENTORY.check_metadata(_metadata()) == []


def test_repository_manifest_loader_is_execution_free_and_exact() -> None:
    metadata = TARGET_INVENTORY.load_manifest_metadata(ROOT)

    assert TARGET_INVENTORY.check_metadata(metadata) == []
    assert len(TARGET_INVENTORY.all_workspace_bins(metadata)) == 109
    assert len(TARGET_INVENTORY.all_dev_tool_targets(metadata, "example")) == 38
    assert len(TARGET_INVENTORY.all_dev_tool_targets(metadata, "bench")) == 65
    assert "subprocess" not in inspect.getsource(TARGET_INVENTORY)
    assert "cargo metadata" not in inspect.getsource(TARGET_INVENTORY).lower()


def test_manifest_loader_unifies_dependency_features_and_deduplicates_bin_path(
    tmp_path: Path,
) -> None:
    (tmp_path / "root").mkdir()
    (tmp_path / "leaf").mkdir()
    (tmp_path / "leaf" / "src").mkdir()
    (tmp_path / "leaf" / "src" / "main.rs").write_text(
        "fn main() {}\n", encoding="utf-8"
    )
    (tmp_path / "tool").mkdir()
    (tmp_path / "tool" / "src" / "bin").mkdir(parents=True)
    (tmp_path / "tool" / "src" / "bin" / "ship.rs").write_text(
        "fn main() {}\n", encoding="utf-8"
    )
    (tmp_path / "Cargo.toml").write_text(
        """\
[workspace]
resolver = "2"
members = ["leaf", "tool"]
default-members = ["leaf"]
""",
        encoding="utf-8",
    )
    (tmp_path / "leaf" / "Cargo.toml").write_text(
        """\
[package]
name = "leaf"
version = "0.1.0"
edition = "2024"

[[bin]]
name = "renamed-leaf"
path = "src/main.rs"

[dependencies]
tool = { path = "../tool", features = ["shipping"] }
""",
        encoding="utf-8",
    )
    (tmp_path / "tool" / "Cargo.toml").write_text(
        """\
[package]
name = "tool"
version = "0.1.0"
edition = "2024"
autobins = false

[features]
default = []
shipping = []

[[bin]]
name = "ship"
path = "src/bin/ship.rs"
required-features = ["shipping"]
""",
        encoding="utf-8",
    )

    metadata = TARGET_INVENTORY.load_manifest_metadata(tmp_path)
    package_ids = {package["name"]: package["id"] for package in metadata["packages"]}

    assert TARGET_INVENTORY.resolved_bins_for_members(
        metadata,
        {package_ids["tool"]},
        feature_mode="ordinary",
    ) == {("tool", "ship")}
    assert TARGET_INVENTORY.all_workspace_bins(metadata) == {
        ("leaf", "renamed-leaf"),
        ("tool", "ship"),
    }


def test_repository_manifests_pin_shipping_roots_and_retire_obsolete_tools() -> None:
    root = _manifest("Cargo.toml")
    cli = _manifest("crates/iroha_cli/Cargo.toml")
    daemon = _manifest("crates/irohad/Cargo.toml")

    assert root["workspace"]["default-members"] == [
        "crates/irohad",
        "crates/iroha_cli",
    ]
    cli_bins = {target["name"] for target in cli["bin"]}
    daemon_bins = {target["name"] for target in daemon["bin"]}
    assert "direct_asset_transfer" not in cli_bins
    assert "taira_privacy_prebundle_gate" not in daemon_bins
    assert "ivm_contract_call" not in cli_bins
    assert "split_contract_deploy" not in cli_bins
    crypto = _manifest("crates/iroha_crypto/Cargo.toml")
    assert "soranet_handshake_check" not in {
        target["name"] for target in crypto["bin"]
    }
    assert {
        "iroha3d",
        "sorafs_external_software_signer",
        "sorafs_governance_dag",
        "taira_bootle_lantern_broker",
    } <= daemon_bins


def test_musubi_fixture_owner_is_declared_but_never_default() -> None:
    metadata = _metadata()
    target = ("iroha_data_model", "musubi_fixtures")

    assert TARGET_INVENTORY.EXPECTED_DECLARED_BIN_COUNT == 109
    assert target in TARGET_INVENTORY.all_workspace_bins(metadata)
    assert target not in TARGET_INVENTORY.resolved_default_member_bins(metadata)
    assert target not in TARGET_INVENTORY.resolved_workspace_default_bins(metadata)


def test_current_daemon_shipping_targets_are_in_both_inventories() -> None:
    metadata = _metadata()
    signer = ("irohad", "sorafs_external_software_signer")
    broker = ("irohad", "taira_bootle_lantern_broker")

    assert signer in TARGET_INVENTORY.resolved_default_member_bins(metadata)
    assert broker in TARGET_INVENTORY.resolved_default_member_bins(metadata)
    assert signer in TARGET_INVENTORY.resolved_workspace_default_bins(metadata)
    assert broker in TARGET_INVENTORY.resolved_workspace_default_bins(metadata)


def test_rejects_default_tool_and_retired_alias() -> None:
    modified = copy.deepcopy(_metadata())
    package = next(
        package for package in modified["packages"] if package["name"] == "iroha_cli"
    )
    package["targets"].extend(
        [
            _bin_target("fixture_refresher"),
            _bin_target("iroha3", required_features=("dev-tools",)),
        ]
    )

    errors = TARGET_INVENTORY.check_metadata(modified)

    assert any("non-shipping binaries enabled in ordinary build" in error for error in errors)
    assert any(
        "non-shipping binaries enabled by workspace defaults" in error
        for error in errors
    )
    assert any("declared binary count" in error for error in errors)
    assert any("retired compatibility binaries are declared" in error for error in errors)


def test_rejects_removed_developer_tool() -> None:
    modified = copy.deepcopy(_metadata())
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


def test_rejects_ungated_developer_target() -> None:
    modified = copy.deepcopy(_metadata())
    package = next(
        package
        for package in modified["packages"]
        if package["name"] == "iroha_data_model"
    )
    target = next(target for target in package["targets"] if "example" in target["kind"])
    target["required-features"] = []

    errors = TARGET_INVENTORY.check_metadata(modified)

    assert any("not gated by dev-tools" in error for error in errors)


def test_dev_tool_invocation_contract_requires_feature_on_command_line(
    tmp_path: Path,
) -> None:
    (tmp_path / "README.md").write_text(
        "cargo run -p iroha_data_model --example dev_example_000\n",
        encoding="utf-8",
    )
    errors = TARGET_INVENTORY.check_dev_tool_invocations(tmp_path, _metadata())
    assert len(errors) == 1
    assert "must include --features dev-tools" in errors[0]

    (tmp_path / "README.md").write_text(
        "cargo run -p iroha_data_model --example dev_example_000 "
        "--features dev-tools\n",
        encoding="utf-8",
    )
    assert TARGET_INVENTORY.check_dev_tool_invocations(tmp_path, _metadata()) == []


def test_non_default_member_binary_is_not_part_of_ordinary_build() -> None:
    modified = copy.deepcopy(_metadata())
    package = next(
        package for package in modified["packages"] if package["name"] == "ivm"
    )
    package["targets"].append(_bin_target("opt_in_probe"))

    errors = TARGET_INVENTORY.check_metadata(modified)

    assert not any("enabled in ordinary build" in error for error in errors)
    assert any(
        "non-shipping binaries enabled by workspace defaults" in error
        for error in errors
    )
    assert any("declared binary count" in error for error in errors)


def test_rejects_extra_library_only_ordinary_build_root() -> None:
    modified = copy.deepcopy(_metadata())
    package = next(
        package
        for package in modified["packages"]
        if package["name"] == "iroha_data_model"
    )
    modified["workspace_default_members"].append(package["id"])

    errors = TARGET_INVENTORY.check_metadata(modified)

    assert any("ordinary-build package roots differ" in error for error in errors)


def test_rejects_retired_irohad_daemon_alias() -> None:
    modified = copy.deepcopy(_metadata())
    package = next(
        package for package in modified["packages"] if package["name"] == "irohad"
    )
    daemon = next(target for target in package["targets"] if target["name"] == "iroha3d")
    daemon["name"] = "irohad"

    errors = TARGET_INVENTORY.check_metadata(modified)

    assert any("ordinary shipping binaries no longer enabled" in error for error in errors)
    assert any("non-shipping binaries enabled in ordinary build" in error for error in errors)
    assert any("workspace shipping binaries no longer enabled" in error for error in errors)
    assert any(
        "non-shipping binaries enabled by workspace defaults" in error
        for error in errors
    )
    assert any("retired compatibility binaries are declared" in error for error in errors)
