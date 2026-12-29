#!/usr/bin/env python3
"""Guard ordinary-build and exhaustive workspace binary inventories.

The guard derives Cargo's package-local default-feature and binary-target
inventory directly from the checked manifests.  It intentionally never starts
Cargo: CI may run it before an authenticated external lock has been installed,
and every Cargo invocation belongs in that separately verified corridor.  An
ordinary root build is limited to the daemon and CLI shipping leaves; the
exhaustive workspace release lane retains every other shipping binary.  The
total declared binary count is also pinned so developer generators, probes,
benchmarks, and evidence tools cannot silently disappear while they remain
behind explicit non-default features such as ``dev-tools``.
"""

from __future__ import annotations

import argparse
import re
from pathlib import Path
from typing import Any

try:
    import tomllib
except ModuleNotFoundError:  # pragma: no cover - Python 3.10 compatibility
    import tomli as tomllib  # type: ignore[no-redef]


EXPECTED_DEFAULT_MEMBERS = frozenset({"iroha_cli", "irohad"})

EXPECTED_DEFAULT_MEMBER_BINS = frozenset(
    {
        ("iroha_cli", "iroha"),
        ("irohad", "iroha3d"),
        ("irohad", "sorafs_external_software_signer"),
        ("irohad", "sorafs_governance_dag"),
        ("irohad", "taira_bootle_lantern_broker"),
    }
)

EXPECTED_WORKSPACE_DEFAULT_BINS = frozenset(
    {
        ("iroha_cli", "iroha"),
        ("iroha_kagami", "kagami"),
        ("iroha_monitor", "iroha_monitor"),
        ("iroha_python_rs", "iroha_privacy_wallet_worker"),
        ("iroha_torii", "attachment_sanitizer"),
        ("irohad", "iroha3d"),
        ("irohad", "sorafs_external_software_signer"),
        ("irohad", "sorafs_governance_dag"),
        ("irohad", "taira_bootle_lantern_broker"),
        ("ivm", "koto"),
        ("izanami", "izanami"),
        ("mochi-ui", "mochi"),
        ("musubi", "musubi"),
        ("sora-vpn-backend", "sora-vpn-backend"),
        ("sora-vpn-helper", "sora-vpn-controller"),
        ("soradns-resolver", "soradns-resolver"),
        ("sorafs_car", "sorafs_fetch"),
        ("sorafs_car", "sorafs_manifest_builder"),
        ("sorafs_car", "sorafs_tx_stdin_builder"),
        ("sorafs_manifest", "sorafs-validate"),
        ("sorafs_node", "sorafs-node"),
        ("sorafs_orchestrator", "sorafs_cli"),
        ("soranet-puzzle-service", "soranet-puzzle-service"),
        ("soranet-relay", "directory"),
        ("soranet-relay", "soranet-relay"),
    }
)

FORBIDDEN_COMPATIBILITY_BINS = frozenset(
    {"iroha2", "iroha2d", "iroha3", "iroha_cli", "irohad"}
)
BASELINE_DEFAULT_MEMBER_BIN_COUNT = 5
MAX_DEFAULT_MEMBER_BIN_COUNT = 5
BASELINE_WORKSPACE_DEFAULT_BIN_COUNT = 92
MAX_WORKSPACE_DEFAULT_BIN_COUNT = 25
BASELINE_DECLARED_BIN_COUNT = 116
EXPECTED_DECLARED_BIN_COUNT = 109
EXPECTED_DEV_TOOL_EXAMPLE_COUNT = 38
EXPECTED_DEV_TOOL_BENCH_COUNT = 65


def _load_toml(path: Path) -> dict[str, Any]:
    """Load one regular Cargo manifest."""

    if path.is_symlink() or not path.is_file():
        raise ValueError(f"workspace manifest is not a regular file: {path}")
    with path.open("rb") as source:
        value = tomllib.load(source)
    if not isinstance(value, dict):  # pragma: no cover - tomllib guarantees this
        raise ValueError(f"workspace manifest is not a table: {path}")
    return value


