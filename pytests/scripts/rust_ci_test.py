"""Tests for the affected-package Rust CI router."""

from __future__ import annotations

import importlib.util
import json
import subprocess
import sys
from dataclasses import replace
from pathlib import Path
from typing import Any

import pytest


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts" / "rust_ci.py"
SPEC = importlib.util.spec_from_file_location("rust_ci", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
rust_ci = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = rust_ci
SPEC.loader.exec_module(rust_ci)


def _metadata(root: Path) -> dict[str, Any]:
    """Return a small Cargo metadata graph: base <- node <- integration."""

    packages = []
    members = []
    for name in ("base", "node", "integration"):
        package_id = f"path+file:///{name}#0.1.0"
        members.append(package_id)
        packages.append(
            {
                "id": package_id,
                "name": name,
                "manifest_path": str(root / "crates" / name / "Cargo.toml"),
            }
        )
    return {
        "workspace_members": members,
        "packages": packages,
        "resolve": {
            "nodes": [
                {"id": members[0], "deps": []},
                {
                    "id": members[1],
                    "deps": [{"name": "base", "pkg": members[0]}],
                },
                {
                    "id": members[2],
                    "deps": [{"name": "node", "pkg": members[1]}],
                },
            ]
        },
    }


def _manifest() -> Any:
    """Return an exhaustive manifest for the synthetic workspace."""

    return rust_ci.LaneManifest(
        lanes={
            "foundation": ("base",),
            "node": ("node",),
            "integration": ("integration",),
        },
        generated_patterns=("target/**", "**/target/**"),
        all_patterns=("Cargo.toml", "fixtures/**"),
        ignore_patterns=("docs/**", "specs/**"),
        lane_patterns={
            "foundation": ("codec/**",),
            "node": (),
            "integration": (),
        },
    )


def test_checked_in_manifest_exhaustively_maps_locked_workspace() -> None:
    """Every current workspace member belongs to exactly one checked-in lane."""

    metadata = rust_ci.load_cargo_metadata(root=ROOT)
    packages = rust_ci.workspace_packages(metadata, root=ROOT)
    manifest = rust_ci.load_lane_manifest()
    rust_ci.validate_manifest(manifest, packages)
    assert len(packages) == sum(len(packages) for packages in manifest.lanes.values())


def test_isolated_matrix_covers_every_workspace_member_once() -> None:
    """Include network suites and all execution groups, even without binary staging."""
    plan = rust_ci.isolated_test_matrix()
    rows = plan["standard"]["include"] + plan["swap"]["include"]
    packages = [name for row in rows for name in row["packages"].split(",")]
    assert sorted(packages) == sorted(rust_ci.load_lane_manifest().package_lane)
    assert "integration_tests" in packages
    (node,) = (row for row in plan["swap"]["include"] if row["lane"] == "node")
    assert "iroha_core" in node["packages"].split(",")
    assert node["compile_unit_budget"] is False
    assert {"node", "execution-privacy", "execution-model"} <= {
        row["lane"] for row in plan["swap"]["include"]
    }


def test_isolated_matrix_preserves_manifest_order_and_skips_empty_lanes(tmp_path: Path, monkeypatch) -> None:
    """Compilation keeps the manifest order even when a hosted run splits a lane."""
    metadata = json.dumps(_metadata(tmp_path))
    lanes = {"empty": (), "services": ("node", "base", "integration")}
    manifest = replace(_manifest_with_binaries(), lanes=lanes)
    monkeypatch.setattr(rust_ci, "load_lane_manifest", lambda path: manifest)
    monkeypatch.setattr(rust_ci, "_run", lambda cmd, **kw: subprocess.CompletedProcess(cmd, 0, metadata))
    result = rust_ci.isolated_test_matrix(root=tmp_path)
    assert result["standard"]["include"] == [
        {"lane": "services", "packages": "node,base,integration", "package_count": 3},
    ]
    assert result["swap"]["include"] == []


def test_isolated_tests_detect_missing_feature_hidden_by_sibling(
    tmp_path: Path, capfd, monkeypatch: pytest.MonkeyPatch,
) -> None:
    """A grouped build passes only because the other member enables a dependency feature."""
    # Check the compiler diagnostic itself. Preserve the output from the positive
    # control so a platform-specific warning is visible if that build fails.
    monkeypatch.setenv("CARGO_TERM_COLOR", "never")
    (tmp_path / "Cargo.toml").write_text(
        '[workspace]\nresolver = "3"\nmembers = ["base", "consumer", "sibling"]\n'
        'default-members = ["sibling"]\n'
    )
    # Both consumers use base only in their test targets.
    for name, config, source in [
        ("base", "[features]\nextra = []", '#[cfg(feature = "extra")] pub fn extra() {}'),
        ("consumer", '[dev-dependencies]\nbase = { path = "../base" }',
         "#[test] fn uses_extra() { base::extra(); }"),
        ("sibling", '[dev-dependencies]\nbase = { path = "../base", features = ["extra"] }',
         '#[test] fn never_run() { base::extra(); panic!("compile only"); }'),
    ]:
        crate = tmp_path / name
        (crate / "src").mkdir(parents=True)
        (crate / "Cargo.toml").write_text(
            f'[package]\nname = "{name}"\nversion = "0.1.0"\nedition = "2024"\n{config}\n'
        )
        (crate / "src/lib.rs").write_text(
            f"//! Synthetic {name} package for the Cargo feature isolation test.\n{source}\n"
        )
    subprocess.run(
        ["cargo", "test", "--offline", "--no-run", "-p", "consumer", "-p", "sibling"],
        cwd=tmp_path, check=True,
    )
    manifest = tmp_path / "lanes.toml"
    manifest.write_text('version = 1\n[lanes.foundation]\npackages = ["consumer", "sibling"]\n')
    with pytest.raises(rust_ci.ClassificationError, match="missing from lanes"):
        rust_ci.isolated_test_matrix(root=tmp_path, manifest_path=manifest)
    with manifest.open("a") as handle:
        handle.write('[lanes.services]\npackages = ["base"]\n')
    plan = rust_ci.isolated_test_matrix(root=tmp_path, manifest_path=manifest)
    assert [row["package_count"] for row in plan["standard"]["include"]] == [2, 1]
    capfd.readouterr()
    with pytest.raises(rust_ci.ClassificationError, match="failed: consumer$"):
        rust_ci.run_isolated_tests(("consumer", "sibling"), root=tmp_path)
    captured = capfd.readouterr()
    assert "E0425" in captured.err and "base::extra" in captured.err, captured.err
    assert captured.out.splitlines() == [
        "+ cargo test --locked --no-run --package consumer",
        "+ cargo test --locked --no-run --package sibling",
    ]


def test_isolated_cli_keeps_tool_features_local(capsys) -> None:
    """Feature-gated tools must compile without changing other members' feature sets."""
    assert rust_ci.main([
        "isolated-tests", "--packages", "xtask,iroha,iroha", "--dry-run"
    ]) == 0
    assert capsys.readouterr().out.splitlines() == [
        "+ cargo test --locked --no-run --package iroha",
        "+ cargo test --locked --no-run --package xtask --features xtask/dev-tools",
    ]


def test_adoption_import_runs_as_standalone_tooling() -> None:
    """The one-time importer needs coverage without launching a node."""

    manifest = rust_ci.load_lane_manifest()
    for package in ("iroha_adoption_import", "iroha_claim_issuer"):
        assert package in manifest.lanes["tooling"]
        assert package not in manifest.package_binaries


@pytest.mark.parametrize("name", ["", "-option", "nested/path", "two words", "a;b", "bad\n"])
def test_manifest_rejects_invalid_matrix_lane_names(tmp_path: Path, name: str) -> None:
    """Names must be valid for both artifact and cache keys."""

    path = tmp_path / "rust_lanes.toml"
    path.write_text(
        f'version = 1\n[lanes.{json.dumps(name)}]\npackages = ["base"]\n',
        encoding="utf-8",
    )
    with pytest.raises(rust_ci.ClassificationError, match="lane name must match"):
        rust_ci.load_lane_manifest(path)


def test_every_active_vendor_patch_routes_to_workspace_validation() -> None:
    """Each patched source owner selects its package closure or the full workspace."""

    metadata = rust_ci.load_cargo_metadata(root=ROOT)
    manifest = rust_ci.load_lane_manifest()
    packages = rust_ci.workspace_packages(metadata, root=ROOT)
    root_manifest = rust_ci.tomllib.loads((ROOT / "Cargo.toml").read_text())
    patches = root_manifest["patch"]["crates-io"]
    assert patches
    for patch in patches.values():
        directory = patch["path"]
        assert directory.startswith("vendor/")
        result = rust_ci.classify_paths(
            [f"{directory}/Cargo.toml"],
            metadata=metadata, manifest=manifest, root=ROOT,
        )
        owners = {
            package.name for package in packages.values()
            if str(package.directory) == directory
        }
        if owners:
            assert not result.full
            assert set(result.changed_packages) == owners
            assert owners <= set(result.impacted_packages)
        else:
            # Excluded upstream packages cannot disappear through a prose/ignore
            # rule: their vendor source changes require every workspace lane.
            assert result.full
            assert set(result.impacted_packages) == set(packages)



@pytest.mark.parametrize("relative_path", ("src/lib.rs", "Cargo.toml"))
def test_plonk_recursion_owner_selects_real_proof_consumers(relative_path: str) -> None:
    """Recursion changes retain the actual proof consumers in execution checks."""

    metadata = rust_ci.load_cargo_metadata(root=ROOT)
    manifest = rust_ci.load_lane_manifest()
    assert manifest.package_lane["iroha_plonk_recursion"] == "execution"
    result = rust_ci.classify_paths(
        [f"crates/iroha_plonk_recursion/{relative_path}"],
        metadata=metadata, manifest=manifest, root=ROOT,
    )
    assert result.changed_packages == ("iroha_plonk_recursion",)
    assert not result.foundation_only and not result.full
    assert {"iroha_plonk_recursion", "iroha_kagemusha_proof"} <= set(
        result.impacted_packages
    )
    assert {"iroha_plonk_recursion", "iroha_kagemusha_proof"} <= set(
        result.lane_packages["execution"]
    )


@pytest.mark.parametrize("package", ("axum-core", "bytes", "http-body-util"))
@pytest.mark.parametrize("relative_path", ("src/lib.rs", "Cargo.toml"))
def test_vendored_foundation_owner_selects_real_http_consumers(
    package: str, relative_path: str,
) -> None:
    """Vendored HTTP primitives select their consumers through package ownership."""

    metadata = rust_ci.load_cargo_metadata(root=ROOT)
    manifest = rust_ci.load_lane_manifest()
    assert manifest.package_lane[package] == "foundation"
    result = rust_ci.classify_paths(
        [f"vendor/{package}/{relative_path}"],
        metadata=metadata, manifest=manifest, root=ROOT,
    )
    assert result.changed_packages == (package,)
    assert result.foundation_only and not result.full
    assert {package, "iroha_torii", "irohad_lib", "irohad"} <= set(result.impacted_packages)
    assert package in result.lane_packages["foundation"]
    assert "iroha_torii" in result.lane_packages["node"]
    assert {"irohad_lib", "irohad"} <= set(result.deferred_packages)


@pytest.mark.parametrize("package, directory, lane, consumers", (
    ("aes", "vendor/aes", "foundation", {"aes", "iroha_zkp_vole", "iroha_parliament_ballot_proof", "iroha_sccp_rpc"}),
    ("iroha_aigis", "crates/iroha_aigis", "foundation", {"iroha_aigis", "iroha_crypto"}),
    ("iroha_private_swap_math", "crates/iroha_private_swap_math", "execution", {"iroha_private_swap_math", "iroha_core_privacy", "iroha_core"}),
    ("iroha_zkp_vole", "crates/iroha_zkp_vole", "execution", {"iroha_zkp_vole", "iroha_parliament_ballot_proof", "iroha_core_zk"}),
    ("iroha_parliament_ballot_proof", "crates/iroha_parliament_ballot_proof", "execution", {"iroha_parliament_ballot_proof", "iroha_core_zk"}),
    ("iroha_parliament_ballot", "crates/iroha_parliament_ballot", "execution", {"iroha_parliament_ballot"}),
    ("iroha_private_settlement", "crates/iroha_private_settlement", "services", {"iroha_private_settlement", "integration_tests"}),
))
@pytest.mark.parametrize("relative_path", ("src/lib.rs", "Cargo.toml"))
def test_current_crypto_and_proof_owners_select_real_consumers(
    package: str, directory: str, lane: str, consumers: set[str], relative_path: str,
) -> None:
    """Crypto and proof changes retain their actual consumer checks."""

    metadata = rust_ci.load_cargo_metadata(root=ROOT)
    manifest = rust_ci.load_lane_manifest()
    assert manifest.package_lane[package] == lane
    result = rust_ci.classify_paths(
        [f"{directory}/{relative_path}"], metadata=metadata, manifest=manifest, root=ROOT,
    )
    assert result.changed_packages == (package,)
    assert not result.full
    assert result.foundation_only == (lane == "foundation")
    assert consumers <= set(result.impacted_packages)
    assert package in result.lane_packages[lane]
    assert {"iroha_zkp_vole", "iroha_parliament_ballot_proof"}.intersection(consumers) <= set(
        result.lane_packages.get("execution", ())
    )


def test_native_filesystem_owner_selects_real_custody_consumers() -> None:
    """A native custody change selects its actual deployment and storage consumers."""

    metadata = rust_ci.load_cargo_metadata(root=ROOT)
    manifest = rust_ci.load_lane_manifest()
    assert manifest.package_lane["iroha_fs"] == "foundation"
    result = rust_ci.classify_paths(
        ["crates/iroha_fs/src/lib.rs"], metadata=metadata, manifest=manifest, root=ROOT,
    )
    assert result.changed_packages == ("iroha_fs",)
    assert result.foundation_only and not result.full
    assert {
        "iroha_fs", "iroha_contract_deploy", "iroha_deploy",
        "iroha_kagami", "iroha_storage_client",
    } <= set(result.impacted_packages)
    # Include the Windows crypto custody edge and its model consumer.
    # The derive tests also use iroha_config_base.
    assert result.lane_packages["foundation"] == (
        "iroha_config_base", "iroha_crypto", "iroha_derive", "iroha_fs",
        "iroha_model_base", "iroha_operation_journal", "iroha_telemetry",
    )
    assert "iroha_storage_client" in result.lane_packages["services"]
    assert "iroha_deploy" in result.lane_packages["node"]


@pytest.mark.parametrize("changed_path", (
    "crates/iroha_operation_journal/src/lib.rs",
    "crates/iroha_operation_journal/Cargo.toml",
))
def test_operation_journal_foundation_change_selects_real_storage_consumers(changed_path: str) -> None:
    """The shared storage owner retains Wallet and CLI checks while deferring network consumers."""

    metadata = rust_ci.load_cargo_metadata(root=ROOT)
    manifest = rust_ci.load_lane_manifest()
    assert manifest.package_lane["iroha_operation_journal"] == "foundation"
    result = rust_ci.classify_paths(
        [changed_path], metadata=metadata, manifest=manifest, root=ROOT,
    )
    assert result.changed_packages == ("iroha_operation_journal",)
    assert result.foundation_only and not result.full
    assert {
        "iroha_operation_journal", "iroha_wallet", "iroha_sccp_wallet",
        "iroha_musubi_service", "iroha_deploy", "irohad_lib", "irohad",
        "iroha_cli_lib", "iroha_cli", "iroha_test_network", "integration_tests",
    } <= set(result.impacted_packages)
    assert result.lane_packages["foundation"] == ("iroha_operation_journal",)
    assert "iroha_wallet" in result.lane_packages["node"]
    assert "iroha_deploy" in result.lane_packages["node"]
    assert "iroha_cli_lib" in result.lane_packages["node"]
    assert "iroha_cli" in result.lane_packages["node"]
    assert "iroha_musubi_service" in result.lane_packages["services"]
    assert "iroha_sccp_wallet" in result.lane_packages["services"]
    assert {
        "irohad_lib", "irohad", "iroha_test_network", "integration_tests",
    } <= set(result.deferred_packages)
    assert set(result.deferred_packages).isdisjoint(
        package for packages in result.lane_packages.values() for package in packages
    )
    assert {"consistency", "pytests", "sora_parliament_lifecycle"} <= set(result.deferred_consumers)
    assert result.binaries == () and not any(result.consumers.values())
    document = result.as_dict()
    assert document["binary_matrix"] == {"include": []}
    assert not document["has_binary_rust"] and not document["has_binaries"]
    assert document["has_binary_free_rust"]
    selected = tuple(package for packages in result.lane_packages.values() for package in packages)
    for command in rust_ci.commands_for_checks(selected, ("clippy", "build", "test", "doc")):
        if command.count("-p") == 1:
            assert command[1] in ("clippy", "doc") and "--workspace" not in command
            owner = command[command.index("-p") + 1]
            assert owner in {"iroha_core", "iroha_adoption_import"} and owner in selected
            continue
        assert "iroha_cli" in command and "iroha_wallet" in command
        assert "irohad" not in command and "irohad_lib" not in command
        assert "iroha_test_network" not in command and "integration_tests" not in command
        assert "--workspace" not in command


@pytest.mark.parametrize("kinds,propagate", [
    (["dev"], False), (["dev", "dev"], False), (["dev", None], True),
    (["dev", "build"], True), ([], True),
])
def test_only_dev_edges_stop_at_the_test_owner(tmp_path: Path, kinds, propagate) -> None:
    """Mixed build and target-specific uses must still select downstream packages."""

    metadata = _metadata(tmp_path)
    edge = metadata["resolve"]["nodes"][1]["deps"][0]
    edge["dep_kinds"] = [{"kind": kind} for kind in kinds]
    packages = rust_ci.workspace_packages(metadata, root=tmp_path)
    expected = {"base", "node"}
    if propagate:
        expected.add("integration")
    assert rust_ci.impacted_packages({"base"}, metadata, packages) == expected
    assert rust_ci.impacted_packages({"base", "node"}, metadata, packages) == {
        "base", "node", "integration"
    }


def test_package_change_expands_reverse_dependency_closure(tmp_path: Path) -> None:
    """A foundation edit selects its node and integration dependants."""

    result = rust_ci.classify_paths(
        ["crates/base/src/lib.rs"],
        metadata=_metadata(tmp_path),
        manifest=_manifest(),
        root=tmp_path,
    )
    assert result.changed_packages == ("base",)
    assert result.impacted_packages == ("base", "integration", "node")
    assert list(result.lane_packages) == ["foundation", "node", "integration"]
    assert result.full is False


def test_package_change_reaches_consumers_through_registry_dependencies(
    tmp_path: Path,
) -> None:
    """External adapters retain workspace consumers and package ID identity."""

    metadata = _metadata(tmp_path)
    base_id = metadata["workspace_members"][0]
    first_adapter = "registry+https://example.test/index#adapter@1.0.0"
    second_adapter = "registry+https://example.test/index#base@2.0.0"
    metadata["packages"].extend((
        {"id": first_adapter, "name": "adapter"},
        {"id": second_adapter, "name": "base"},
    ))
    metadata["resolve"]["nodes"][1]["deps"] = [
        {"name": "adapter", "pkg": first_adapter},
    ]
    metadata["resolve"]["nodes"].extend((
        {"id": first_adapter, "deps": [{"name": "base", "pkg": second_adapter}]},
        {"id": second_adapter, "deps": [{"name": "base", "pkg": base_id}]},
    ))
    result = rust_ci.classify_paths(
        ["crates/base/src/lib.rs"],
        metadata=metadata, manifest=_manifest(), root=tmp_path,
    )
    assert result.changed_packages == ("base",)
    assert result.impacted_packages == ("base", "integration", "node")
    assert result.lane_packages == {
        "foundation": ("base",), "node": ("node",), "integration": ("integration",),
    }
    assert result.foundation_only and not result.full


def test_deepest_nested_package_owns_path(tmp_path: Path) -> None:
    """Nested proc-macro-style packages override their parent's directory."""

    metadata = _metadata(tmp_path)
    nested_id = "path+file:///nested#0.1.0"
    metadata["workspace_members"].append(nested_id)
    metadata["packages"].append(
        {
            "id": nested_id,
            "name": "nested",
            "manifest_path": str(
                tmp_path / "crates" / "base" / "proc_macro" / "Cargo.toml"
            ),
        }
    )
    metadata["resolve"]["nodes"].append({"id": nested_id, "deps": []})
    manifest = rust_ci.LaneManifest(
        lanes={
            "foundation": ("base", "nested"),
            "node": ("node",),
            "integration": ("integration",),
        },
        generated_patterns=("target/**", "**/target/**"),
        all_patterns=("Cargo.toml",),
        ignore_patterns=("docs/**", "specs/**"),
        lane_patterns={"foundation": (), "node": (), "integration": ()},
    )
    result = rust_ci.classify_paths(
        ["crates/base/proc_macro/src/lib.rs"],
        metadata=metadata,
        manifest=manifest,
        root=tmp_path,
    )
    assert result.changed_packages == ("nested",)


@pytest.mark.parametrize("path", ("new_rust_root/file.rs", "crates/deleted/src/lib.rs"))
def test_unmapped_paths_fail_closed_to_all_packages(
    tmp_path: Path, path: str
) -> None:
    """Unknown or deleted package paths can never silently skip validation."""

    result = rust_ci.classify_paths(
        [path],
        metadata=_metadata(tmp_path),
        manifest=_manifest(),
        root=tmp_path,
    )
    assert result.full is True
    assert result.impacted_packages == ("base", "integration", "node")
    assert result.reasons == (f"unmapped path changed: {path}",)


def test_root_and_shared_inputs_select_all_packages(tmp_path: Path) -> None:
    """Root Cargo and shared fixture changes deliberately select all lanes."""

    result = rust_ci.classify_paths(
        ["fixtures/block.json"],
        metadata=_metadata(tmp_path),
        manifest=_manifest(),
        root=tmp_path,
    )
    assert result.full is True
    assert result.impacted_packages == ("base", "integration", "node")


def test_explicit_non_rust_path_can_skip_rust_lanes(tmp_path: Path) -> None:
    """A documented non-Rust path produces an empty, valid matrix."""

    result = rust_ci.classify_paths(
        ["specs/index.md"],
        metadata=_metadata(tmp_path),
        manifest=_manifest(),
        root=tmp_path,
    )
    assert result.has_rust is False
    assert result.as_dict()["matrix"] == {"include": []}


def test_multiple_lane_path_matches_fail_closed(tmp_path: Path) -> None:
    """Overlapping lane globs cannot silently narrow validation."""

    manifest = _manifest()
    manifest = rust_ci.LaneManifest(
        lanes=manifest.lanes,
        generated_patterns=manifest.generated_patterns,
        all_patterns=manifest.all_patterns,
        ignore_patterns=manifest.ignore_patterns,
        lane_patterns={
            "foundation": ("shared/**",),
            "node": ("shared/config/**",),
            "integration": (),
        },
    )
    result = rust_ci.classify_paths(
        ["shared/config/profile.toml"],
        metadata=_metadata(tmp_path),
        manifest=manifest,
        root=tmp_path,
    )

    assert result.full is True
    assert result.impacted_packages == ("base", "integration", "node")
    assert result.reasons == (
        "ambiguous lane mapping (foundation, node): shared/config/profile.toml",
    )


def test_generated_output_inside_package_never_seeds_compile_lane(
    tmp_path: Path,
) -> None:
    """Ignored build products do not become authored package changes."""

    result = rust_ci.classify_paths(
        ["crates/base/target/debug/generated.rs"],
        metadata=_metadata(tmp_path),
        manifest=_manifest(),
        root=tmp_path,
    )
    assert result.has_rust is False


def test_manifest_rejects_missing_duplicate_and_stale_packages(
    tmp_path: Path,
) -> None:
    """Package ownership drift fails before any affected checks are skipped."""

    broken = rust_ci.LaneManifest(
        lanes={
            "foundation": ("base", "base", "stale"),
            "node": ("node",),
        },
        generated_patterns=("target/**",),
        all_patterns=("Cargo.toml",),
        ignore_patterns=(),
        lane_patterns={"foundation": (), "node": ()},
    )
    with pytest.raises(rust_ci.ClassificationError) as error:
        rust_ci.validate_manifest(
            broken, rust_ci.workspace_packages(_metadata(tmp_path), root=tmp_path)
        )
    message = str(error.value)
    assert "multiple lanes" in message
    assert "missing from lanes" in message
    assert "absent from workspace" in message


def test_cargo_commands_are_locked_package_scoped_and_feature_complete() -> None:
    """Routed lint and docs retain feature coverage without widening package scope."""

    commands = rust_ci.commands_for_checks(
        ("base", "node"), ("clippy", "build", "test", "doc"),
        features_by_package={"base": ("json",), "node": ("runtime", "test-fixtures")},
    )
    assert len(commands) == 4
    for command in commands:
        assert command[0] == "cargo"
        assert "--locked" in command
        assert "--workspace" not in command
        assert command.count("-p") == 2
    assert commands[0][-3:] == ["--", "-D", "warnings"]
    assert "--all-targets" in commands[0]
    assert "--all-features" not in commands[0]
    assert commands[0][commands[0].index("--features") + 1] == "base/json,node/runtime,node/test-fixtures"
    assert "--no-fail-fast" in commands[2]
    assert "--no-deps" in commands[3]
    assert "--all-features" not in commands[3]
    assert commands[3][commands[3].index("--features") + 1] == "base/json,node/runtime,node/test-fixtures"


def test_cargo_command_rejects_untrusted_package_text() -> None:
    """Package arguments cannot become shell or Cargo option injection."""

    with pytest.raises(rust_ci.ClassificationError, match="invalid Cargo package"):
        rust_ci.commands_for_checks(("base;touch-output",), ("test",))


def test_github_output_is_compact_and_machine_readable(tmp_path: Path, monkeypatch, capsys) -> None:
    """The CLI emits the same matrices to stdout, the JSON file, and GitHub Actions."""

    result = rust_ci.classify_paths(
        ["crates/node/src/lib.rs"],
        metadata=_metadata(tmp_path),
        manifest=_manifest_with_binaries(),
        root=tmp_path,
    )
    monkeypatch.setattr(rust_ci, "_classification_from_args", lambda args: result)
    output = tmp_path / "github-output"
    report = tmp_path / "result.json"
    assert rust_ci.main(["classify", "--json-out", str(report), "--github-output", str(output)]) == 0
    assert report.read_text() == capsys.readouterr().out
    document = json.loads(report.read_text())
    values = dict(
        line.split("=", 1)
        for line in output.read_text(encoding="utf-8").splitlines()
    )
    assert values["has_rust"] == "true"
    assert values["full"] == "false"
    assert values["package_count"] == "2"
    assert values["run_consistency"] == "true"
    assert values["binaries"] == "iroha,iroha3d,kagami"
    for key in ("matrix", "binary_matrix", "binary_free_matrix", "standard_matrix", "swap_matrix"):
        assert " " not in values[key]
        assert json.loads(values[key]) == document[key]
    assert [entry["lane"] for entry in document["matrix"]["include"]] == ["node", "integration"]


def _manifest_with_binaries() -> Any:
    """Model a binary-free node package and a network integration consumer."""

    return replace(
        _manifest(),
        package_binaries={"integration": ("iroha", "iroha3d")},
        consumers={
            "consistency": rust_ci.BinaryConsumer(("node",), (), ("iroha", "kagami")),
            "kotodama_docs": rust_ci.BinaryConsumer((), ("specs/contracts/**",), ("koto",)),
            "pytests": rust_ci.BinaryConsumer(
                (), ("pytests/network/**",), ("iroha", "iroha3d", "kagami")
            ),
        },
    )


def test_split_matrices_partition_reverse_dependency_closure(tmp_path: Path) -> None:
    """Each selected package runs once, with binaries only for its own needs."""

    result = rust_ci.classify_paths(
        ["crates/base/src/lib.rs", "crates/node/src/lib.rs"], metadata=_metadata(tmp_path),
        manifest=_manifest_with_binaries(), root=tmp_path,
    )
    document = result.as_dict()
    assert document["binary_free_matrix"]["include"] == [
        {"lane": "foundation", "packages": "base", "package_count": 1},
        {"lane": "node", "packages": "node", "package_count": 1},
    ]
    assert document["binary_matrix"]["include"] == [
        {"lane": "integration", "packages": "integration", "package_count": 1}
    ]
    assert result.binaries == ("iroha", "iroha3d", "kagami")
    assert result.consumers == {"consistency": True, "kotodama_docs": False, "pytests": False}


def test_packages_in_one_lane_can_have_different_binary_requirements(tmp_path: Path) -> None:
    """Sharing a logical lane does not make every package wait for node builds."""

    manifest = replace(
        _manifest_with_binaries(),
        lanes={"node": ("base", "node", "integration")},
        lane_patterns={"node": ()},
    )
    document = rust_ci.classify_paths(
        ["crates/node/src/lib.rs"], metadata=_metadata(tmp_path), manifest=manifest, root=tmp_path,
    ).as_dict()
    assert document["binary_free_matrix"]["include"][0]["packages"] == "node"
    assert document["binary_matrix"]["include"][0]["packages"] == "integration"


@pytest.mark.parametrize("path", ("new/unknown.rs", "Cargo.toml"))
def test_full_and_unknown_changes_select_all_binary_consumers(tmp_path: Path, path: str) -> None:
    """Fail-closed routing selects all consumers and the complete binary union."""

    result = rust_ci.classify_paths(
        [path], metadata=_metadata(tmp_path), manifest=_manifest_with_binaries(), root=tmp_path,
    )
    assert result.full
    assert all(result.consumers.values())
    assert result.binaries == ("iroha", "iroha3d", "kagami", "koto")


@pytest.mark.parametrize(
    ("path", "binaries", "consumer"),
    (("specs/index.md", (), None), ("specs/contracts/example.ko", ("koto",), "kotodama_docs"),
     ("pytests/network/test_client.py", ("iroha", "iroha3d", "kagami"), "pytests")),
)
def test_non_rust_inputs_select_only_their_binary_consumer(
    tmp_path: Path, path: str, binaries: tuple[str, ...], consumer: str | None,
) -> None:
    """Documentation and Python changes can select artifacts without Rust lanes."""

    manifest = replace(
        _manifest_with_binaries(), ignore_patterns=("specs/**", "docs/**", "pytests/**")
    )
    result = rust_ci.classify_paths(
        [path], metadata=_metadata(tmp_path), manifest=manifest, root=tmp_path
    )
    assert not result.has_rust
    assert result.binaries == binaries
    assert {name for name, selected in result.consumers.items() if selected} == (
        {consumer} if consumer else set()
    )
    output = tmp_path / "outputs"
    rust_ci._write_github_output(output, result.as_dict())
    values = dict(line.split("=", 1) for line in output.read_text().splitlines())
    assert values["has_binary_free_rust"] == values["has_binary_rust"] == "false"
    assert values["has_binaries"] == str(bool(binaries)).lower()
    assert json.loads(values["binary_matrix"]) == {"include": []}


def test_checked_in_external_binary_requirements_are_package_scoped() -> None:
    """Only packages that start independent test nodes require release artifacts."""

    manifest = rust_ci.load_lane_manifest()
    assert manifest.daemon_packages == ("irohad", "irohad_lib")
    assert manifest.package_binaries == {
        "integration_tests": ("iroha", "iroha3d", "iroha3d_private_settlement_routes", "iroha3d_taira", "iroha_test_runtime_provider_broker", "kagami", "sorafs_cli"),
        "iroha_test_network": ("iroha", "iroha3d", "iroha3d_private_settlement_routes", "iroha3d_taira", "iroha_test_runtime_provider_broker", "kagami"),
        "izanami": ("iroha", "iroha3d"),
    }
    assert manifest.consumers["consistency"].binaries == ("iroha", "kagami")
    assert manifest.consumers["kotodama_docs"].binaries == ("koto",)


def test_compiler_documentation_consumer_covers_its_complete_source_inventory() -> None:
    """New or existing scanned compiler fences cannot evade the routed docs job."""

    inventory = json.loads((ROOT / "specs/kotodama_v1_docs.json").read_text())
    consumer = rust_ci.load_lane_manifest().consumers["kotodama_docs"]
    assert consumer.kotodama_document_inventory == "specs/kotodama_v1_docs.json"
    assert set(inventory["source_roots"]) == {"docs", "specs"}
    assert not rust_ci._matches("docs/ordinary-prose.md", consumer.paths)
    assert not rust_ci._matches("specs/ordinary-prose.md", consumer.paths)


def _git(root: Path, *arguments: str) -> str:
    """Operate only on a temporary documentation fixture repository."""

    return subprocess.run(
        ["git", *arguments], cwd=root, check=True, capture_output=True, text=True,
    ).stdout.strip()


@pytest.fixture
def executable_docs(tmp_path: Path, monkeypatch: pytest.MonkeyPatch):
    """Create independent Git history without importing caller configuration."""

    monkeypatch.setenv("GIT_CONFIG_GLOBAL", "/dev/null")
    monkeypatch.setenv("GIT_CONFIG_NOSYSTEM", "1")
    _git(tmp_path, "init", "-q")
    _git(tmp_path, "config", "user.name", "Documentation Routing Fixture")
    _git(tmp_path, "config", "user.email", "documentation-routing@example.invalid")
    (tmp_path / "specs").mkdir()
    (tmp_path / "docs").mkdir()
    inventory = "specs/kotodama_v1_docs.json"
    (tmp_path / inventory).write_text(json.dumps({
        "schema": 2, "normative_grammar": "specs/grammar.md",
        "source_documents": ["specs/grammar.md"], "source_roots": ["docs", "specs"],
    }))
    source = "```kotodama\nseiyaku Example {}\n```\n"
    (tmp_path / "specs/grammar.md").write_text(source)
    (tmp_path / "docs/example.md").write_text(source)
    (tmp_path / "docs/prose.md").write_text("# Ordinary prose\n")
    _git(tmp_path, "add", ".")
    _git(tmp_path, "commit", "-qm", "documentation fixture")
    manifest = replace(_manifest_with_binaries(), consumers={
        "kotodama_docs": rust_ci.BinaryConsumer((), (), ("koto",), inventory),
    })
    return tmp_path, manifest, source


@pytest.mark.parametrize("path,contents,selected", [
    ("docs/new.md", "# New prose\n", False),
    ("specs/new.md", "# New prose\n", False),
    ("docs/example.md", "New introduction\n\n```kotodama\nseiyaku Example {}\n```\nAfterword\n", False),
    ("docs/prose.md", None, False),
    ("docs/example.md", None, True),
    ("docs/example.md", "The executable example was removed.\n", True),
    ("docs/example.md", "```kotodama\nseiyaku Changed {}\n```\n", True),
    ("docs/example.md", "```ko zk\nseiyaku Example {}\n```\n", True),
    ("docs/new.mdx", "~~~ko\nseiyaku Added {}\n~~~\n", True),
    ("docs/new.md", "```sh\ncat > example.ko <<'KO'\nseiyaku Shell {}\nKO\n```\n", True),
    ("docs/new.md", "```kotodma\nseiyaku Typo {}\n```\n", True),
    ("docs/new.md", "```\nseiyaku Unlabelled {}\n```\n", True),
    ("docs/new.md", "```kotodama\nseiyaku Unterminated {}\n", True),
    ("docs/new.md", "```kotodama\n\n```\n", True),
    ("docs/history/retired.md", "```kotodama\nmalformed retired example\n", False),
])
def test_executable_document_routing_uses_source_and_git_history(
    executable_docs, path: str, contents: str | None, selected: bool,
) -> None:
    """Actual examples select Koto; prose and retired inputs request no binaries."""

    root, manifest, _ = executable_docs
    document = root / path
    if contents is None:
        document.unlink()
    else:
        document.parent.mkdir(parents=True, exist_ok=True)
        document.write_text(contents)
    result = rust_ci.classify_paths(
        [path], metadata=_metadata(root), manifest=manifest, root=root,
    )
    assert result.consumers["kotodama_docs"] is selected
    assert result.binaries == (("koto",) if selected else ())
    assert result.has_rust is False
    assert result.full is False


def test_committed_fence_deletion_is_compared_to_supplied_base(executable_docs) -> None:
    """A clean PR checkout must not hide code removed after its merge base."""

    root, manifest, _ = executable_docs
    base = _git(root, "rev-parse", "HEAD")
    (root / "docs/example.md").write_text("Only prose remains.\n")
    _git(root, "add", "docs/example.md")
    _git(root, "commit", "-qm", "remove executable example")
    paths = rust_ci.git_changed_paths(base, root=root)
    assert paths == ("docs/example.md",)
    result = rust_ci.classify_paths(
        paths, metadata=_metadata(root), manifest=manifest, root=root, base_revision=base,
    )
    assert result.binaries == ("koto",)
    assert "executable documentation source changed: docs/example.md" in result.reasons


@pytest.mark.parametrize("problem", ["missing_base", "unreadable_utf8", "escaping_symlink", "inventory_changed"])
def test_documentation_uncertainty_still_selects_compiler(executable_docs, problem: str) -> None:
    """Incomplete evidence cannot turn executable documentation into a skip."""

    root, manifest, _ = executable_docs
    path = "docs/prose.md"
    base = "HEAD"
    if problem == "missing_base":
        base = "missing-fixture-reference"
    elif problem == "unreadable_utf8":
        (root / path).write_bytes(b"\xff")
    elif problem == "escaping_symlink":
        (root / path).unlink()
        (root / path).symlink_to(root.parent / "outside.md")
    else:
        path = "specs/kotodama_v1_docs.json"
    result = rust_ci.classify_paths(
        [path], metadata=_metadata(root), manifest=manifest, root=root, base_revision=base,
    )
    assert result.binaries == ("koto",)
    assert result.reasons


def test_retired_directory_is_excluded_from_current_checker_inputs(executable_docs) -> None:
    """The retired-directory denylist excludes malformed obsolete examples."""

    root, _, _ = executable_docs
    retired = root / "docs/history/obsolete.md"
    retired.parent.mkdir(parents=True)
    retired.write_text("```kotodama\nthis obsolete fence was never terminated\n")
    checker = rust_ci.KOTODAMA_DOCS
    inventory = checker.load_document_set(root / "specs/kotodama_v1_docs.json", root)
    fences = checker.collect_source_fences(inventory, root)
    assert {fence.document for fence in fences} == {Path("docs/example.md"), Path("specs/grammar.md")}


def test_cli_passes_merge_base_to_executable_document_selection(monkeypatch: pytest.MonkeyPatch) -> None:
    """Path enumeration and source comparison use the same PR revision."""

    args = rust_ci.build_parser().parse_args(["classify", "--base", "fixture-main"])
    monkeypatch.setattr(rust_ci, "load_cargo_metadata", lambda **_: {})
    monkeypatch.setattr(rust_ci, "load_lane_manifest", lambda _: _manifest())
    monkeypatch.setattr(rust_ci, "git_changed_paths", lambda _: ("docs/deleted.md",))
    monkeypatch.setattr(rust_ci, "_run", lambda *_args, **_kwargs: subprocess.CompletedProcess([], 0, "base-commit\n"))
    monkeypatch.setattr(rust_ci, "classify_paths", lambda *args, **kwargs: kwargs)
    assert rust_ci._classification_from_args(args)["base_revision"] == "base-commit"


@pytest.mark.parametrize("inventory", [0, False, "", "../outside.json", "/outside.json", "./specs/docs.json", "specs/docs.md"])
def test_consumer_rejects_invalid_document_inventory_paths(tmp_path: Path, inventory) -> None:
    """A malformed source selector cannot quietly become a prose-only skip."""

    text = rust_ci.DEFAULT_MANIFEST.read_text().replace(
        'kotodama_document_inventory = "specs/kotodama_v1_docs.json"',
        f"kotodama_document_inventory = {json.dumps(inventory)}",
    )
    manifest = tmp_path / "lanes.toml"
    manifest.write_text(text)
    with pytest.raises(rust_ci.ClassificationError):
        rust_ci.load_lane_manifest(manifest)


def test_misspelled_consumer_source_selector_is_rejected(tmp_path: Path) -> None:
    """Unknown consumer fields fail closed instead of disabling source scanning."""

    manifest = tmp_path / "lanes.toml"
    manifest.write_text(rust_ci.DEFAULT_MANIFEST.read_text().replace(
        "kotodama_document_inventory =", "kotodama_doc_inventory =",
    ))
    with pytest.raises(rust_ci.ClassificationError, match="unknown fields"):
        rust_ci.load_lane_manifest(manifest)


@pytest.mark.parametrize("binary", ("unknown", "iroha;touch-output", "--workspace"))
def test_invalid_binary_requirements_fail_before_build(binary: str) -> None:
    """The artifact selection cannot inject package names or Cargo options."""

    with pytest.raises(rust_ci.ClassificationError, match="binary artifacts"):
        rust_ci._binary_names([binary], "test")


def test_unknown_binary_requirement_owner_is_rejected(tmp_path: Path) -> None:
    """A stale consumer package cannot silently stop requesting its binaries."""

    manifest = replace(_manifest(), package_binaries={"removed": ("iroha",)})
    with pytest.raises(rust_ci.ClassificationError, match="unknown packages"):
        rust_ci.validate_manifest(
            manifest, rust_ci.workspace_packages(_metadata(tmp_path), root=tmp_path)
        )


def test_unknown_daemon_owner_is_rejected(tmp_path: Path) -> None:
    """A misspelled deferred daemon package cannot silently disable the foundation tier."""

    manifest = replace(_manifest(), daemon_packages=("removed",))
    with pytest.raises(rust_ci.ClassificationError, match="unknown packages"):
        rust_ci.validate_manifest(
            manifest, rust_ci.workspace_packages(_metadata(tmp_path), root=tmp_path)
        )


def test_selected_binaries_build_once_and_stage_only_requested_outputs(
    tmp_path: Path, monkeypatch: Any
) -> None:
    """Artifact staging uses one locked build and excludes unrelated executable outputs."""

    calls = []
    def fake_run(command: Any, **kwargs: Any) -> None:
        calls.append((command, kwargs))
        target = Path(command[command.index("--target-dir") + 1]) / "release"
        target.mkdir(parents=True)
        for name, artifact in rust_ci.BINARY_ARTIFACTS.items():
            if artifact.target_group == "shipping":
                (target / artifact.binary).write_text(name)
    monkeypatch.setattr(rust_ci, "_run", fake_run)
    output = tmp_path / "artifacts"
    rust_ci.build_binaries(("koto", "iroha"), output, root=tmp_path)
    assert len(calls) == 1
    command, options = calls[0]
    assert command == [
        "cargo", "build", "--locked", "--release",
        "--target-dir", str(tmp_path / "target/ci-binaries/shipping"),
        "-p", "iroha_cli", "--bin", "iroha", "-p", "kotodama_toolchain", "--bin", "koto",
    ]
    assert options == {"cwd": tmp_path, "capture_output": False}
    assert sorted(path.name for path in output.iterdir()) == ["iroha", "koto"]
    with pytest.raises(rust_ci.ClassificationError, match="already exists"):
        rust_ci.build_binaries(("iroha",), output, root=tmp_path)
    assert len(calls) == 1


def _real_owner_routing_fixture(root: Path) -> tuple[dict[str, Any], Any]:
    """Use checked-in owners with explicit foundation-to-network reverse edges."""

    manifest = rust_ci.load_lane_manifest()
    # Executable document parsing has its own real-source tests above. This
    # graph fixture isolates package routing without a temporary docs checkout.
    manifest = replace(manifest, consumers={
        name: replace(consumer, kotodama_document_inventory=None)
        for name, consumer in manifest.consumers.items()
    })
    names = sorted(manifest.package_lane)
    ids = {name: f"path+file:///{name}#0.1.0" for name in names}
    dependencies = {
        "iroha_core": ("iroha_crypto", "norito"),
        "iroha": ("iroha_core",),
        "iroha_cli": ("iroha",),
        "irohad": ("iroha_core",),
        "iroha_test_network": ("iroha", "iroha_core"),
        "integration_tests": ("iroha_test_network",),
    }
    return {
        "workspace_members": list(ids.values()),
        "packages": [{
            "id": ids[name], "name": name,
            "manifest_path": str(root / (
                name if name == "integration_tests" else f"crates/{name}"
            ) / "Cargo.toml"),
        } for name in names],
        "resolve": {"nodes": [{
            "id": ids[name],
            "deps": [{"name": dependency, "pkg": ids[dependency]}
                     for dependency in dependencies.get(name, ())],
        } for name in names]},
    }, manifest


@pytest.mark.parametrize("owner", ("iroha_crypto", "norito"))
def test_known_foundation_changes_defer_network_reverse_dependants(tmp_path: Path, owner: str) -> None:
    """Real foundation owners retain the binary-free closure without daemon prebuilds."""

    metadata, manifest = _real_owner_routing_fixture(tmp_path)
    assert manifest.package_lane[owner] == "foundation"
    result = rust_ci.classify_paths(
        [f"crates/{owner}/src/lib.rs"], metadata=metadata, manifest=manifest, root=tmp_path,
    )
    document = result.as_dict()
    assert result.foundation_only and not result.full
    assert result.impacted_packages == tuple(sorted((
        owner, "iroha_core", "iroha", "iroha_cli", "irohad",
        "iroha_test_network", "integration_tests",
    )))
    assert result.lane_packages == {
        "foundation": (owner,),
        "node": ("iroha", "iroha_cli", "iroha_core"),
    }
    assert result.deferred_packages == ("integration_tests", "iroha_test_network", "irohad")
    assert set(result.deferred_consumers) == {
        "consistency", "pytests", "sora_parliament_lifecycle",
    }
    assert result.binaries == () and not any(result.consumers.values())
    assert document["binary_matrix"] == {"include": []}
    assert not document["has_binary_rust"] and not document["has_binaries"]
    assert document["has_binary_free_rust"]
    selected = tuple(package for packages in result.lane_packages.values() for package in packages)
    commands = rust_ci.commands_for_checks(selected, ("clippy", "build", "test", "doc"))
    for command in commands:
        if command.count("-p") == 1:
            assert command[1] in ("clippy", "doc") and "--workspace" not in command
            owner = command[command.index("-p") + 1]
            assert owner in {"iroha_core", "iroha_adoption_import"} and owner in selected
            continue
        assert "irohad" not in command and "--workspace" not in command
        assert "iroha_cli" in command and "iroha_core" in command


@pytest.mark.parametrize("owner", ("iroha_crypto", "norito"))
def test_mixed_foundation_and_network_changes_select_complete_artifact_union(tmp_path: Path, owner: str) -> None:
    """Adding a network owner restores its entire affected network/corridor tier."""

    metadata, manifest = _real_owner_routing_fixture(tmp_path)
    result = rust_ci.classify_paths(
        [f"crates/{owner}/src/lib.rs", "crates/iroha_test_network/src/lib.rs"],
        metadata=metadata, manifest=manifest, root=tmp_path,
    )
    assert not result.foundation_only and not result.full
    assert result.deferred_packages == result.deferred_consumers == ()
    assert "irohad" in result.lane_packages["node"]
    assert result.binaries == ("iroha", "iroha3d", "iroha3d_private_settlement_routes", "iroha3d_taira", "iroha_test_runtime_provider_broker", "kagami", "sorafs_cli")
    assert result.as_dict()["binary_matrix"]["include"] == [
        {"lane": "node", "packages": "iroha_test_network", "package_count": 1},
        *_integration_rows(),
    ]
    assert result.consumers["sora_parliament_lifecycle"]


def test_foundation_and_direct_python_input_retains_python_network_consumer(tmp_path: Path) -> None:
    """The foundation tier cannot hide another directly changed network input."""

    metadata, manifest = _real_owner_routing_fixture(tmp_path)
    result = rust_ci.classify_paths(
        ["crates/norito/src/lib.rs", "pytests/iroha_torii_tests/test_status.py"],
        metadata=metadata, manifest=manifest, root=tmp_path,
    )
    assert result.consumers["pytests"]
    assert result.binaries == ("iroha", "iroha3d", "kagami")
    assert "pytests" not in result.deferred_consumers


@pytest.mark.parametrize("path", (
    "docs/ordinary-prose.md", "specs/ordinary-prose.md",
    "crates/iroha/README.md", "crates/iroha_cli/README.md", "crates/norito/README.md",
    "defaults/README.md", "pytests/iroha_torii_tests/README.md",
))
def test_prose_only_changes_select_no_daemon_or_qualified_corridor(tmp_path: Path, path: str) -> None:
    """A prose-only PR selects neither downloaded nor separately qualified daemons."""

    metadata, manifest = _real_owner_routing_fixture(tmp_path)
    result = rust_ci.classify_paths([path], metadata=metadata, manifest=manifest, root=tmp_path)
    assert not result.has_rust
    assert result.binaries == ()
    assert not any(result.consumers.values())


@pytest.mark.parametrize("path", ("new/unknown.rs", "Cargo.toml"))
def test_full_selection_includes_isolated_and_qualified_daemon_owners(tmp_path: Path, path: str) -> None:
    """Unknown changes and the ci/full input retain every explicit binary owner."""

    metadata, manifest = _real_owner_routing_fixture(tmp_path)
    result = rust_ci.classify_paths([path], metadata=metadata, manifest=manifest, root=tmp_path)
    assert result.full and not result.foundation_only
    assert result.binaries == tuple(sorted(rust_ci.BINARY_ARTIFACTS))
    assert all(result.consumers.values())
    assert result.deferred_packages == result.deferred_consumers == ()


@pytest.mark.parametrize("name", ("sora_parliament_lifecycle",))
def test_qualified_runner_has_its_own_explicit_selection_and_binary_owner(tmp_path: Path, name: str) -> None:
    """Runner ownership remains explicit even without the broad shared-CI fallback."""

    metadata, manifest = _real_owner_routing_fixture(tmp_path)
    manifest = replace(manifest, all_patterns=(), ignore_patterns=("ci/**",))
    consumer = manifest.consumers[name]
    assert consumer.binaries == ()
    assert consumer.qualified_runner == f"ci/check_{name}.sh"
    assert (ROOT / consumer.qualified_runner).is_file()
    result = rust_ci.classify_paths(
        [consumer.qualified_runner], metadata=metadata, manifest=manifest, root=tmp_path,
    )
    assert not result.full and not result.has_rust
    assert result.binaries == ()
    assert {name for name, selected in result.consumers.items() if selected} == {name}


@pytest.mark.parametrize("runner", ("../outside.sh", "/ci/run.sh", "ci/run.py", "scripts/run.sh", ""))
def test_qualified_runner_must_name_a_repository_ci_shell_owner(tmp_path: Path, runner: str) -> None:
    """Invalid qualified owners cannot turn missing artifacts into a successful empty union."""

    path = tmp_path / "lanes.toml"
    path.write_text(rust_ci.DEFAULT_MANIFEST.read_text().replace(
        'qualified_runner = "ci/check_sora_parliament_lifecycle.sh"',
        f"qualified_runner = {json.dumps(runner)}",
    ))
    with pytest.raises(rust_ci.ClassificationError):
        rust_ci.load_lane_manifest(path)


def test_qualified_consumer_cannot_mix_downloaded_binary_ownership(tmp_path: Path) -> None:
    """A separately qualified bundle cannot silently substitute PR shipping artifacts."""

    path = tmp_path / "lanes.toml"
    path.write_text(rust_ci.DEFAULT_MANIFEST.read_text().replace(
        'binaries = []\nqualified_runner', 'binaries = ["iroha3d"]\nqualified_runner', 1,
    ))
    with pytest.raises(rust_ci.ClassificationError, match="cannot mix"):
        rust_ci.load_lane_manifest(path)


def test_empty_binary_union_requires_an_explicit_qualified_owner(tmp_path: Path) -> None:
    """An accidental empty artifact list still fails before any binary build."""

    path = tmp_path / "lanes.toml"
    path.write_text(rust_ci.DEFAULT_MANIFEST.read_text().replace(
        'qualified_runner = "ci/check_sora_parliament_lifecycle.sh"\n', "", 1,
    ))
    with pytest.raises(rust_ci.ClassificationError, match="binary artifacts"):
        rust_ci.load_lane_manifest(path)


def test_publication_cli_artifact_retains_required_feature_owners(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Network publication runs the actual orchestrator CLI with all binary features."""

    calls = []

    def fake_run(command: list[str], **kwargs: Any) -> None:
        calls.append(command)
        target = Path(command[command.index("--target-dir") + 1]) / "release"
        target.mkdir(parents=True)
        (target / "sorafs_cli").write_bytes(b"publication CLI")

    monkeypatch.setattr(rust_ci, "_run", fake_run)
    output = tmp_path / "artifacts"
    rust_ci.build_binaries(("sorafs_cli",), output, root=tmp_path)
    assert calls == [[
        "cargo", "build", "--locked", "--release", "--target-dir",
        str(tmp_path / "target/ci-binaries/shipping"),
        "-p", "sorafs_orchestrator", "--bin", "sorafs_cli", "--features",
        "sorafs_orchestrator/cli-orchestrator,sorafs_orchestrator/moderation-grpc",
    ]]
    assert (output / "sorafs_cli").read_bytes() == b"publication CLI"


def test_route_control_artifact_build_and_staging_preserve_shipping_identity(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Same-named daemon binaries retain separate feature graphs, directories, and output bytes."""

    calls = []
    def fake_run(command: list[str], **kwargs: Any) -> None:
        calls.append(command)
        target = Path(command[command.index("--target-dir") + 1]) / "release"
        target.mkdir(parents=True)
        (target / "iroha3d").write_bytes(
            b"route-control daemon" if "--features" in command else b"shipping daemon"
        )
    monkeypatch.setattr(rust_ci, "_run", fake_run)
    output = tmp_path / "artifacts"
    rust_ci.build_binaries(("iroha3d", "iroha3d_private_settlement_routes"), output, root=tmp_path)
    assert calls == [
        ["cargo", "build", "--locked", "--release", "--target-dir",
         str(tmp_path / "target/ci-binaries/private-settlement-route-control"),
         "-p", "irohad", "--bin", "iroha3d", "--features", "irohad/test-network-private-settlement-route-control"],
        ["cargo", "build", "--locked", "--release", "--target-dir",
         str(tmp_path / "target/ci-binaries/shipping"), "-p", "irohad", "--bin", "iroha3d"],
    ]
    assert sorted(path.name for path in output.iterdir()) == ["iroha3d", "iroha3d_private_settlement_routes"]
    assert (output / "iroha3d").read_bytes() == b"shipping daemon"
    assert (output / "iroha3d_private_settlement_routes").read_bytes() == b"route-control daemon"


def test_taira_beacon_launcher_and_disposable_broker_build_separately(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Build the ordinary launcher and feature-isolated broker from their own targets."""

    calls = []

    def build(command: list[str], **kwargs: Any) -> None:
        calls.append(command)
        target = Path(command[command.index("--target-dir") + 1])
        (target / "release").mkdir(parents=True)
        (target / "release" / command[command.index("--bin") + 1]).write_text(target.name)

    monkeypatch.setattr(rust_ci, "_run", build)
    output = tmp_path / "artifacts"
    broker = "iroha_test_runtime_provider_broker"
    rust_ci.build_binaries(("iroha3d_taira", broker), output, root=tmp_path)
    assert [cmd[cmd.index("-p"):] for cmd in calls] == [
        ["-p", "irohad", "--bin", broker, "--features", "irohad/test-network-disposable-broker"],
        ["-p", "irohad", "--bin", "iroha3d_taira"],
    ]
    assert (output / "iroha3d_taira").read_text() == "shipping"
    assert (output / broker).read_text() == "disposable-broker"


def test_isolated_build_failure_never_publishes_a_partial_binary_bundle(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch,
) -> None:
    """No artifact directory is published when one required build fails."""

    def fail_run(*args: Any, **kwargs: Any) -> None:
        raise rust_ci.ClassificationError("isolated compile failed")
    monkeypatch.setattr(rust_ci, "_run", fail_run)
    output = tmp_path / "artifacts"
    with pytest.raises(rust_ci.ClassificationError, match="isolated compile failed"):
        rust_ci.build_binaries(("iroha3d", "iroha3d_private_settlement_routes"), output, root=tmp_path)
    assert not output.exists()


@pytest.mark.parametrize("directory", ("python/node", "tools/node"))
def test_rust_ownership_still_precedes_non_prose_directory_ignores(tmp_path: Path, directory: str) -> None:
    """Skipping nested README prose does not hide Rust packages under ignored SDK/tool roots."""

    metadata = _metadata(tmp_path)
    metadata["packages"][1]["manifest_path"] = str(tmp_path / directory / "Cargo.toml")
    manifest = replace(_manifest(), ignore_patterns=("python/**", "tools/**"))
    result = rust_ci.classify_paths(
        [f"{directory}/src/lib.rs"], metadata=metadata, manifest=manifest, root=tmp_path,
    )
    assert result.changed_packages == ("node",)
    assert result.impacted_packages == ("integration", "node")
    assert result.has_rust


def test_isolated_only_union_does_not_build_shipping_daemon(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    """Selecting only the control artifact never widens to a shipping build."""

    calls = []
    def fake_run(command: list[str], **kwargs: Any) -> None:
        calls.append(command)
        target = Path(command[command.index("--target-dir") + 1]) / "release"
        target.mkdir(parents=True)
        (target / "iroha3d").write_bytes(b"control only")
    monkeypatch.setattr(rust_ci, "_run", fake_run)
    output = tmp_path / "artifacts"
    rust_ci.build_binaries(("iroha3d_private_settlement_routes",), output, root=tmp_path)
    assert len(calls) == 1
    assert calls[0][-2:] == ["--features", "irohad/test-network-private-settlement-route-control"]
    assert sorted(path.name for path in output.iterdir()) == ["iroha3d_private_settlement_routes"]
    assert (output / "iroha3d_private_settlement_routes").read_bytes() == b"control only"
    assert not (tmp_path / "target/ci-binaries/shipping").exists()


def _feature_workspace(tmp_path: Path, features: str, dependencies: str = "") -> Path:
    """Construct only manifest inputs; no Cargo or compiler is invoked."""

    (tmp_path / "Cargo.toml").write_text('[workspace]\nmembers = ["model"]\n')
    package = tmp_path / "model"
    package.mkdir()
    (package / "Cargo.toml").write_text(
        '[package]\nname = "iroha_data_model"\nversion = "0.0.0"\n'
        + dependencies + '[features]\n' + features
    )
    return tmp_path


def test_supported_feature_matrix_preserves_all_current_nonmutation_features() -> None:
    """Canonical governance is unconditional; optional implementations retain coverage."""

    inventory = rust_ci.workspace_check_features(ROOT)
    for package in rust_ci.MUTATION_FEATURE_OWNERS:
        assert "mutation-testing" not in inventory[package]
    assert "governance" not in inventory["iroha_data_model"]
    assert {"application-model", "transparent_api", "test-fixtures",
            "fault_injection"} <= set(inventory["iroha_data_model"])
    assert {"iroha-core-tests", "node", "simd", "zk-preverify",
            "test-network-private-settlement-evidence",
            "test-network-parliament-signers"} <= set(inventory["iroha_core"])
    # Native STARK/FRI verification is compiled into every build: no package has a feature for it.
    for package in ("iroha_core", "iroha_core_zk", "iroha_core_privacy", "iroha_torii", "irohad_lib"):
        assert not {"zk-stark", "proofs-stark", "proofs-full"} & set(inventory[package]), package
    assert "sim" in inventory["iroha_sumeragi"]
    assert "test-network-disposable-broker" in inventory["irohad_lib"]
    expected = {f"{package}/{feature}" for package, names in inventory.items() for feature in names}
    offline = {"iroha_core/taira-cut", "iroha_adoption_import/cut-run"}
    assert offline <= expected
    for check in ("clippy", "doc"):
        shared, core, runner = rust_ci.commands_for_checks(
            tuple(sorted(inventory)), (check,), features_by_package=inventory, workspace=True,
        )
        assert "--workspace" in shared and "-p" not in shared
        assert set(shared[shared.index("--features") + 1].split(",")) == expected - offline
        for command, owner in ((core, "iroha_core"), (runner, "iroha_adoption_import")):
            assert "--workspace" not in command and command.count("-p") == 1
            assert command[command.index("-p") + 1] == owner
            assert set(command[command.index("--features") + 1].split(",")) == {
                f"{owner}/{feature}" for feature in inventory[owner]
            }
        for command in (shared, core, runner):
            selected = command[command.index("--features") + 1].split(",")
            assert not any(feature.endswith("/mutation-testing") for feature in selected)


@pytest.mark.parametrize("owner,feature", [
    ("iroha_core", "taira-cut"), ("iroha_adoption_import", "cut-run"),
])
def test_cut_diagnostics_are_separate_even_for_indirect_node_dependencies(owner, feature):
    """Preserve lint, rustdoc and ordinary test coverage without a cut-enabled node."""
    packages = (owner, "iroha_test_network")
    inventory = {owner: (feature, "ordinary"), "iroha_test_network": ()}
    lint, cut_lint, build, test, doc, cut_doc = rust_ci.commands_for_checks(
        packages, ("clippy", "build", "test", "doc"), features_by_package=inventory,
    )
    for command in (lint, doc):
        assert command[command.index("--features") + 1] == f"{owner}/ordinary"
        assert command.count("-p") == 2 and "iroha_test_network" in command
    assert [cut_lint, cut_doc] == rust_ci.commands_for_checks(
        (owner,), ("clippy", "doc"), features_by_package=inventory,
    )
    assert "--all-targets" in cut_lint and cut_lint[-3:] == ["--", "-D", "warnings"]
    assert "--no-deps" in cut_doc
    for command in (cut_lint, cut_doc):
        assert command.count("-p") == 1 and "iroha_test_network" not in command
        assert f"{owner}/{feature}" in command[command.index("--features") + 1].split(",")
    assert [build, test] == rust_ci.commands_for_checks(
        packages, ("build", "test"), features_by_package=inventory,
    )


def test_feature_matrix_includes_implicit_optional_and_explicit_dep_aliases(tmp_path: Path) -> None:
    root = _feature_workspace(
        tmp_path, 'default = ["governance"]\ngovernance = []\n'
        'private = ["dep:hidden"]\nexplicit = ["dep:explicit"]\nmutation-testing = []\n',
        '[dependencies]\nimplicit = { version = "1", optional = true }\n'
        'hidden = { version = "1", optional = true }\n'
        'explicit = { version = "1", optional = true }\n',
    )
    assert rust_ci.workspace_check_features(root) == {
        "iroha_data_model": ("default", "explicit", "governance", "implicit", "private")
    }


@pytest.mark.parametrize("forward", ('"mutation-testing"', '"iroha_core/mutation-testing"',
                                      '"iroha_core?/mutation-testing"'))
def test_supported_feature_forwarding_mutation_refuses_before_spawn(tmp_path: Path, forward: str) -> None:
    root = _feature_workspace(tmp_path, f'default = []\nmutation-testing = []\nshipping = [{forward}]\n')
    with pytest.raises(rust_ci.ClassificationError, match="forwards a test-only mutation"):
        rust_ci.workspace_check_features(root)


def test_dependency_mutation_forwarding_refuses_before_spawn(tmp_path: Path) -> None:
    root = _feature_workspace(tmp_path, 'default = []\n',
                              '[dependencies]\nmodel = { version = "1", features = ["mutation-testing"] }\n')
    with pytest.raises(rust_ci.ClassificationError, match="dependency forwards"):
        rust_ci.workspace_check_features(root)


def test_unknown_mutation_feature_owner_requires_review(tmp_path: Path) -> None:
    root = _feature_workspace(tmp_path, 'mutation-testing = []\n')
    manifest = root / "model/Cargo.toml"
    manifest.write_text(manifest.read_text().replace('name = "iroha_data_model"', 'name = "unreviewed"'))
    with pytest.raises(rust_ci.ClassificationError, match="unreviewed mutation feature owner"):
        rust_ci.workspace_check_features(root)


@pytest.mark.parametrize("inherited", (False, True))
@pytest.mark.parametrize("target_specific", (False, True))
def test_mutation_owner_self_dev_dependency_is_rejected(
    tmp_path: Path, inherited: bool, target_specific: bool,
) -> None:
    """Self dev edges force an ordinary library build even for owning libtests."""

    table = "target.'cfg(unix)'.dev-dependencies" if target_specific else "dev-dependencies"
    dependency = ('{ workspace = true }' if inherited else
                  '{ package = "iroha_data_model", path = ".", features = ["test-fixtures"] }')
    root = _feature_workspace(
        tmp_path, 'default = []\nmutation-testing = []\ntest-fixtures = []\n',
        f'[{table}]\nfixture_owner = {dependency}\n',
    )
    if inherited:
        manifest = root / "Cargo.toml"
        manifest.write_text(manifest.read_text() +
                            '[workspace.dependencies]\nfixture_owner = '
                            '{ package = "iroha_data_model", path = "model", features = ["test-fixtures"] }\n')
    with pytest.raises(rust_ci.ClassificationError, match="self dev-dependency"):
        rust_ci.workspace_check_features(root)


@pytest.mark.parametrize("workspace", (False, True))
def test_torii_test_commands_keep_explicit_integration_fixtures(workspace: bool) -> None:
    """The complete test route enables fixtures without enabling them in builds."""

    build, test = rust_ci.commands_for_checks(
        ("iroha_core", "iroha_torii"), ("build", "test"), workspace=workspace,
    )
    assert "--features" not in build
    assert test[test.index("--features") + 1] == "iroha_torii/test-fixtures,iroha_core/dev-tools"
    assert ("--workspace" in test) is workspace
    assert "mutation-testing" not in " ".join(test)
    torii, = rust_ci.commands_for_checks(("iroha_torii",), ("test",), workspace=workspace)
    assert torii[torii.index("--features") + 1] == "iroha_torii/test-fixtures"
    other, = rust_ci.commands_for_checks(("iroha_data_model",), ("test",), workspace=workspace)
    assert "--features" not in other


@pytest.mark.parametrize("workspace", (False, True))
def test_gated_executable_owners_test_their_dev_tools_targets(workspace: bool) -> None:
    """Test routes compile optional executables whose unit tests live in the binary."""

    build, test = rust_ci.commands_for_checks(
        ("iroha_core", "iroha_native_source_delivery", "iroha_release_bundle", "iroha_torii",
         "iroha_adoption_import"),
        ("build", "test"), workspace=workspace,
    )
    assert "--features" not in build
    assert test[test.index("--features") + 1] == (
        "iroha_torii/test-fixtures,iroha_release_bundle/dev-tools,"
        "iroha_native_source_delivery/dev-tools,iroha_core/dev-tools,"
        "iroha_adoption_import/adoption-tools"
    )
    only, = rust_ci.commands_for_checks(("iroha_release_bundle",), ("test",), workspace=workspace)
    assert only[only.index("--features") + 1] == "iroha_release_bundle/dev-tools"
    adoption, = rust_ci.commands_for_checks(("iroha_adoption_import",), ("test",), workspace=workspace)
    assert adoption[adoption.index("--features") + 1] == "iroha_adoption_import/adoption-tools"


@pytest.mark.parametrize("inventory", ({}, {"iroha_data_model": ("mutation-testing",)},
                                       {"iroha_data_model": ("governance", "governance")}))
def test_missing_mutated_or_duplicate_feature_inventory_is_refused(inventory) -> None:
    with pytest.raises(rust_ci.ClassificationError):
        rust_ci.commands_for_checks(("iroha_data_model",), ("clippy",), features_by_package=inventory)


def test_workspace_and_package_cli_selections_are_exclusive() -> None:
    parser = rust_ci.build_parser()
    assert parser.parse_args(["run", "--workspace", "--checks", "doc"]).workspace
    with pytest.raises(SystemExit):
        parser.parse_args(["run", "--workspace", "--packages", "iroha_data_model"])


def test_run_checks_forwards_exact_workspace_feature_matrix_without_children(tmp_path: Path, monkeypatch) -> None:
    root = _feature_workspace(tmp_path, 'default = ["governance"]\ngovernance = []\nmutation-testing = []\n')
    calls = []
    monkeypatch.setattr(rust_ci, "_run", lambda command, **kwargs: calls.append((command, kwargs)))
    rust_ci.run_checks((), ("clippy", "doc"), root=root, workspace=True)
    assert len(calls) == 2
    for command, kwargs in calls:
        assert "--workspace" in command and "--all-features" not in command
        assert command[command.index("--features") + 1] == "iroha_data_model/default,iroha_data_model/governance"
        assert kwargs["cwd"] == root
    assert calls[0][0][-3:] == ["--", "-D", "warnings"]
    assert "--all-targets" in calls[0][0] and "--no-deps" in calls[1][0]


@pytest.mark.parametrize("dry_run", (False, True))
def test_local_checks_share_the_existing_wrapper_without_changing_feature_coverage(
    tmp_path: Path, monkeypatch, capsys, dry_run: bool,
) -> None:
    """Local checks reuse one target and preserve each check's exact feature policy."""
    root = _feature_workspace(tmp_path, 'default = ["governance"]\ngovernance = []\n')
    checks = ("clippy", "build", "test")
    commands = rust_ci.commands_for_checks(
        ("iroha_data_model",), checks,
        features_by_package=rust_ci.workspace_check_features(root),
    )
    calls = []
    monkeypatch.setattr(rust_ci, "_run", lambda command, **kwargs: calls.append((command, kwargs)))
    rust_ci.run_checks(("iroha_data_model",), checks, root=root, local=True, dry_run=dry_run)
    output = capsys.readouterr().out
    expected_prefix = [str(root / "scripts/cargo_fast.sh"),
                       "--stable-local-metadata", "--incremental", "--"]
    if dry_run:
        assert not calls
        assert output.count(str(root / "scripts/cargo_fast.sh")) == len(checks)
    else:
        assert [command for command, _ in calls] == [
            [*expected_prefix, *command[1:]] for command in commands
        ]
        assert all(kwargs == {"cwd": root, "capture_output": False} for _, kwargs in calls)
    assert "--target-dir" not in output and "--target-slot" not in output


def test_local_check_cli_selects_the_local_runner(monkeypatch) -> None:
    """The contributor entry point opts in without changing other callers."""
    calls = []
    monkeypatch.setattr(rust_ci, "run_checks", lambda *args, **kwargs: calls.append((args, kwargs)))
    assert rust_ci.main(["run", "--local", "--packages", "iroha_core", "--checks", "test"]) == 0
    assert calls == [((("iroha_core",), ("test",)),
                     {"dry_run": False, "workspace": False, "local": True})]


def test_feature_matrix_includes_target_optional_edges_and_suppresses_dep_globally(tmp_path: Path) -> None:
    root = _feature_workspace(tmp_path, 'default = []\nunused = ["dep:hidden"]\n')
    manifest = root / "model/Cargo.toml"
    manifest.write_text(manifest.read_text() +
                        "[target.'cfg(unix)'.dependencies]\n"
                        'native = { version = "1", optional = true }\n'
                        'hidden = { version = "1", optional = true }\n')
    assert rust_ci.workspace_check_features(root) == {
        "iroha_data_model": ("default", "native", "unused")
    }


def test_inherited_dependency_mutation_is_refused_before_spawn(tmp_path: Path) -> None:
    root = _feature_workspace(tmp_path, 'default = []\n',
                              '[dependencies]\nmodel = { workspace = true }\n')
    (root / "Cargo.toml").write_text((root / "Cargo.toml").read_text() +
                                    '[workspace.dependencies]\n'
                                    'model = { version = "1", features = ["mutation-testing"] }\n')
    with pytest.raises(rust_ci.ClassificationError, match="dependency forwards"):
        rust_ci.workspace_check_features(root)


def test_workspace_version_dependency_keeps_the_local_optional_feature(tmp_path: Path) -> None:
    root = _feature_workspace(tmp_path, 'default = []\n',
                              '[dependencies]\nlocal = { workspace = true, optional = true }\n')
    (root / "Cargo.toml").write_text((root / "Cargo.toml").read_text() +
                                    '[workspace.dependencies]\nlocal = "1"\n')
    assert rust_ci.workspace_check_features(root) == {"iroha_data_model": ("default", "local")}


@pytest.mark.parametrize("raw", ("", " ", ",", ",,,", " , \t, "))
def test_explicit_empty_package_selection_refuses_before_checks(raw, monkeypatch, capsys) -> None:
    """A required explicit package selection cannot be reported as a skipped pass."""
    calls = []
    monkeypatch.setattr(rust_ci, "run_checks", lambda *args, **kwargs: calls.append((args, kwargs)))
    assert rust_ci.main(["run", "--packages", raw, "--checks", "test"]) == 2
    assert calls == []
    assert "packages must select at least one Cargo package" in capsys.readouterr().err


@pytest.mark.parametrize("raw", ("iroha_core", " iroha_core,iroha_data_model,iroha_core "))
def test_explicit_valid_package_selection_preserves_exact_check_owners(raw, monkeypatch) -> None:
    """Valid classifier CSVs retain their original unique sorted Cargo owners."""
    calls = []
    monkeypatch.setattr(rust_ci, "run_checks", lambda *args, **kwargs: calls.append((args, kwargs)))
    assert rust_ci.main(["run", "--packages", raw, "--checks", "test"]) == 0
    expected = tuple(sorted({package.strip() for package in raw.split(",")}))
    assert calls == [((expected, ("test",)), {"dry_run": False, "workspace": False, "local": False})]


@pytest.mark.parametrize("raw", ("", " ", ","))
def test_explicit_empty_check_selection_refuses_before_checks(raw, monkeypatch, capsys) -> None:
    """The existing explicit check-selection refusal stays mandatory."""
    calls = []
    monkeypatch.setattr(rust_ci, "run_checks", lambda *args, **kwargs: calls.append((args, kwargs)))
    assert rust_ci.main(["run", "--packages", "iroha_core", "--checks", raw]) == 2
    assert calls == []
    assert "checks must be a non-empty subset" in capsys.readouterr().err


def test_inferred_empty_affected_packages_remain_a_legitimate_noop(monkeypatch, capsys) -> None:
    """An empty classifier result is distinct from malformed explicit CSV input."""
    monkeypatch.setattr(rust_ci, "workspace_check_features", lambda root: {"iroha_core": ()})
    def refuse_child(*args, **kwargs):
        raise AssertionError("an inferred empty affected set must not launch Cargo")
    monkeypatch.setattr(rust_ci, "_run", refuse_child)
    rust_ci.run_checks((), ("test",))
    assert capsys.readouterr().out == "No affected Rust packages; Cargo validation is not required.\n"


def test_configured_base_ref_reads_the_first_value(tmp_path: Path) -> None:
    assert rust_ci.configured_base_ref(tmp_path) is None
    (tmp_path / "ci").mkdir()
    (tmp_path / "ci" / "default_base_ref").write_text("# comment\n\norigin/next # why\n")
    assert rust_ci.configured_base_ref(tmp_path) == "origin/next"


def test_repository_compares_against_the_integration_branch() -> None:
    assert rust_ci.configured_base_ref() == "origin/optimizations"


def test_default_base_prefers_the_configured_branch_then_falls_back(tmp_path: Path) -> None:
    (tmp_path / "ci").mkdir()
    (tmp_path / "ci" / "default_base_ref").write_text("origin/next\n")
    def git(*arguments: str) -> None:
        subprocess.run(("git", *arguments), cwd=tmp_path, check=True, capture_output=True)

    git("init", "-q")
    git("-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "a")
    git("update-ref", "refs/remotes/origin/main", "HEAD")
    assert rust_ci.default_base(tmp_path) == "origin/main"
    git("update-ref", "refs/remotes/origin/next", "HEAD")
    assert rust_ci.default_base(tmp_path) == "origin/next"


@pytest.mark.parametrize("full", [False, True])
def test_hosted_deploy_partitions_keep_single_node_owner(full: bool) -> None:
    """The PR runs three jobs but compilation and reverse dependencies still see one owner."""
    packages = rust_ci.load_lane_manifest().lanes["node"] if full else ("iroha_deploy",)
    result = rust_ci.Classification(
        changed_paths=(), changed_packages=packages, impacted_packages=packages,
        lane_packages={"node": packages}, full=full, reasons=(),
    )
    doc = result.as_dict()
    assert doc["matrix"] == doc["binary_free_matrix"] == {"include": [
        {"lane": "node", "packages": ",".join(packages), "package_count": len(packages)}
    ]}
    standard, swap, archived = rust_ci._binary_free_jobs(result.lane_packages)
    assert not archived and len(standard + swap) == 1
    assert (standard + swap)[0]["packages"] == ",".join(packages)
    assert doc["has_swap_rust"] and not doc["has_standard_rust"]
    rows = doc["swap_matrix"]["include"]
    assert [(row["lane"], row["deploy_slice"]) for row in rows if "deploy_slice" in row] == [
        ("node-deploy", "ordinary"), ("node-deploy-history", "history"), ("node-deploy-deep", "deep"),
    ]
    assert all(row["packages"] == "iroha_deploy" and row["package_count"] == 1
               and not row["compile_unit_budget"] for row in rows if "deploy_slice" in row)
    assert len(rows) == len(rust_ci.DEPLOY_SLICES)
    assert doc["has_node_rust"] is full
    assert doc["node_packages"] == ",".join(pkg for pkg in packages if pkg != "iroha_deploy")


def test_focused_deploy_and_cli_keep_the_ssh_mount_on_the_cli_job_only() -> None:
    """Removing Deploy must leave the CLI package eligible for its own host-provisioned container."""
    packages = ("iroha_cli_lib", "iroha_deploy")
    doc = rust_ci.Classification((), packages, packages, {"node": packages}, False, ()).as_dict()
    assert not doc["has_node_rust"] and not doc["has_standard_rust"]
    rows = doc["swap_matrix"]["include"]
    assert [(row["lane"], row["packages"], row["package_count"]) for row in rows] == [
        *((lane, "iroha_deploy", 1) for lane in rust_ci.DEPLOY_SLICES.values()),
        ("node", "iroha_cli_lib", 1),
    ]


@pytest.mark.parametrize("lane,network,swapped", [
    ("node", False, True), ("node", True, False), ("services", False, False),
])
def test_cli_library_uses_hosted_ssh_only_on_binary_free_node_rows(lane, network, swapped) -> None:
    packages = ("iroha_cli_lib", "iroha_deploy")
    doc = rust_ci.Classification(
        changed_paths=(), changed_packages=packages, impacted_packages=packages,
        lane_packages={lane: packages}, full=False, reasons=(),
        package_binaries={"iroha_deploy": ("iroha3d",), **({"iroha_cli_lib": ("iroha",)} if network else {})},
    ).as_dict()
    assert doc["swap_matrix"]["include"] == ([
        {"lane": "node", "packages": "iroha_cli_lib", "package_count": 1, "compile_unit_budget": False},
    ] if swapped else [])
    assert doc["binary_matrix"]["include"][0]["packages"] == (",".join(packages) if network else "iroha_deploy")
    assert doc["has_standard_rust"] == (not network and not swapped)


@pytest.mark.parametrize("part", ["ordinary", "history", "deep"])
def test_deploy_slices_reuse_locked_checks_and_select_every_test_once(monkeypatch, part) -> None:
    """Exercise the real CLI against a synthetic complete and filtered libtest inventory."""
    history = rust_ci.DEPLOY_HISTORY + "parser::small"
    cases = {"ordinary": ["localnet::one"], "history": [history],
             "deep": [rust_ci.DEPLOY_CAMPAIGN, rust_ci.DEPLOY_DEEP + "future_case"]}
    tests = sum(cases.values(), [])
    inventory = {"iroha_deploy": ("test-fixtures",)}
    monkeypatch.setattr(rust_ci, "workspace_check_features", lambda root: inventory)
    commands = rust_ci.commands_for_checks(("iroha_deploy",), rust_ci.CHECK_NAMES, features_by_package=inventory)
    test = commands[2]
    calls = []

    def run(command, **kwargs):
        if "--list" not in command:
            calls.append(command)
            return
        assert command[:len(test) + 3] == [*test, "--lib", "--", "--list"]
        filters = command[len(test) + 3:]
        selected = tests
        if filters == ["--ignored"]:
            selected = []
        elif filters:
            if "--skip" in filters:
                skip = filters.index("--skip")
                selected = [name for name in selected if filters[skip + 1] not in name]
                filters = filters[:skip]
            if filters:
                selected = [name for name in selected if filters[0] in name]
            assert selected == cases[part]
        stdout = "".join(f"{name}: test\n" for name in selected) + f"{len(selected)} tests, 0 benchmarks\n"
        return subprocess.CompletedProcess(command, 0, stdout=stdout)

    monkeypatch.setattr(rust_ci, "_run", run)
    assert rust_ci.main(["run", "--packages", "iroha_deploy", "--checks", "clippy,build,test,doc",
                         "--deploy-slice", part]) == 0
    if part == "ordinary":
        assert calls == [*commands[:2], [*test, "--", "--skip", rust_ci.DEPLOY_HISTORY], commands[3]]
    elif part == "history":
        assert calls == [[*test, "--lib", "--", rust_ci.DEPLOY_HISTORY, "--skip", rust_ci.DEPLOY_DEEP]]
    else:
        assert calls == [[*test, "--lib", "--", rust_ci.DEPLOY_DEEP, "--nocapture"]]


@pytest.mark.parametrize("fault", ["missing", "ignored", "empty", "duplicate", "incomplete", "mismatch"])
def test_hosted_deploy_requires_complete_nonempty_test_evidence(monkeypatch, fault) -> None:
    case = rust_ci.DEPLOY_CAMPAIGN
    one = f"{case}: test\n\n1 test, 0 benchmarks\n"
    none = "0 tests, 0 benchmarks\n"
    complete = {"missing": none, "duplicate": f"{case}: test\n{case}: test\n2 tests, 0 benchmarks",
                "incomplete": f"{case}: test\n"}.get(fault, one)
    selected = {"empty": none, "mismatch": "unrelated: test\n1 test, 0 benchmarks"}.get(fault, one)
    evidence = iter([complete, one if fault == "ignored" else none, selected])

    def run(command, **kwargs):
        assert "--list" in command
        return subprocess.CompletedProcess(command, 0, stdout=next(evidence))

    monkeypatch.setattr(rust_ci, "_run", run)
    monkeypatch.setattr(rust_ci, "workspace_check_features", lambda root: {"iroha_deploy": ()})
    assert rust_ci.main(["run", "--packages", "iroha_deploy", "--checks", "clippy,build,test,doc",
                         "--deploy-slice", "deep"]) == 2


@pytest.mark.parametrize("args", [
    ["--packages", "iroha_deploy", "--deploy-slice", ""],
    ["--packages", "iroha_deploy,iroha_core", "--deploy-slice", "deep"],
    ["--workspace", "--deploy-slice", "history"],
    ["--packages", "iroha_deploy", "--deploy-slice", "history", "--checks", "test"],
])
def test_hosted_deploy_slice_rejects_incomplete_or_mixed_requests(args, monkeypatch) -> None:
    monkeypatch.setattr(rust_ci, "_run", lambda *a, **kw: pytest.fail("invalid request launched Cargo"))
    assert rust_ci.main(["run", "--checks", "clippy,build,test,doc", *args]) == 2


def _integration_rows() -> list[dict[str, Any]]:
    return [
        {"lane": lane, "packages": "integration_tests", "package_count": 1, "integration_slice": part}
        for lane, part in (
            ("integration", "ordinary"),
            ("integration-core-api", "core_api"),
            ("integration-network-functional", "network_functional"),
            ("integration-sccp-lanes", "sccp_lanes"),
            ("integration-npos", "npos"),
            ("integration-npos-key-change", "npos-key-change"),
            ("integration-npos-activation", "npos-activation"),
            ("integration-npos-retention", "npos-retention"),
        )
    ]


@pytest.mark.parametrize("full", [False, True])
def test_hosted_integration_selection_keeps_one_owner_and_stages_ceremony(tmp_path: Path, full) -> None:
    metadata, manifest = _real_owner_routing_fixture(tmp_path)
    result = rust_ci.classify_paths(
        ["Cargo.toml" if full else "integration_tests/tests/core_api.rs"],
        metadata=metadata, manifest=manifest, root=tmp_path,
    )
    assert result.full == full and "iroha3d_taira" in result.binaries
    doc = result.as_dict()
    assert [r for r in doc["matrix"]["include"] if r["lane"] == "integration"] == [
        {"lane": "integration", "packages": "integration_tests", "package_count": 1},
    ]
    rows = doc["binary_matrix"]["include"]
    assert [row for row in rows if "integration_slice" in row] == _integration_rows()
    if not full:
        assert rows == _integration_rows()


def test_hosted_integration_reuses_checks_and_runs_every_default_test_once(monkeypatch) -> None:
    """Model Cargo's default selection including examples and an ignored test."""
    manifest = rust_ci.tomllib.loads((ROOT / "integration_tests/Cargo.toml").read_text())
    defaults = [t["name"] for t in manifest["test"] if not t.get("required-features")]
    assert "sora_parliament_lifecycle_smoke" not in defaults
    inventory = {"integration_tests": tuple(manifest["features"])}
    monkeypatch.setattr(rust_ci, "workspace_check_features", lambda root: inventory)
    commands = rust_ci.commands_for_checks(("integration_tests",), rust_ci.CHECK_NAMES, features_by_package=inventory)
    test = commands[2]
    npos = rust_ci.NPOS_TARGET
    cases = [case for group in rust_ci.NPOS_CAMPAIGNS.values() for case in group]
    ignored = "aged_ledger_advances_one_session"
    cases += ["other::" + cases[0], "future_case", ignored]
    calls, selected = [], []

    def run(command, **kwargs):
        if "--no-run" in command:
            assert command == [*test, "--no-run", "--message-format=json-render-diagnostics"]
            artifacts = [("test", name) for name in defaults] + [
                ("lib", "integration_tests"), ("example", "stock_pq_validator"),
            ]
            stdout = "\n".join(json.dumps({
                "reason": "compiler-artifact", "target": {"kind": [kind], "name": name},
                "executable": name, "profile": {"test": kind != "example"},
            }) for kind, name in artifacts)
            return subprocess.CompletedProcess(command, 0, stdout=stdout)
        if npos not in command:
            calls.append(command)
            return
        assert command[:len(test) + 3] == [*test, "--test", npos, "--"]
        flags = command[len(test) + 3:]
        listing = flags[0] == "--list"
        flags = flags[int(listing):]
        names = cases
        if flags == ["--ignored"]:
            names = [ignored]
        elif flags:
            assert flags[0] == "--exact"
            if "--skip" in flags:
                assert all(option == "--skip" for option in flags[1::2])
                names = [name for name in cases if name not in flags[2::2]]
            else:
                names = [name for name in cases if name in flags[1:]]
        if listing:
            stdout = "".join(f"{name}: test\n" for name in names) + f"{len(names)} tests, 0 benchmarks\n"
            return subprocess.CompletedProcess(command, 0, stdout=stdout)
        selected.extend(names)

    monkeypatch.setattr(rust_ci, "_run", run)
    for row in _integration_rows():
        assert rust_ci.main(["run", "--packages", row["packages"], "--checks", "clippy,build,test,doc",
                             "--integration-slice", row["integration_slice"]]) == 0
    assert sorted(selected) == sorted(cases)
    assert calls[:2] == commands[:2] and calls[3:5] == [[*test, "--doc"], commands[3]]
    assert calls[5:] == [[*test, "--test", target] for target in ("core_api", "network_functional", "sccp_lanes")]
    assert calls[2][:len(test) + 1] == [*test, "--lib"]
    targets = []
    for command in [calls[2], *calls[5:]]:
        assert command[:len(test)] == test
        targets.extend(command[i + 1] for i, flag in enumerate(command) if flag == "--test")
    assert sorted(targets + [npos]) == sorted(defaults)


def test_ordinary_integration_still_runs_doctests_after_failed_tests(monkeypatch) -> None:
    monkeypatch.setattr(rust_ci, "workspace_check_features", lambda root: {"integration_tests": ()})
    monkeypatch.setattr(rust_ci, "_integration_test_commands", lambda *args: [["tests"], ["doctests"]])
    calls = []

    def run(command, **kwargs):
        calls.append(command)
        if command == ["tests"]:
            raise rust_ci.ClassificationError("failed integration tests")

    monkeypatch.setattr(rust_ci, "_run", run)
    with pytest.raises(rust_ci.ClassificationError, match="failed integration tests"):
        rust_ci.run_checks(("integration_tests",), rust_ci.CHECK_NAMES, integration_slice="ordinary")
    assert calls[-2:] == [["tests"], ["doctests"]]


@pytest.mark.parametrize("fault", ["default", "invalid", "missing", "ignored", "mismatch", "duplicate", "empty"])
def test_hosted_integration_requires_exact_default_and_libtest_evidence(monkeypatch, fault) -> None:
    cases = [case for group in rust_ci.NPOS_CAMPAIGNS.values() for case in group]
    if fault == "duplicate":
        cases.append(cases[0])
    if fault == "missing":
        cases.pop()
    if fault != "empty":
        cases.append("new_test")
    evidence = iter([cases, cases[:1] if fault == "ignored" else [], ["wrong"] if fault == "mismatch" else []])

    def run(command, **kwargs):
        if "--no-run" in command:
            return subprocess.CompletedProcess(command, 0, stdout="bad" if fault == "invalid" else "")
        assert "--list" in command
        names = next(evidence)
        stdout = "".join(f"{name}: test\n" for name in names) + f"{len(names)} tests, 0 benchmarks\n"
        return subprocess.CompletedProcess(command, 0, stdout=stdout)

    monkeypatch.setattr(rust_ci, "_run", run)
    with pytest.raises(rust_ci.ClassificationError):
        part = "ordinary" if fault in ("default", "invalid") else "npos"
        rust_ci._integration_test_commands(["cargo", "test"], part, ROOT, False)


@pytest.mark.parametrize("args", [
    ["--packages", "integration_tests", "--integration-slice", ""],
    ["--packages", "integration_tests,iroha_test_network", "--integration-slice", "ordinary"],
    ["--workspace", "--integration-slice", "npos"],
    ["--packages", "integration_tests", "--integration-slice", "npos", "--checks", "test"],
    ["--packages", "integration_tests", "--integration-slice", "core_api", "--local"],
])
def test_hosted_integration_slice_rejects_incomplete_or_mixed_requests(args, monkeypatch) -> None:
    monkeypatch.setattr(rust_ci, "_run", lambda *a, **kw: pytest.fail("invalid request launched Cargo"))
    assert rust_ci.main(["run", "--checks", "clippy,build,test,doc", *args]) == 2


def test_execution_swap_jobs_preserve_packages_and_supported_features() -> None:
    """Execution keeps one binary-free owner per package and the complete feature plan."""
    packages = rust_ci.load_lane_manifest().lanes["execution"]
    result = rust_ci.Classification(
        changed_paths=(), changed_packages=packages, impacted_packages=packages,
        lane_packages={"execution": packages}, full=True, reasons=(),
    )
    document = result.as_dict()
    rows = document["swap_matrix"]["include"]
    assert {row["lane"] for row in rows} == {
        "execution-model", "execution-vm", "execution-kagemusha", "execution-ballot",
    }
    assert document["standard_matrix"] == document["binary_matrix"] == {"include": []}
    assert document["has_swap_rust"] and not document["has_standard_rust"]
    assert document["has_privacy_rust"] and not document["privacy_compile_unit_budget"]
    assert document["binary_free_matrix"] == document["matrix"]
    assert document["matrix"]["include"][0]["packages"].split(",") == list(packages)
    assert [row["lane"] for row in rows if row["compile_unit_budget"]] == ["execution-model"]

    inventory = rust_ci.workspace_check_features()
    original = rust_ci.commands_for_checks(packages, rust_ci.CHECK_NAMES, features_by_package=inventory)
    remaining = document["privacy_packages"].split(",")
    assert "iroha_core_privacy" in remaining and "fastpq_prover" in remaining
    commands = [rust_ci.commands_for_checks(remaining, rust_ci.CHECK_NAMES, features_by_package=inventory)]
    for row in rows:
        members = row["packages"].split(",")
        assert row["package_count"] == len(members)
        commands.append(rust_ci.commands_for_checks(members, rust_ci.CHECK_NAMES, features_by_package=inventory))
    for initial, *pieces in zip(original, *commands, strict=True):
        def arguments(cmd, flag):
            return [value for key, value in zip(cmd, cmd[1:]) if key == flag]
        for piece in pieces:
            assert piece[:3] == initial[:3]
        assert sorted(p for cmd in pieces for p in arguments(cmd, "-p")) == sorted(packages)
        assert sorted(f for cmd in pieces for group in arguments(cmd, "--features") for f in group.split(",")) == sorted(
            f for group in arguments(initial, "--features") for f in group.split(",")
        )


def test_ballot_proofs_are_also_tested_on_their_instruction_paths() -> None:
    """A focused ballot change selects the job that repeats its tests with `accel`."""
    packages = ("iroha_parliament_ballot", "iroha_parliament_ballot_proof", "iroha_zkp_vole")
    document = rust_ci.Classification(
        changed_paths=(), changed_packages=packages, impacted_packages=packages,
        lane_packages={"execution": packages}, full=False, reasons=(),
    ).as_dict()
    row, = document["swap_matrix"]["include"]
    assert (row["lane"], row["packages"].split(",")) == ("execution-ballot", list(packages))
    workflow = (ROOT / ".github/workflows/pr.yml").read_text(encoding="utf-8")
    step = workflow.split("if: matrix.lane == 'execution-ballot'")[1].split("\n  rust_privacy:\n")[0]
    assert all(f"{package}/accel" in step and f"-p {package}" in step for package in packages)


@pytest.mark.parametrize("binary_packages", [(), ("iroha_core",), ("ivm",), ("ivm", "iroha_core")])
def test_swap_routing_preserves_network_ownership_and_focused_guard(binary_packages) -> None:
    """Split on binary need first, then select exact Core and execution package names."""
    lanes = {"execution": ("ivm", "new_execution_package"), "node": ("iroha_core", "iroha_core_other")}
    packages = tuple(package for members in lanes.values() for package in members)
    result = rust_ci.Classification(
        changed_paths=(), changed_packages=packages, impacted_packages=packages,
        lane_packages=lanes, full=False, reasons=(),
        package_binaries={package: ("iroha3d",) for package in binary_packages},
    ).as_dict()
    swap = result["swap_matrix"]["include"]
    standard = result["standard_matrix"]["include"]
    network = result["binary_matrix"]["include"]
    def members(rows):
        return [p for row in rows for p in row["packages"].split(",")]
    node = result["node_packages"].split(",") if result["has_node_rust"] else []
    assert sorted(node + members(swap) + members(standard) + members(network)) == sorted(packages)
    assert sorted(members(network)) == sorted(binary_packages)
    assert ("iroha_core" in node) == ("iroha_core" not in binary_packages)
    assert ("iroha_core_other" in members(standard)) == ("iroha_core" in binary_packages)
    assert next(row for row in swap if "new_execution_package" in row["packages"])["lane"] == "execution"
    budgets = [row for row in swap if row["compile_unit_budget"]]
    assert len(budgets) == 1 and budgets[0]["lane"].startswith("execution")


@pytest.mark.parametrize("auxiliary", ["iroha_execution_stark", "iroha_core_zk"])
def test_privacy_archive_profile_preserves_checked_execution(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, auxiliary: str,
) -> None:
    """Build doctests, the full inventory and both archives with one checked test profile."""
    spec = importlib.util.spec_from_file_location("privacy_partitions", ROOT / "ci/privacy_test_partitions.py")
    assert spec is not None and spec.loader is not None
    partitions = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(partitions)
    packages = ["iroha_core_privacy", auxiliary]
    calls = []

    def record(command, *, check, stdout=None):
        assert check
        calls.append(command)
        if command[:3] == ["cargo", "nextest", "list"]:
            suites = {
                name: {"status": "listed", "binary-id": name, "package-name": name,
                       "testcases": {"proof": {"ignored": False, "filter-match": {"status": "matches"}}}}
                for name in packages
            }
            json.dump({"test-count": len(suites), "rust-suites": suites}, stdout)
        if "--archive-file" in command:
            Path(command[command.index("--archive-file") + 1]).touch()

    monkeypatch.chdir(tmp_path)
    monkeypatch.setattr(sys, "path", sys.path.copy())
    monkeypatch.setattr(subprocess, "run", record)
    partitions.build(packages)

    doc, listing, privacy, other = calls
    assert doc[:4] == ["cargo", "test", "--locked", "--no-fail-fast"] and doc[-1] == "--doc"
    shared = doc[4:-1]
    assert shared[-4:] == ["-p", "iroha_core_privacy", "-p", auxiliary]
    assert listing == ["cargo", "nextest", "list", "--profile", "default", "--locked", *shared,
                       "--ignore-default-filter", "--message-format", "json"]
    for command, selector, name in ((privacy, "package(iroha_core_privacy)", "tests"),
                                    (other, "not package(iroha_core_privacy)", "other")):
        assert command == ["cargo", "nextest", "archive", "--profile", "default", "--locked", *shared,
                           "--filterset", selector, "--archive-file", str(partitions.OUTPUT / f"{name}.tar.zst")]
    expected = {"profile.test.package.iroha_core_privacy.opt-level=3",
                "profile.test.package.iroha_execution_stark.opt-level=2"}
    if auxiliary == "iroha_core_zk":
        expected.update(f"profile.test.package.{owner}.{setting}"
                        for owner in ("iroha_core_zk", "iroha_fhe", "iroha_zkp_vole")
                        for setting in ("opt-level=3", "debug-assertions=true", "overflow-checks=true"))
    assert shared[:-4:2] == ["--config"] * len(expected)
    assert set(shared[1:-4:2]) == expected


def test_privacy_only_keeps_its_original_compile_budget_and_binary_boundary() -> None:
    """A selected privacy suite and a future binary-consuming route each keep a sole owner."""
    packages = ("iroha_core_privacy",)
    selection = dict(changed_paths=(), changed_packages=packages, impacted_packages=packages,
                     lane_packages={"execution": packages}, full=False, reasons=())
    privacy = rust_ci.Classification(**selection).as_dict()
    assert privacy["has_privacy_rust"] and privacy["privacy_compile_unit_budget"]
    assert not privacy["has_swap_rust"] and not privacy["has_standard_rust"]
    assert privacy["privacy_packages"] == packages[0]
    binary = rust_ci.Classification(**selection, package_binaries={packages[0]: ("iroha3d",)}).as_dict()
    assert not binary["has_privacy_rust"] and not binary["privacy_compile_unit_budget"]
    assert binary["privacy_packages"] == ""
    assert binary["binary_matrix"]["include"][0]["packages"] == packages[0]


@pytest.mark.parametrize(
    "fault", ["none", "missing", "extra", "duplicate", "omitted", "filter", "wrong-package",
              "with-auxiliary", "missing-auxiliary", "unexpected-auxiliary",
              "with-many-auxiliary", "duplicate-auxiliary", "omitted-auxiliary", "wrong-auxiliary-package",
              "missing-ignored", "missing-empty-binary", "missing-filtered-case"],
)
def test_privacy_partitions_require_every_runnable_test_exactly_once(tmp_path: Path, fault: str) -> None:
    """Exercise the workflow's matrix producer and final gate against missing or narrowed workers."""
    tool = [sys.executable, "-I", "-S", str(ROOT / "ci/privacy_test_partitions.py")]
    workers = json.loads(subprocess.check_output(tool, text=True))["include"]
    count = len(workers)
    assert count > 1
    assert workers == [{"index": i, "partition": f"hash:{i}/{count}"} for i in range(1, count + 1)]

    def inventory(index: int | None) -> str:
        names = {f"test_{i}": {"ignored": False, "filter-match": {"status": "matches"}}
                 for i in range(1, count + 2)}
        for i, case in enumerate(names.values(), 1):
            owner = min(i, count)
            matches = index is None or index == owner
            if fault == "duplicate" and i == 1 and index == count:
                matches = True
            if fault == "omitted" and i == count + 1 and index == count:
                matches = False
            if not matches:
                case["filter-match"] = {"status": "mismatch", "reason": "partition"}
        if fault == "filter" and index is None:
            names["test_1"]["filter-match"] = {"status": "mismatch", "reason": "expression"}
        names["ignored"] = {"ignored": True, "filter-match": {"status": "mismatch", "reason": "ignored"}}
        suite = {"status": "listed", "binary-id": "unit", "package-name": "iroha_core_privacy",
                 "testcases": names}
        if fault == "wrong-package" and index == 1:
            suite["package-name"] = "iroha_core"
        empty = {"status": "listed", "binary-id": "empty", "package-name": "iroha_core_privacy", "testcases": {}}
        suites = {"unit": suite, "empty": empty}
        if fault == "missing-ignored" and index == 1:
            del names["ignored"]
        if fault == "missing-filtered-case" and index == 2:
            del names["test_1"]
        if fault == "missing-empty-binary" and index == 1:
            del suites["empty"]
        return json.dumps({"test-count": len(names), "rust-suites": suites})

    complete = json.loads(inventory(None))
    packages = "iroha_core_privacy"
    auxiliary_count = (count + 3 if fault in ("with-many-auxiliary", "duplicate-auxiliary",
                                               "omitted-auxiliary", "wrong-auxiliary-package") else 1)
    auxiliary = {"status": "listed", "binary-id": "integration", "package-name": "iroha_execution_stark",
                 "testcases": {f"proof_{i}": {"ignored": False, "filter-match": {"status": "matches"}}
                               for i in range(auxiliary_count)}}
    has_auxiliary = fault in ("with-auxiliary", "missing-auxiliary") or auxiliary_count > 1
    if has_auxiliary:
        packages += ",iroha_execution_stark"
        complete["rust-suites"]["integration"] = auxiliary
        complete["test-count"] += auxiliary_count
    shards = min(count, auxiliary_count)
    if has_auxiliary or fault == "unexpected-auxiliary":
        for shard in range(1, shards + 1):
            if fault == "missing-auxiliary" and shard == 1:
                continue
            suite = json.loads(json.dumps(auxiliary))
            for i, case in enumerate(suite["testcases"].values()):
                matches = (i % shards) + 1 == shard
                if fault == "duplicate-auxiliary" and i == 0 and shard == 2:
                    matches = True
                if fault == "omitted-auxiliary" and i == 0:
                    matches = False
                if not matches:
                    case["filter-match"] = {"status": "mismatch", "reason": "partition"}
            if fault == "wrong-auxiliary-package" and shard == 1:
                suite["package-name"] = "iroha_core_privacy"
            (tmp_path / f"partition-other-{shard}.json").write_text(json.dumps({
                "test-count": auxiliary_count, "rust-suites": {"integration": suite},
            }), encoding="utf-8")
    (tmp_path / "complete.json").write_text(json.dumps(complete), encoding="utf-8")
    valid = fault in ("none", "with-auxiliary", "with-many-auxiliary")
    if valid:
        plan = subprocess.check_output([*tool, "--plan", str(tmp_path / "complete.json"),
                                        "--packages", packages], text=True).splitlines()
        assert plan[0] == f"has_other={str(has_auxiliary).lower()}"
        matrix = json.loads(plan[1].removeprefix("matrix="))["include"]
        auxiliary_workers = [{"index": f"other-{i}", "partition": f"slice:{i}/{shards}"}
                             for i in range(1, shards + 1)] if has_auxiliary else []
        assert matrix == workers + auxiliary_workers
    for worker in workers:
        index = worker["index"]
        if fault != "missing" or index != 1:
            (tmp_path / f"partition-{index}.json").write_text(inventory(index), encoding="utf-8")
    if fault == "extra":
        (tmp_path / f"partition-{count + 1}.json").write_text(inventory(1), encoding="utf-8")
    result = subprocess.run([*tool, "--verify", str(tmp_path), "--packages", packages], capture_output=True, text=True)
    assert (result.returncode == 0) == valid, result.stderr


@pytest.mark.parametrize("fault", [
    "none", "missing", "unexpected", "duplicate", "omitted", "wrong-package",
    "wrong-binary", "wrong-filter", "empty", "stale", "bad-count",
])
def test_auxiliary_execution_workers_cover_every_identity_once(tmp_path: Path, fault: str) -> None:
    """Exercise parallel auxiliary archives and their required per-worker receipts."""
    tool = [sys.executable, "-I", "-S", str(ROOT / "ci/privacy_test_partitions.py")]
    primary = json.loads(subprocess.check_output(tool, text=True))["include"]
    packages = "iroha_core_privacy,iroha_execution_stark,iroha_fold"
    workers = 8

    def suite(binary, package, count, index=None):
        cases = {}
        for i in range(count):
            matched = index is None or (i % workers) + 1 == index
            status = {"status": "matches"} if matched else {"status": "mismatch", "reason": "partition"}
            cases[f"case_{i}"] = {"ignored": False, "filter-match": status}
        cases["ignored"] = {"ignored": True, "filter-match": {"status": "mismatch", "reason": "ignored"}}
        return {"status": "listed", "binary-id": binary, "package-name": package, "testcases": cases}

    def save(name, *suites):
        count = sum(len(item["testcases"]) for item in suites)
        if fault == "bad-count" and name == "partition-other-1":
            count += 1
        document = {"test-count": count, "rust-suites": {item["binary-id"]: item for item in suites}}
        (tmp_path / f"{name}.json").write_text(json.dumps(document), encoding="utf-8")

    # Match some test names across all three binaries. Their identities must remain distinct.
    save("complete", suite("unit", "iroha_core_privacy", workers),
         suite("first", "iroha_execution_stark", 256), suite("second", "iroha_fold", 16))
    plan = subprocess.check_output(
        [*tool, "--plan", str(tmp_path / "complete.json"), "--packages", packages], text=True,
    ).splitlines()
    assert plan[0] == "has_other=true"
    assert json.loads(plan[1].removeprefix("matrix="))["include"] == primary + [
        {"index": f"other-{i}", "partition": f"slice:{i}/{workers}"} for i in range(1, workers + 1)
    ]
    for i in range(1, workers + 1):
        save(f"partition-{i}", suite("unit", "iroha_core_privacy", workers, i))
        if fault == "missing" and i == 1:
            continue
        first = suite("first", "iroha_execution_stark", 256, i)
        second = suite("second", "iroha_fold", 16, i)
        if i == 1:
            if fault == "duplicate":
                first["testcases"]["case_1"]["filter-match"] = {"status": "matches"}
            if fault == "omitted":
                first["testcases"]["case_0"]["filter-match"] = {"status": "mismatch", "reason": "partition"}
            if fault == "wrong-filter":
                first["testcases"]["case_0"]["filter-match"] = {"status": "mismatch", "reason": "expression"}
            if fault == "wrong-package":
                first["package-name"] = "iroha_core_privacy"
            if fault == "wrong-binary":
                second["binary-id"] = "unknown"
            if fault == "empty":
                first["testcases"].clear()
                second["testcases"].clear()
            if fault in ("unexpected", "stale"):
                save("other" if fault == "stale" else "partition-other-9", first, second)
        save(f"partition-other-{i}", first, second)
    result = subprocess.run([*tool, "--verify", str(tmp_path), "--packages", packages], capture_output=True, text=True)
    assert (result.returncode == 0) == (fault == "none"), result.stderr
    if fault == "none":
        assert "All 280 runnable tests covered once" in result.stdout


def test_privacy_workflow_keeps_cargo_targets_and_requires_successful_partitions() -> None:
    """Keep Cargo's doctests, default-feature binaries, archived execution and required receipt verification."""
    workflow = (ROOT / ".github/workflows/rust_privacy_tests.yml").read_text(encoding="utf-8")
    build, rest = workflow.split("\n  tests:\n")
    workers, verifier = rest.split("\n  verify:\n")
    assert "if: always() && inputs.compile_unit_budget" in build
    assert '--packages "$EXECUTION_PACKAGES" --checks clippy,build,doc' in build
    assert 'ci/privacy_test_partitions.py --build --packages "$EXECUTION_PACKAGES"' in build
    assert 'ci/privacy_test_partitions.py --plan target/ci/privacy/complete.json' in build
    assert "name: execution-nextest-archive" in build and "name: privacy-nextest-archive" in build
    assert workers.count("needs: build") == 1 and "fail-fast: false" in workers
    assert 'execution-nextest-archive' in workers and 'privacy-nextest-archive' in workers
    assert "startsWith(matrix.index, 'other-')" in workers and '[[ "$INDEX" == other-* ]]' in workers
    assert 'fi\n          selection+=(--partition "$PARTITION")' in workers
    assert 'selection+=(--archive-file privacy-ci-input/other.tar.zst)' in workers
    assert 'selection+=(--archive-file privacy-ci-input/tests.tar.zst)' in workers
    assert 'privacy-test-receipt/partition-$INDEX.json' in workers
    assert 'name: privacy-coverage-${{ matrix.index }}' in workers
    assert workers.index("privacy-ci-input/other.tar.zst") < workers.index('selection+=(--partition "$PARTITION")')
    assert '--ignore-default-filter' in workers
    assert '"${ci[@]}" run "${selection[@]}" --extract-to "$GITHUB_WORKSPACE"' in workers
    assert '--retries 0 --no-tests=fail --no-fail-fast' in workers
    assert workers.index('"${ci[@]}" run') < workers.index('"${ci[@]}" list') < workers.index('name: privacy-coverage-')
    assert 'needs: [build, tests]' in verifier and 'if: always()' in verifier
    assert 'test "$BUILD" = success' in verifier and 'test "$TESTS" = success' in verifier
    assert 'python3 -I -S ci/privacy_test_partitions.py --verify target/ci/privacy' in verifier
    assert "continue-on-error:" not in workflow

def test_privacy_workflow_keeps_the_selected_shared_feature_group() -> None:
    """Keep VM and binary consumers separate while preserving the generic execution selection."""
    packages = ("fastpq_isi", "iroha_core_privacy", "iroha_fold", "iroha_pasta", "ivm")
    result = rust_ci.Classification(changed_paths=(), changed_packages=packages, impacted_packages=packages,
                                    lane_packages={"execution": packages}, full=False, reasons=(),
                                    package_binaries={"iroha_pasta": ("iroha3d",)}).as_dict()
    assert result["privacy_packages"] == "fastpq_isi,iroha_core_privacy,iroha_fold"
    assert result["binary_matrix"]["include"][0]["packages"] == "iroha_pasta"
    assert [row["packages"] for row in result["swap_matrix"]["include"]] == ["ivm"]
    assert result["privacy_compile_unit_budget"]


@pytest.mark.parametrize(("packages", "pool"), [
    (("iroha_core",), "node"),
    (("iroha_core", "iroha_cli_lib", "iroha_torii"), "node"),
    (("iroha_cli_lib",), "swap"),
    (("iroha_cli", "iroha_cli_lib", "iroha_config"), "swap"),
    (("iroha_cli", "iroha_torii"), "standard"),
    (("iroha_cli_lib_extra",), "standard"),
    ((), ""),
])
def test_node_routes_core_or_the_required_cli_host(packages, pool, tmp_path) -> None:
    """Only the selected Core graph needs the archive, and small CLI tests need SSH."""
    selection = rust_ci.Classification((), packages, packages, {"node": packages} if packages else {}, False, ())
    result = selection.as_dict()
    assert result["has_node_rust"] is (pool == "node")
    assert result["has_swap_rust"] is (pool == "swap")
    assert result["has_standard_rust"] is (pool == "standard")
    assert result["has_binary_free_rust"] is bool(packages)
    assert result["node_packages"] == (",".join(packages) if pool == "node" else "")
    if pool in ("standard", "swap"):
        [row] = result[f"{pool}_matrix"]["include"]
        assert row["lane"] == "node" and row["packages"] == ",".join(packages)
    output = tmp_path / "output"
    rust_ci._write_github_output(output, result)
    fields = dict(line.split("=", 1) for line in output.read_text().splitlines())
    assert fields["has_node_rust"] == str(pool == "node").lower()
    assert fields["node_packages"] == result["node_packages"]


def test_full_node_route_preserves_the_original_package_and_feature_selection() -> None:
    """Route the network and Deploy suites once and keep all remaining Core features together."""
    manifest = rust_ci.load_lane_manifest()
    packages = manifest.lanes["node"]
    selection = rust_ci.Classification((), packages, packages, {"node": packages}, True, (),
                                       package_binaries=manifest.package_binaries).as_dict()
    [original] = selection["binary_free_matrix"]["include"]
    [network] = selection["binary_matrix"]["include"]
    assert network["packages"] == "iroha_test_network"
    assert original["package_count"] == len(packages) - 1
    archived = selection["node_packages"].split(",")
    assert archived == [pkg for pkg in original["packages"].split(",") if pkg != "iroha_deploy"]
    assert sorted((*archived, "iroha_deploy", network["packages"])) == sorted(packages)
    assert selection["has_swap_rust"] and not selection["has_standard_rust"]
    assert [(row["packages"], row["deploy_slice"]) for row in selection["swap_matrix"]["include"]] == [
        ("iroha_deploy", part) for part in rust_ci.DEPLOY_SLICES
    ]
    [test] = rust_ci.commands_for_checks(selection["node_packages"].split(","), ["test"])
    assert test[test.index("--features") + 1].split(",") == [
        "iroha_torii/test-fixtures", "iroha_release_bundle/dev-tools", "iroha_core/dev-tools",
    ]


def test_node_workflow_builds_the_selected_group_and_requires_every_native_worker() -> None:
    """The verified archive, exact worker selection, and mandatory receipts share one source checkout."""
    caller = (ROOT / ".github/workflows/pr.yml").read_text()
    assert "if: needs.rust_changes.outputs.has_node_rust == 'true'" in caller
    assert "uses: ./.github/workflows/rust_node_tests.yml" in caller
    assert "packages: ${{ needs.rust_changes.outputs.node_packages }}" in caller
    assert "scripts/tests/node_test_archives_test.py" in caller
    workflow = (ROOT / ".github/workflows/rust_node_tests.yml").read_text()
    build, rest = workflow.split("\n  tests:\n")
    workers, verify = rest.split("\n  verify:\n")
    assert "shared-key: rust-lane-1.99.1-node" in build
    assert '--packages "$NODE_PACKAGES" --checks clippy,build,doc' in build
    assert 'ci/node_test_archives.py --build --packages "$NODE_PACKAGES"' in build
    assert "ci/node_test_archives.py --plan target/ci/node/complete.json" in build
    for group in ("core", "torii", "other"):
        assert f"if: contains(fromJSON(steps.plan.outputs.matrix).include.*.group, '{group}')" in build
        assert f"name: node-native-archive-{group}" in build
        assert f"path: target/ci/node/{group}.tar.zst" in build
    for stage in (build, workers):
        assert "uses: ./.github/actions/start-archived-test-container" in stage
        assert "image: ${{ inputs.image }}" in stage and "timeout-minutes: 360" in stage
        assert "contains(format(',{0},', inputs.packages), ',iroha_cli_lib,')" in stage
        assert "--env CARGO_BUILD_WARNINGS=deny --env CI --env GITHUB_ACTIONS" in stage
        assert "--env GITHUB_WORKSPACE --env IROHA_CLI_DIR --env NEXTEST_PROFILE --env RUSTDOCFLAGS" in stage
    assert "matrix.group == 'other' &&" in workers
    assert "needs: build" in workers and "fail-fast: false" in workers
    assert "matrix: ${{ fromJSON(needs.build.outputs.matrix) }}" in workers
    assert "name: node-native-coverage-complete" in workers
    assert "name: node-native-archive-${{ matrix.group }}" in workers
    assert 'ci/node_test_archives.py --run "$GROUP"' in workers
    assert '--input target/ci/node --receipt "target/ci/node/receipt-$GROUP.json"' in workers
    assert "GROUP: ${{ matrix.worker }}" in workers
    assert "name: node-native-coverage-${{ matrix.worker }}" in workers
    assert "path: target/ci/node/receipt-${{ matrix.worker }}.json" in workers
    assert "if: always()" in verify and "needs: [build, tests]" in verify
    assert 'test "$BUILD" = success' in verify and 'test "$TESTS" = success' in verify
    assert "pattern: node-native-coverage-*" in verify
    assert "ci/node_test_archives.py --verify target/ci/node" in verify
    assert "continue-on-error:" not in workflow
    action = (ROOT / ".github/actions/start-archived-test-container/action.yml").read_text()
    assert action.index("uses: ./.github/actions/start-core-test-container") < action.index("sha256sum --check")
    assert "openssh-client: ${{ inputs.openssh-client }}" in action
    assert "docker exec iroha-core-tests cargo nextest --version" in action
    privacy = (ROOT / ".github/workflows/rust_privacy_tests.yml").read_text()
    assert privacy.count("uses: ./.github/actions/start-archived-test-container") == 2