def _workspace_manifest_paths(root: Path, workspace: dict[str, Any]) -> list[Path]:
    """Expand the root workspace members without consulting Cargo."""

    excluded = {
        (root / relative).resolve()
        for relative in workspace.get("exclude", ())
    }
    manifests: set[Path] = set()
    for pattern in workspace.get("members", ()):
        if not isinstance(pattern, str) or not pattern:
            raise ValueError("workspace member patterns must be non-empty strings")
        matches = sorted(root.glob(pattern))
        if not matches:
            raise ValueError(f"workspace member pattern has no matches: {pattern}")
        for member in matches:
            resolved = member.resolve()
            if resolved in excluded:
                continue
            try:
                resolved.relative_to(root)
            except ValueError as error:
                raise ValueError(
                    f"workspace member escapes repository root: {pattern}"
                ) from error
            manifest = resolved / "Cargo.toml"
            if manifest.is_file():
                manifests.add(manifest)
    return sorted(manifests)


def _feature_table(manifest: dict[str, Any]) -> dict[str, list[str]]:
    """Return one validated Cargo feature table."""

    raw = manifest.get("features", {})
    if not isinstance(raw, dict):
        raise ValueError("Cargo manifest features entry must be a table")
    table: dict[str, list[str]] = {}
    for name, expansion in raw.items():
        if not isinstance(name, str) or not isinstance(expansion, list) or not all(
            isinstance(entry, str) for entry in expansion
        ):
            raise ValueError("Cargo features must map names to string arrays")
        table[name] = expansion
    return table


def _binary_targets(
    manifest_path: Path, manifest: dict[str, Any]
) -> list[dict[str, Any]]:
    """Return de-duplicated explicit and auto-discovered binary targets."""

    package = manifest.get("package")
    if not isinstance(package, dict) or not isinstance(package.get("name"), str):
        raise ValueError(f"workspace manifest lacks package.name: {manifest_path}")
    targets: dict[str, dict[str, Any]] = {}
    explicit_paths: set[Path] = set()
    explicit = manifest.get("bin", [])
    if not isinstance(explicit, list):
        raise ValueError(f"Cargo bin entry must be an array: {manifest_path}")
    for target in explicit:
        if not isinstance(target, dict) or not isinstance(target.get("name"), str):
            raise ValueError(f"Cargo binary target lacks a name: {manifest_path}")
        required = target.get("required-features", [])
        if not isinstance(required, list) or not all(
            isinstance(feature, str) for feature in required
        ):
            raise ValueError(
                f"Cargo binary required-features must be strings: {manifest_path}"
            )
        targets[target["name"]] = {
            "kind": ["bin"],
            "name": target["name"],
            "required-features": list(required),
        }
        raw_path = target.get("path")
        if raw_path is not None:
            if not isinstance(raw_path, str):
                raise ValueError(f"Cargo binary path must be a string: {manifest_path}")
            explicit_paths.add((manifest_path.parent / raw_path).resolve())
        else:
            source = manifest_path.parent / "src"
            candidates = (
                source / "main.rs",
                source / "bin" / f"{target['name']}.rs",
                source / "bin" / target["name"] / "main.rs",
            )
            explicit_paths.update(path.resolve() for path in candidates if path.is_file())

    if package.get("autobins", True):
        source = manifest_path.parent / "src"
        automatic: dict[str, Path] = {}
        if (source / "main.rs").is_file():
            automatic[package["name"]] = source / "main.rs"
        bin_root = source / "bin"
        if bin_root.is_dir():
            automatic.update(
                (path.stem, path) for path in sorted(bin_root.glob("*.rs"))
            )
            automatic.update(
                (path.parent.name, path)
                for path in sorted(bin_root.glob("*/main.rs"))
            )
        for name in sorted(automatic):
            if automatic[name].resolve() in explicit_paths:
                continue
            targets.setdefault(
                name,
                {"kind": ["bin"], "name": name, "required-features": []},
            )
    return [targets[name] for name in sorted(targets)]


def _developer_targets(
    manifest_path: Path, manifest: dict[str, Any]
) -> list[dict[str, Any]]:
    """Return de-duplicated example and benchmark targets.

    These targets are inspected without Cargo so ordinary and PR lanes can
    prove that developer-only compile units remain behind the package's
    existing ``dev-tools`` feature.
    """

    package = manifest.get("package")
    if not isinstance(package, dict) or not isinstance(package.get("name"), str):
        raise ValueError(f"workspace manifest lacks package.name: {manifest_path}")
    targets: list[dict[str, Any]] = []
    for kind, directory, automatic_key in (
        ("example", "examples", "autoexamples"),
        ("bench", "benches", "autobenches"),
    ):
        declared: dict[str, dict[str, Any]] = {}
        declared_paths: set[Path] = set()
        raw_targets = manifest.get(kind, [])
        if not isinstance(raw_targets, list):
            raise ValueError(f"Cargo {kind} entry must be an array: {manifest_path}")
        for target in raw_targets:
            if not isinstance(target, dict) or not isinstance(target.get("name"), str):
                raise ValueError(f"Cargo {kind} target lacks a name: {manifest_path}")
            required = target.get("required-features", [])
            if not isinstance(required, list) or not all(
                isinstance(feature, str) for feature in required
            ):
                raise ValueError(
                    f"Cargo {kind} required-features must be strings: {manifest_path}"
                )
            declared[target["name"]] = {
                "kind": [kind],
                "name": target["name"],
                "required-features": list(required),
            }
            raw_path = target.get("path")
            if raw_path is not None:
                if not isinstance(raw_path, str):
                    raise ValueError(
                        f"Cargo {kind} path must be a string: {manifest_path}"
                    )
                declared_paths.add((manifest_path.parent / raw_path).resolve())

        if package.get(automatic_key, True):
            root = manifest_path.parent / directory
            automatic: dict[str, Path] = {}
            if root.is_dir():
                automatic.update((path.stem, path) for path in sorted(root.glob("*.rs")))
                automatic.update(
                    (path.parent.name, path)
                    for path in sorted(root.glob("*/main.rs"))
                )
            for name, path in automatic.items():
                if path.resolve() in declared_paths or name in declared:
                    continue
                declared[name] = {
                    "kind": [kind],
                    "name": name,
                    "required-features": [],
                }
        targets.extend(declared[name] for name in sorted(declared))
    return targets


def _dependency_tables(manifest: dict[str, Any]) -> list[dict[str, Any]]:
    """Return normal and target-specific dependency tables."""

    tables: list[dict[str, Any]] = []
    direct = manifest.get("dependencies", {})
    if not isinstance(direct, dict):
        raise ValueError("Cargo dependencies entry must be a table")
    tables.append(direct)
    targets = manifest.get("target", {})
    if not isinstance(targets, dict):
        raise ValueError("Cargo target entry must be a table")
    for target in targets.values():
        if not isinstance(target, dict):
            raise ValueError("Cargo target configuration must be a table")
        dependencies = target.get("dependencies", {})
        if not isinstance(dependencies, dict):
            raise ValueError("Cargo target dependencies must be a table")
        tables.append(dependencies)
    return tables


def _merge_dependency_spec(
    alias: str,
    raw: Any,
    workspace_dependencies: dict[str, Any],
) -> dict[str, Any]:
    """Resolve one dependency declaration, including ``workspace = true``."""

    if isinstance(raw, str):
        return {"version": raw}
    if not isinstance(raw, dict):
        raise ValueError(f"Cargo dependency {alias!r} has an invalid declaration")
    spec = dict(raw)
    if spec.get("workspace") is True:
        inherited = workspace_dependencies.get(alias)
        if inherited is None:
            raise ValueError(f"workspace dependency {alias!r} is not declared at root")
        base = _merge_dependency_spec(alias, inherited, {})
        base.update({key: value for key, value in spec.items() if key != "workspace"})
        spec = base
    return spec


def _resolved_features(
    root_ids: set[str],
    manifests: dict[str, dict[str, Any]],
    package_ids_by_name: dict[str, str],
    workspace_dependencies: dict[str, Any],
) -> dict[str, set[str]]:
    """Resolve workspace package features without invoking Cargo."""

    active = set(root_ids)
    requested: dict[str, set[str]] = {package_id: {"default"} for package_id in active}
    enabled: dict[str, set[str]] = {package_id: set() for package_id in manifests}

    while True:
        changed = False
        dependency_requests: dict[str, dict[str, set[str]]] = {}
        optional_dependencies: dict[str, set[str]] = {}

        for package_id in sorted(active):
            manifest = manifests[package_id]
            table = _feature_table(manifest)
            pending = list(requested.setdefault(package_id, set()))
            local_enabled: set[str] = set()
            requested_dependencies: dict[str, set[str]] = {}
            activated_optional: set[str] = set()
            while pending:
                entry = pending.pop()
                if entry.startswith("dep:"):
                    activated_optional.add(entry[4:])
                    continue
                if "/" in entry:
                    dependency, feature = entry.split("/", 1)
                    weak = dependency.endswith("?")
                    dependency = dependency.removesuffix("?")
                    if not weak:
                        activated_optional.add(dependency)
                    requested_dependencies.setdefault(dependency, set()).add(feature)
                    continue
                if entry in local_enabled:
                    continue
                local_enabled.add(entry)
                if entry in table:
                    pending.extend(table[entry])
                else:
                    # Cargo's implicit optional-dependency feature.
                    activated_optional.add(entry)
            dependency_requests[package_id] = requested_dependencies
            optional_dependencies[package_id] = activated_optional
            if local_enabled != enabled[package_id]:
                enabled[package_id] = local_enabled
                changed = True

        for package_id in sorted(active):
            manifest = manifests[package_id]
            seen_aliases: set[str] = set()
            for table in _dependency_tables(manifest):
                for alias, raw in table.items():
                    if alias in seen_aliases:
                        continue
                    seen_aliases.add(alias)
                    spec = _merge_dependency_spec(alias, raw, workspace_dependencies)
                    target_name = spec.get("package", alias)
                    if not isinstance(target_name, str):
                        raise ValueError(f"Cargo dependency {alias!r} package is invalid")
                    target_id = package_ids_by_name.get(target_name)
                    if target_id is None:
                        continue
                    optional = spec.get("optional", False)
                    if not isinstance(optional, bool):
                        raise ValueError(f"Cargo dependency {alias!r} optional is invalid")
                    activated = alias in optional_dependencies[package_id]
                    weak_only = alias in dependency_requests[package_id] and not activated
                    if optional and not activated and not (
                        weak_only and target_id in active
                    ):
                        continue
                    if target_id not in active:
                        active.add(target_id)
                        requested.setdefault(target_id, set())
                        changed = True
                    target_requests = requested.setdefault(target_id, set())
                    additions: set[str] = set()
                    default_features = spec.get("default-features", True)
                    if not isinstance(default_features, bool):
                        raise ValueError(
                            f"Cargo dependency {alias!r} default-features is invalid"
                        )
                    if default_features:
                        additions.add("default")
                    features = spec.get("features", [])
                    if not isinstance(features, list) or not all(
                        isinstance(feature, str) for feature in features
                    ):
                        raise ValueError(
                            f"Cargo dependency {alias!r} features must be strings"
                        )
                    additions.update(features)
                    additions.update(dependency_requests[package_id].get(alias, ()))
                    if not additions <= target_requests:
                        target_requests.update(additions)
                        changed = True
        if not changed:
            return enabled


def load_manifest_metadata(root: Path) -> dict[str, Any]:
    """Build the target-inventory metadata model from checked manifests only."""

    root = root.resolve(strict=True)
    root_manifest = _load_toml(root / "Cargo.toml")
    workspace = root_manifest.get("workspace")
    if not isinstance(workspace, dict):
        raise ValueError("root Cargo.toml lacks a workspace table")
    default_paths = {
        (root / relative).resolve()
        for relative in workspace.get("default-members", ())
    }
    packages: list[dict[str, Any]] = []
    manifests: dict[str, dict[str, Any]] = {}
    package_ids_by_name: dict[str, str] = {}
    workspace_members: list[str] = []
    workspace_default_members: list[str] = []
    observed_default_paths: set[Path] = set()
    for manifest_path in _workspace_manifest_paths(root, workspace):
        manifest = _load_toml(manifest_path)
        package = manifest.get("package")
        if not isinstance(package, dict) or not isinstance(package.get("name"), str):
            raise ValueError(f"workspace manifest lacks package.name: {manifest_path}")
        member = manifest_path.parent.resolve()
        package_id = f"path+{member.as_uri()}#{package['name']}"
        if package["name"] in package_ids_by_name:
            raise ValueError(f"duplicate workspace package name: {package['name']}")
        manifests[package_id] = manifest
        package_ids_by_name[package["name"]] = package_id
        packages.append(
            {
                "id": package_id,
                "name": package["name"],
                "has-dev-tools": "dev-tools" in _feature_table(manifest),
                "targets": _binary_targets(manifest_path, manifest)
                + _developer_targets(manifest_path, manifest),
            }
        )
        workspace_members.append(package_id)
        if member in default_paths:
            workspace_default_members.append(package_id)
            observed_default_paths.add(member)
    if observed_default_paths != default_paths:
        raise ValueError("workspace default-members are not all workspace packages")
    # TOML dotted tables are represented as workspace["dependencies"].
    workspace_dependencies = workspace.get("dependencies", {})
    if not isinstance(workspace_dependencies, dict):
        raise ValueError("workspace dependencies entry must be a table")
    ordinary_features = _resolved_features(
        set(workspace_default_members),
        manifests,
        package_ids_by_name,
        workspace_dependencies,
    )
    workspace_features = _resolved_features(
        set(workspace_members),
        manifests,
        package_ids_by_name,
        workspace_dependencies,
    )
    return {
        "packages": packages,
        "resolve": {
            "nodes": [
                {"id": package_id, "features": sorted(workspace_features[package_id])}
                for package_id in sorted(manifests)
            ]
        },
        "ordinary_resolved_features": {
            package_id: sorted(features)
            for package_id, features in ordinary_features.items()
        },
        "workspace_resolved_features": {
            package_id: sorted(features)
            for package_id, features in workspace_features.items()
        },
        "workspace_default_members": workspace_default_members,
        "workspace_members": workspace_members,
    }


def resolved_bins_for_members(
    metadata: dict[str, Any], member_ids: set[str], *, feature_mode: str | None = None
) -> set[tuple[str, str]]:
    """Return resolved binaries belonging to the selected package IDs."""

    feature_key = f"{feature_mode}_resolved_features" if feature_mode else ""
    if feature_key and feature_key in metadata:
        resolved_features = {
            package_id: set(features)
            for package_id, features in metadata[feature_key].items()
        }
    else:
        resolved_features = {
            node["id"]: set(node.get("features", ()))
            for node in metadata["resolve"]["nodes"]
        }
    enabled: set[tuple[str, str]] = set()
    for package in metadata["packages"]:
        package_id = package["id"]
        if package_id not in member_ids:
            continue
        features = resolved_features.get(package_id, set())
        for target in package["targets"]:
            if "bin" not in target["kind"]:
                continue
            required = set(target.get("required-features") or ())
            if required <= features:
                enabled.add((package["name"], target["name"]))
    return enabled


def resolved_default_member_bins(metadata: dict[str, Any]) -> set[tuple[str, str]]:
    """Return binaries selected by plain ``cargo build`` at the workspace root."""

    return resolved_bins_for_members(
        metadata,
        set(metadata["workspace_default_members"]),
        feature_mode="ordinary",
    )


def resolved_workspace_default_bins(
    metadata: dict[str, Any],
) -> set[tuple[str, str]]:
    """Return default-feature binaries selected by the exhaustive workspace lane."""

    return resolved_bins_for_members(
        metadata,
        set(metadata["workspace_members"]),
        feature_mode="workspace",
    )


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


def all_dev_tool_targets(
    metadata: dict[str, Any], kind: str
) -> set[tuple[str, str]]:
    """Return developer targets owned by packages with ``dev-tools``."""

    workspace_members = set(metadata["workspace_members"])
    return {
        (package["name"], target["name"])
        for package in metadata["packages"]
        if package["id"] in workspace_members and package.get("has-dev-tools", False)
        for target in package["targets"]
        if kind in target["kind"]
    }


def check_dev_tool_invocations(root: Path, metadata: dict[str, Any]) -> list[str]:
    """Reject checked commands that select a gated target without its feature."""

    target_names = {
        (kind, name)
        for kind in ("example", "bench")
        for _, name in all_dev_tool_targets(metadata, kind)
    }
    invocation = re.compile(
        r"--(?P<kind>example|bench)(?:=|[ \t]+)(?P<name>[A-Za-z0-9_-]+)"
    )
    excluded_directories = {
        ".git",
        ".venv",
        "node_modules",
        "target",
        "target-codex",
        "vendor",
    }
    errors: list[str] = []
    for path in sorted(root.rglob("*")):
        relative = path.relative_to(root)
        if any(part in excluded_directories for part in relative.parts):
            continue
        if not path.is_file() or path.suffix == ".lock":
            continue
        try:
            source = path.read_text(encoding="utf-8")
        except (OSError, UnicodeDecodeError):
            continue
        for line_number, line in enumerate(source.splitlines(), 1):
            for match in invocation.finditer(line):
                key = (match.group("kind"), match.group("name"))
                if key not in target_names:
                    continue
                if "dev-tools" not in line[match.end() :]:
                    errors.append(
                        f"{relative}:{line_number}: --{key[0]} {key[1]} must "
                        "include --features dev-tools on the same command line"
                    )
    return errors


def check_metadata(metadata: dict[str, Any]) -> list[str]:
    """Return deterministic target-inventory violations."""

    errors: list[str] = []
    default_member_ids = set(metadata["workspace_default_members"])
    default_member_names = {
        package["name"]
        for package in metadata["packages"]
        if package["id"] in default_member_ids
    }
    if default_member_names != EXPECTED_DEFAULT_MEMBERS:
        errors.append(
            "ordinary-build package roots differ from the shipping leaves: "
            f"expected {sorted(EXPECTED_DEFAULT_MEMBERS)!r}, "
            f"found {sorted(default_member_names)!r}"
        )

    ordinary = resolved_default_member_bins(metadata)
    missing = sorted(EXPECTED_DEFAULT_MEMBER_BINS - ordinary)
    unexpected = sorted(ordinary - EXPECTED_DEFAULT_MEMBER_BINS)
    if missing:
        errors.append(f"ordinary shipping binaries no longer enabled: {missing!r}")
    if unexpected:
        errors.append(f"non-shipping binaries enabled in ordinary build: {unexpected!r}")
    if len(ordinary) > MAX_DEFAULT_MEMBER_BIN_COUNT:
        errors.append(
            f"ordinary-build binary count {len(ordinary)} exceeds "
            f"{MAX_DEFAULT_MEMBER_BIN_COUNT} "
            f"(pre-refactor baseline: {BASELINE_DEFAULT_MEMBER_BIN_COUNT})"
        )

    workspace = resolved_workspace_default_bins(metadata)
    missing = sorted(EXPECTED_WORKSPACE_DEFAULT_BINS - workspace)
    unexpected = sorted(workspace - EXPECTED_WORKSPACE_DEFAULT_BINS)
    if missing:
        errors.append(f"workspace shipping binaries no longer enabled: {missing!r}")
    if unexpected:
        errors.append(f"non-shipping binaries enabled by workspace defaults: {unexpected!r}")
    if len(workspace) > MAX_WORKSPACE_DEFAULT_BIN_COUNT:
        errors.append(
            f"workspace default binary count {len(workspace)} exceeds "
            f"{MAX_WORKSPACE_DEFAULT_BIN_COUNT} "
            f"(pre-refactor baseline: {BASELINE_WORKSPACE_DEFAULT_BIN_COUNT})"
        )

    declared = all_workspace_bins(metadata)
    if len(declared) != EXPECTED_DECLARED_BIN_COUNT:
        errors.append(
            f"declared binary count {len(declared)} differs from the expected "
            f"{EXPECTED_DECLARED_BIN_COUNT} after retiring the obsolete "
            "direct-transfer and privacy-prebundle tools "
            f"(pre-refactor baseline: {BASELINE_DECLARED_BIN_COUNT})"
        )

    forbidden = sorted(
        target
        for target in declared
        if target[1] in FORBIDDEN_COMPATIBILITY_BINS
    )
    if forbidden:
        errors.append(f"retired compatibility binaries are declared: {forbidden!r}")

    expected_counts = {
        "example": EXPECTED_DEV_TOOL_EXAMPLE_COUNT,
        "bench": EXPECTED_DEV_TOOL_BENCH_COUNT,
    }
    for kind, expected_count in expected_counts.items():
        targets = all_dev_tool_targets(metadata, kind)
        if len(targets) != expected_count:
            errors.append(
                f"dev-tools {kind} count {len(targets)} differs from the expected "
                f"{expected_count}"
            )
        ungated = sorted(
            (package["name"], target["name"])
            for package in metadata["packages"]
            if package.get("has-dev-tools", False)
            for target in package["targets"]
            if kind in target["kind"]
            and "dev-tools" not in target.get("required-features", ())
        )
        if ungated:
            errors.append(
                f"developer {kind} targets are not gated by dev-tools: {ungated!r}"
            )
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

    try:
        metadata = load_manifest_metadata(args.root.resolve())
    except (OSError, ValueError, tomllib.TOMLDecodeError) as error:
        print(f"Workspace target inventory input error: {error}")
        return 2
    errors = check_metadata(metadata)
    errors.extend(check_dev_tool_invocations(args.root.resolve(), metadata))
    if errors:
        print("Workspace target inventory violations:")
        for error in errors:
            print(f"  - {error}")
        return 1

    workspace_reduction = (
        BASELINE_WORKSPACE_DEFAULT_BIN_COUNT - len(EXPECTED_WORKSPACE_DEFAULT_BINS)
    )
    print(
        "Workspace target inventory passed: "
        f"{len(EXPECTED_DEFAULT_MEMBER_BINS)} ordinary-build binaries from "
        f"{len(EXPECTED_DEFAULT_MEMBERS)} shipping leaves, "
        f"{len(EXPECTED_WORKSPACE_DEFAULT_BINS)} workspace-default binaries "
        f"({workspace_reduction} fewer than the "
        f"{BASELINE_WORKSPACE_DEFAULT_BIN_COUNT}-target baseline), "
        f"{EXPECTED_DECLARED_BIN_COUNT} total declared binaries, "
        f"{EXPECTED_DEV_TOOL_EXAMPLE_COUNT} examples and "
        f"{EXPECTED_DEV_TOOL_BENCH_COUNT} benchmarks gated by dev-tools"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
