#!/usr/bin/env python3
"""Classify and run affected Rust workspace validation lanes.

The classifier requires Python 3.9+ (and the pinned ``tomli`` on Python before
3.11), a locked Cargo workspace, and Git when paths are not supplied
explicitly. It never mutates tracked sources. Unknown, ambiguous, or deleted
Rust ownership fails closed to every lane.

Ordinary foundation-only changes retain affected library and local CLI checks;
network tests and daemon owners require a mixed source change or ``ci/full``.
Binary staging requires Cargo and uses separate target directories for the
shipping daemon and each test-feature daemon graph. Qualified corridor runners own
their source-bound bundles and never consume this downloaded PR artifact set.
"""

from __future__ import annotations

import argparse
import fnmatch
import importlib.util
import json
import re
import shutil
import subprocess
import sys
import tempfile
from collections import Counter, defaultdict, deque
from collections.abc import Iterable, Mapping, Sequence
from dataclasses import dataclass, field
from pathlib import Path, PurePosixPath
from typing import Any

try:
    import tomllib
except ModuleNotFoundError:  # Python 3.10 and earlier use the pinned backport.
    import tomli as tomllib


ROOT = Path(__file__).resolve().parents[1]
_DOCS_SPEC = importlib.util.spec_from_file_location(
    "rust_ci_kotodama_documents", ROOT / "scripts" / "check_kotodama_docs.py"
)
assert _DOCS_SPEC is not None and _DOCS_SPEC.loader is not None
KOTODAMA_DOCS = importlib.util.module_from_spec(_DOCS_SPEC)
sys.modules[_DOCS_SPEC.name] = KOTODAMA_DOCS
_DOCS_SPEC.loader.exec_module(KOTODAMA_DOCS)
DEFAULT_MANIFEST = ROOT / "ci" / "rust_lanes.toml"
CHECK_NAMES = ("clippy", "build", "test", "doc")
# The deepest signed-body test holds Deploy's native resource guard while 64
# genuine two-minute intervals expire. Give it an independent hosted job.
DEPLOY_HISTORY = "managed::stream_token_custody::body_history::"
DEPLOY_DEEP = DEPLOY_HISTORY + "deep_history_tests::"
DEPLOY_CAMPAIGN = DEPLOY_DEEP + (
    "sixty_four_genuine_bodies_bound_retained_visits_and_refuse_oldest_material_substitution"
)
DEPLOY_SLICES = {"ordinary": "node-deploy", "history": "node-deploy-history", "deep": "node-deploy-deep"}
# Spread adjacent slow Core proof tests across runners. Keep every selected
# node package together so Cargo unifies the same features in every slice.
NODE_SLICES = tuple(str(index) for index in range(1, 7))
# The SCCP key change spans two real one-hour epochs. Keep live rotation
# campaigns on separate runners without increasing harness concurrency.
NPOS_TARGET = "sumeragi_npos_committee_transition"
NPOS_CAMPAIGNS = {
    "npos-key-change": ("sccp_key_transition::actual_native_key_change_rotates_sccp_four_to_seven",),
    "npos-activation": (
        "complete_real_xor_committee_rotates_four_to_seven_to_four",
        "eight_candidates_use_overlapping_nominations_to_expand_four_to_seven",
        "three_new_stakers_expand_four_to_seven_and_certify_the_successor",
    ),
    "npos-retention": (
        "complete_dkg_but_missing_target_custody_certifies_four_retained",
        "eleven_candidates_freeze_exact_seven_and_certify_retention_without_reroll",
        "five_candidates_freeze_exact_four_and_certify_retention_without_reroll",
        "overfull_pool_freezes_seven_then_missing_incumbent_custody_certifies_four_retained",
    ),
}
INTEGRATION_TARGETS = ("core_api", "network_functional", "sccp_lanes")
INTEGRATION_SLICES = ("ordinary", *INTEGRATION_TARGETS, "npos", *NPOS_CAMPAIGNS)
LANE_NAME = re.compile(r"[a-z0-9][a-z0-9_-]*")
# Keep execution ownership intact while fitting its four checks into hosted jobs.
EXECUTION_JOB_GROUPS = {
    "execution-model": {"iroha_data_model", "iroha_data_model_derive",
                        "iroha_executor_data_model", "iroha_executor_data_model_derive"},
    "execution-vm": {"ivm", "ivm_abi", "ivm_artifact_admission", "kotodama_lang",
                     "kotodama_surface", "kotodama_toolchain", "kotodama_verify"},
    "execution-kagemusha": {"iroha_kagemusha_proof"},
    # Also tested with `accel`, which no package of the lane enables.
    "execution-ballot": {"iroha_parliament_ballot", "iroha_parliament_ballot_proof", "iroha_zkp_vole"},
}


@dataclass(frozen=True)
class BinaryArtifact:
    """One executable with an explicit Cargo owner and feature isolation boundary."""

    package: str
    binary: str
    features: tuple[str, ...] = ()
    target_group: str = "shipping"


BINARY_ARTIFACTS = {
    "iroha3d": BinaryArtifact("irohad", "iroha3d"),
    "iroha3d_taira": BinaryArtifact("irohad", "iroha3d_taira"),
    "iroha_test_runtime_provider_broker": BinaryArtifact(
        "irohad", "iroha_test_runtime_provider_broker", ("test-network-disposable-broker",), "disposable-broker"
    ),
    "iroha": BinaryArtifact("iroha_cli", "iroha"),
    "kagami": BinaryArtifact("iroha_kagami", "kagami"),
    "koto": BinaryArtifact("kotodama_toolchain", "koto"),
    "sorafs_cli": BinaryArtifact(
        "sorafs_orchestrator", "sorafs_cli", ("cli-orchestrator", "moderation-grpc")
    ),
    "iroha3d_private_settlement_routes": BinaryArtifact(
        "irohad", "iroha3d", ("test-network-private-settlement-route-control",), "private-settlement-route-control"
    ),
}
PACKAGE_NAME_CHARACTERS = frozenset(
    "-_0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ"
)


class ClassificationError(RuntimeError):
    """Report invalid metadata, manifest, paths, or command-line inputs."""


@dataclass(frozen=True)
class WorkspacePackage:
    """A workspace package and its repository-relative owning directory."""

    package_id: str
    name: str
    directory: PurePosixPath


@dataclass(frozen=True)
class BinaryConsumer:
    """A routed check using downloaded binaries or its own qualified build protocol."""

    packages: tuple[str, ...]
    paths: tuple[str, ...]
    binaries: tuple[str, ...]
    kotodama_document_inventory: str | None = None
    qualified_runner: str | None = None


@dataclass(frozen=True)
class LaneManifest:
    """Validated lane ownership and non-package path-routing policy."""

    lanes: dict[str, tuple[str, ...]]
    generated_patterns: tuple[str, ...]
    all_patterns: tuple[str, ...]
    ignore_patterns: tuple[str, ...]
    lane_patterns: dict[str, tuple[str, ...]]
    package_binaries: dict[str, tuple[str, ...]] = field(default_factory=dict)
    consumers: dict[str, BinaryConsumer] = field(default_factory=dict)
    daemon_packages: tuple[str, ...] = ()

    @property
    def package_lane(self) -> dict[str, str]:
        """Return the unique primary lane for every configured package."""

        return {
            package: lane
            for lane, packages in self.lanes.items()
            for package in packages
        }


def _job(lane: str, packages: Sequence[str], **options: Any) -> dict[str, Any]:
    """Format a selected group of packages for a GitHub Actions matrix."""
    return {"lane": lane, "packages": ",".join(packages), "package_count": len(packages), **options}


def _binary_free_jobs(
    lanes: Mapping[str, Sequence[str]], *, hosted_tests: bool = False,
) -> tuple[list[dict[str, Any]], list[dict[str, Any]]]:
    """Route hosted jobs after binary routing, preserving isolated compile ownership."""
    standard, swap = [], []
    for lane, packages in lanes.items():
        node = hosted_tests and lane == "node"
        if node and "iroha_deploy" in packages:
            swap.extend(
                _job(name, ("iroha_deploy",), compile_unit_budget=False, deploy_slice=part)
                for part, name in DEPLOY_SLICES.items()
            )
            packages = [name for name in packages if name != "iroha_deploy"]
        if node and "iroha_core" in packages:
            swap.extend(
                _job("node" if part == NODE_SLICES[0] else f"node-{part}", packages,
                     compile_unit_budget=False, node_slice=part)
                for part in NODE_SLICES
            )
            continue
        if not packages:
            continue
        if lane != "execution":
            # The CLI library's offline OpenSSH probe uses the host-provisioned container.
            if "iroha_core" in packages or (node and "iroha_cli_lib" in packages):
                swap.append(_job(lane, packages, compile_unit_budget=False))
            else:
                standard.append(_job(lane, packages))
            continue
        groups: dict[str, list[str]] = {}
        for package in packages:
            job = next((name for name, members in EXECUTION_JOB_GROUPS.items()
                        if package in members), "execution")
            groups.setdefault(job, []).append(package)
        # Every selection of execution historically measured the data-model graph.
        # If that owner is absent, one of the selected jobs still enforces the guard.
        budget_job = "execution-model" if "execution-model" in groups else next(iter(groups))
        for job, members in groups.items():
            name = "execution-privacy" if "iroha_core_privacy" in members else job
            swap.append(_job(name, members, compile_unit_budget=job == budget_job))
    return standard, swap


@dataclass(frozen=True)
class Classification:
    """Affected packages, lanes, and the evidence used to select them."""

    changed_paths: tuple[str, ...]
    changed_packages: tuple[str, ...]
    impacted_packages: tuple[str, ...]
    lane_packages: dict[str, tuple[str, ...]]
    full: bool
    reasons: tuple[str, ...]
    package_binaries: dict[str, tuple[str, ...]] = field(default_factory=dict)
    consumers: dict[str, bool] = field(default_factory=dict)
    binaries: tuple[str, ...] = ()
    foundation_only: bool = False
    deferred_packages: tuple[str, ...] = ()
    deferred_consumers: tuple[str, ...] = ()

    @property
    def has_rust(self) -> bool:
        """Return whether at least one Rust lane must run."""

        return bool(self.lane_packages)

    def as_dict(self) -> dict[str, Any]:
        """Return a deterministic JSON-compatible representation."""

        binary_free: dict[str, list[str]] = defaultdict(list)
        binary = []
        for lane, packages in self.lane_packages.items():
            network = []
            for package in packages:
                if self.package_binaries.get(package):
                    network.append(package)
                else:
                    binary_free[lane].append(package)
            if "integration_tests" in network:
                if lane != "integration" or network != ["integration_tests"]:
                    raise ClassificationError("expected a dedicated integration_tests network owner")
                for part in INTEGRATION_SLICES:
                    name = lane if part == "ordinary" else f"{lane}-{part.replace('_', '-')}"
                    binary.append(_job(name, network, integration_slice=part))
            elif network:
                binary.append(_job(lane, network))
        standard, swap = _binary_free_jobs(binary_free, hosted_tests=True)
        privacy = [row for row in swap if row["lane"] == "execution-privacy"]
        swap = [row for row in swap if row["lane"] != "execution-privacy"]
        return {
            "version": 2,
            "has_rust": self.has_rust,
            "full": self.full,
            "foundation_only": self.foundation_only,
            "deferred_packages": list(self.deferred_packages),
            "deferred_consumers": list(self.deferred_consumers),
            "changed_paths": list(self.changed_paths),
            "changed_packages": list(self.changed_packages),
            "impacted_packages": list(self.impacted_packages),
            "lanes": [
                {"name": lane, "packages": list(packages)}
                for lane, packages in self.lane_packages.items()
            ],
            "matrix": {"include": [_job(lane, names) for lane, names in self.lane_packages.items()]},
            "binary_free_matrix": {"include": [_job(lane, names) for lane, names in binary_free.items()]},
            "binary_matrix": {"include": binary},
            "standard_matrix": {"include": standard},
            "swap_matrix": {"include": swap},
            "has_standard_rust": bool(standard),
            "has_swap_rust": bool(swap),
            "has_privacy_rust": bool(privacy),
            "privacy_packages": privacy[0]["packages"] if privacy else "",
            "privacy_compile_unit_budget": any(row["compile_unit_budget"] for row in privacy),
            "has_binary_free_rust": bool(binary_free),
            "has_binary_rust": bool(binary),
            "has_binaries": bool(self.binaries),
            "binaries": list(self.binaries),
            "consumers": self.consumers,
            "reasons": list(self.reasons),
        }


def _command_summary(command: Sequence[str]) -> str:
    """Do not print thousands of exact libtest filters on a single CI log line."""
    if "--exact" in command and len(command) > 200:
        start = command.index("--exact") + 1
        return f"{' '.join(command[:start])} <{len(command) - start} test names>"
    return " ".join(command)


def _run(
    command: Sequence[str],
    *,
    cwd: Path = ROOT,
    capture_output: bool = True,
    stream_stderr: bool = False,
    node_console: bool = False,
) -> subprocess.CompletedProcess[str]:
    """Run one command and convert failures into concise classifier errors."""

    try:
        if node_console:
            # A Log instruction writes directly to stdout even under libtest
            # --quiet. Keep multi-MiB payloads out of the hosted console while
            # retaining Cargo's stderr, exit status and the complete listings.
            with subprocess.Popen(command, cwd=cwd, stdout=subprocess.PIPE,
                                  text=True, errors="replace") as child:
                assert child.stdout is not None
                for line in child.stdout:
                    if len(line) > 16_384 and "log_isi" in line:
                        omitted = len(line) - 8192
                        line = f"{line[:4096]} ... [{omitted} characters omitted] ... {line[-4096:]}"
                    print(line, end="", flush=True)
                result = subprocess.CompletedProcess(command, child.wait())
                result.check_returncode()
                return result
        return subprocess.run(
            command,
            cwd=cwd,
            check=True,
            stdout=subprocess.PIPE if capture_output else None,
            stderr=subprocess.PIPE if capture_output and not stream_stderr else None,
            text=True,
        )
    except FileNotFoundError as error:
        raise ClassificationError(
            f"required executable is unavailable: {command[0]}"
        ) from error
    except subprocess.CalledProcessError as error:
        detail = "" if stream_stderr else (error.stderr or error.stdout or "").strip()
        suffix = f": {detail}" if detail else ""
        raise ClassificationError(
            f"command failed ({_command_summary(command)}){suffix}"
        ) from error


def load_cargo_metadata(
    *, root: Path = ROOT, metadata_path: Path | None = None
) -> dict[str, Any]:
    """Load full locked Cargo metadata, including the dependency resolve graph."""

    if metadata_path is not None:
        try:
            return json.loads(metadata_path.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError) as error:
            raise ClassificationError(
                f"cannot load Cargo metadata from {metadata_path}: {error}"
            ) from error
    result = _run(
        ("cargo", "metadata", "--locked", "--format-version", "1"),
        cwd=root,
    )
    try:
        return json.loads(result.stdout)
    except json.JSONDecodeError as error:
        raise ClassificationError(f"Cargo metadata is not valid JSON: {error}") from error


def _repository_relative(path: Path, root: Path) -> PurePosixPath:
    """Return a normalized repository-relative path or fail safely."""

    try:
        relative = path.resolve().relative_to(root.resolve())
    except ValueError as error:
        raise ClassificationError(f"path is outside the repository: {path}") from error
    return PurePosixPath(relative.as_posix())


def workspace_packages(
    metadata: dict[str, Any], *, root: Path = ROOT
) -> dict[str, WorkspacePackage]:
    """Extract unique workspace package ownership from Cargo metadata."""

    member_ids = set(metadata.get("workspace_members", ()))
    packages: dict[str, WorkspacePackage] = {}
    for raw in metadata.get("packages", ()):
        if raw.get("id") not in member_ids:
            continue
        name = raw.get("name")
        manifest_path = raw.get("manifest_path")
        if not isinstance(name, str) or not isinstance(manifest_path, str):
            raise ClassificationError(
                "Cargo metadata contains an invalid workspace package"
            )
        if name in packages:
            raise ClassificationError(f"workspace package name is not unique: {name}")
        directory = _repository_relative(Path(manifest_path).parent, root)
        packages[name] = WorkspacePackage(raw["id"], name, directory)
    missing_ids = member_ids - {package.package_id for package in packages.values()}
    if missing_ids:
        raise ClassificationError(
            f"Cargo metadata omits workspace package records: {sorted(missing_ids)}"
        )
    return packages


def load_lane_manifest(path: Path = DEFAULT_MANIFEST) -> LaneManifest:
    """Load the checked-in TOML lane manifest without third-party dependencies."""

    try:
        raw = tomllib.loads(path.read_text(encoding="utf-8"))
    except (OSError, tomllib.TOMLDecodeError) as error:
        raise ClassificationError(f"cannot load lane manifest {path}: {error}") from error
    if raw.get("version") != 1:
        raise ClassificationError("lane manifest version must be 1")
    daemon_packages = raw.get("daemon_packages", [])
    if (
        not isinstance(daemon_packages, list)
        or not all(isinstance(package, str) and package for package in daemon_packages)
        or len(set(daemon_packages)) != len(daemon_packages)
    ):
        raise ClassificationError("daemon_packages must list unique package names")
    raw_lanes = raw.get("lanes")
    if not isinstance(raw_lanes, dict) or not raw_lanes:
        raise ClassificationError("lane manifest must define at least one lane")
    lanes: dict[str, tuple[str, ...]] = {}
    for lane, settings in raw_lanes.items():
        # Workflow matrices use these keys in cache and artifact names.
        if not LANE_NAME.fullmatch(lane):
            raise ClassificationError(
                f"lane name must match {LANE_NAME.pattern}: {lane!r}"
            )
        if not isinstance(settings, dict):
            raise ClassificationError(f"lane {lane!r} must be a table")
        packages = settings.get("packages")
        if not isinstance(packages, list) or not all(
            isinstance(package, str) and package for package in packages
        ):
            raise ClassificationError(f"lane {lane!r} must list package names")
        lanes[lane] = tuple(packages)

    raw_paths = raw.get("paths", {})
    if not isinstance(raw_paths, dict):
        raise ClassificationError("paths must be a table")
    generated_patterns = _patterns(raw_paths.get("generated", ()), "paths.generated")
    all_patterns = _patterns(raw_paths.get("all", ()), "paths.all")
    ignore_patterns = _patterns(raw_paths.get("ignore", ()), "paths.ignore")
    raw_lane_patterns = raw_paths.get("lanes", {})
    if not isinstance(raw_lane_patterns, dict):
        raise ClassificationError("paths.lanes must be a table")
    unknown_path_lanes = set(raw_lane_patterns) - set(lanes)
    if unknown_path_lanes:
        raise ClassificationError(
            f"path mappings reference unknown lanes: {sorted(unknown_path_lanes)}"
        )
    lane_patterns = {
        lane: _patterns(raw_lane_patterns.get(lane, ()), f"paths.lanes.{lane}")
        for lane in lanes
    }
    raw_binary_packages = raw.get("package_binaries", {})
    if not isinstance(raw_binary_packages, dict):
        raise ClassificationError("package_binaries must be a table")
    package_binaries = {
        package: _binary_names(names, f"package_binaries.{package}")
        for package, names in raw_binary_packages.items()
    }
    raw_consumers = raw.get("consumers", {})
    if not isinstance(raw_consumers, dict):
        raise ClassificationError("consumers must be a table")
    consumers = {}
    for name, consumer in raw_consumers.items():
        if (
            not name
            or not set(name) <= PACKAGE_NAME_CHARACTERS
            or not isinstance(consumer, dict)
        ):
            raise ClassificationError(f"invalid binary consumer: {name!r}")
        unknown = set(consumer) - {
            "packages", "paths", "binaries", "kotodama_document_inventory", "qualified_runner"
        }
        if unknown:
            raise ClassificationError(f"consumers.{name} has unknown fields: {sorted(unknown)}")
        consumer_packages = consumer.get("packages", [])
        if not isinstance(consumer_packages, list) or not all(
            isinstance(package, str) and package for package in consumer_packages
        ):
            raise ClassificationError(f"consumers.{name}.packages must list package names")
        inventory = consumer.get("kotodama_document_inventory")
        if inventory is not None and (
            not isinstance(inventory, str)
            or _normalize_changed_path(inventory) != inventory
            or not inventory.endswith(".json")
        ):
            raise ClassificationError(f"consumers.{name}.kotodama_document_inventory must name a repository JSON path")
        runner = consumer.get("qualified_runner")
        if runner is not None and (
            not isinstance(runner, str)
            or _normalize_changed_path(runner) != runner
            or not runner.startswith("ci/")
            or not runner.endswith(".sh")
        ):
            raise ClassificationError(f"consumers.{name}.qualified_runner must name a repository ci shell runner")
        binaries = _binary_names(
            consumer.get("binaries"), f"consumers.{name}.binaries", allow_empty=runner is not None
        )
        if runner is not None and binaries:
            raise ClassificationError(f"consumers.{name} cannot mix qualified and downloaded binary owners")
        consumers[name] = BinaryConsumer(
            packages=tuple(consumer_packages),
            paths=_patterns(consumer.get("paths", []), f"consumers.{name}.paths"),
            binaries=binaries,
            kotodama_document_inventory=inventory,
            qualified_runner=runner,
        )
    return LaneManifest(
        lanes=lanes,
        generated_patterns=generated_patterns,
        all_patterns=all_patterns,
        ignore_patterns=ignore_patterns,
        lane_patterns=lane_patterns,
        package_binaries=package_binaries,
        consumers=consumers,
        daemon_packages=tuple(daemon_packages),
    )


def _binary_names(raw: Any, field: str, *, allow_empty: bool = False) -> tuple[str, ...]:
    """Accept only explicit, unique artifact names and intentionally owned empty unions."""

    if (
        not isinstance(raw, (list, tuple))
        or (not raw and not allow_empty)
        or not all(isinstance(name, str) and name in BINARY_ARTIFACTS for name in raw)
        or len(set(raw)) != len(raw)
    ):
        raise ClassificationError(f"{field} must list unique binary artifacts")
    return tuple(sorted(raw))


def _patterns(raw: Any, field: str) -> tuple[str, ...]:
    """Validate and normalize a list of repository-relative glob patterns."""

    if not isinstance(raw, (list, tuple)) or not all(
        isinstance(pattern, str) and pattern and not pattern.startswith("/")
        for pattern in raw
    ):
        raise ClassificationError(f"{field} must contain relative glob strings")
    return tuple(raw)


def validate_manifest(
    manifest: LaneManifest, packages: dict[str, WorkspacePackage]
) -> None:
    """Require exact, unique coverage of every current workspace package."""

    configured = Counter(package for members in manifest.lanes.values() for package in members)
    duplicates = sorted(package for package, count in configured.items() if count > 1)
    workspace_names = set(packages)
    missing = sorted(workspace_names - configured.keys())
    stale = sorted(configured.keys() - workspace_names)
    errors = []
    if duplicates:
        errors.append(f"packages assigned to multiple lanes: {duplicates}")
    if missing:
        errors.append(f"workspace packages missing from lanes: {missing}")
    if stale:
        errors.append(f"lane packages absent from workspace: {stale}")
    binary_owners = set(manifest.package_binaries).union(manifest.daemon_packages)
    for name, consumer in manifest.consumers.items():
        binary_owners.update(consumer.packages)
        _binary_names(
            consumer.binaries, f"consumers.{name}.binaries",
            allow_empty=consumer.qualified_runner is not None,
        )
    for name, binaries in manifest.package_binaries.items():
        _binary_names(binaries, f"package_binaries.{name}")
    unknown_binary_owners = sorted(binary_owners - workspace_names)
    if unknown_binary_owners:
        errors.append(f"binary requirements reference unknown packages: {unknown_binary_owners}")
    pattern_owners: dict[str, list[str]] = defaultdict(list)
    for pattern in manifest.generated_patterns:
        pattern_owners[pattern].append("generated")
    for pattern in manifest.all_patterns:
        pattern_owners[pattern].append("all")
    for pattern in manifest.ignore_patterns:
        pattern_owners[pattern].append("ignore")
    for lane, patterns in manifest.lane_patterns.items():
        for pattern in patterns:
            pattern_owners[pattern].append(lane)
    duplicate_patterns = {
        pattern: owners
        for pattern, owners in pattern_owners.items()
        if len(owners) > 1
    }
    if duplicate_patterns:
        errors.append(f"path patterns have multiple owners: {duplicate_patterns}")
    if errors:
        raise ClassificationError("; ".join(errors))


def impacted_packages(
    seeds: set[str], metadata: dict[str, Any], packages: dict[str, WorkspacePackage]
) -> set[str]:
    """Follow library and build edges through every package, including external crates.

    A dev-only dependency can affect its owner's tests, but it does not become
    part of the library consumed by downstream packages. A separate normal
    path to that same owner must still propagate.
    """

    by_id = {package.package_id: package.name for package in packages.values()}
    resolve = metadata.get("resolve")
    if not isinstance(resolve, dict) or not isinstance(resolve.get("nodes"), list):
        raise ClassificationError(
            "full Cargo metadata with a dependency resolve graph is required"
        )
    reverse: dict[str, set[str]] = defaultdict(set)
    tests: dict[str, set[str]] = defaultdict(set)
    for node in resolve["nodes"]:
        for dependency in node.get("deps", ()):
            kinds = dependency.get("dep_kinds", ())
            dev_only = kinds and all(kind.get("kind") == "dev" for kind in kinds)
            edges = tests if dev_only else reverse
            edges[dependency["pkg"]].add(node["id"])

    visited = {packages[name].package_id for name in seeds}
    queue = deque(visited)
    affected = set(visited)
    while queue:
        package = queue.popleft()
        affected.update(tests.get(package, ()))
        for owner in reverse.get(package, ()):
            if owner not in visited:
                visited.add(owner)
                affected.add(owner)
                queue.append(owner)
    return {by_id[package] for package in affected if package in by_id}


def _normalize_changed_path(raw_path: str) -> str:
    """Normalize one Git path and reject absolute or parent traversal paths."""

    normalized = raw_path.replace("\\", "/").removeprefix("./")
    path = PurePosixPath(normalized)
    if not normalized or path.is_absolute() or ".." in path.parts:
        raise ClassificationError(f"invalid changed path: {raw_path!r}")
    return path.as_posix()


def _matches(path: str, patterns: Iterable[str]) -> bool:
    """Return whether a repository path matches any configured glob."""

    return any(fnmatch.fnmatchcase(path, pattern) for pattern in patterns)


def _owning_package(
    path: str, packages: dict[str, WorkspacePackage]
) -> str | None:
    """Find the deepest workspace package directory that owns a changed path."""

    parts = PurePosixPath(path).parts
    candidates = []
    for package in packages.values():
        directory_parts = package.directory.parts
        if parts[: len(directory_parts)] == directory_parts:
            candidates.append((len(directory_parts), package.name))
    if not candidates:
        return None
    return max(candidates)[1]


def classify_paths(
    changed_paths: Iterable[str],
    *,
    metadata: dict[str, Any],
    manifest: LaneManifest,
    root: Path = ROOT,
    base_revision: str = "HEAD",
) -> Classification:
    """Classify changed paths and expand package changes through reverse dependencies."""

    packages = workspace_packages(metadata, root=root)
    validate_manifest(manifest, packages)
    normalized_paths = tuple(
        sorted({_normalize_changed_path(path) for path in changed_paths})
    )
    seed_packages: set[str] = set()
    full = False
    reasons: list[str] = []
    # Prose inside packages or consumer directories is still documentation.
    # The executable document inventory below independently selects compiler
    # inputs, including deleted fences, without selecting unrelated binaries.
    source_paths = tuple(
        path for path in normalized_paths
        if not _matches(path, manifest.generated_patterns)
        and PurePosixPath(path).suffix.lower() not in (".md", ".mdx")
    )
    for path in source_paths:
        owner = _owning_package(path, packages)
        if owner is not None:
            seed_packages.add(owner)
            continue

        all_match = _matches(path, manifest.all_patterns)
        ignore_match = _matches(path, manifest.ignore_patterns)
        mapped_lanes = {
            lane
            for lane, patterns in manifest.lane_patterns.items()
            if _matches(path, patterns)
        }
        match_kinds = int(all_match) + int(ignore_match) + int(bool(mapped_lanes))
        if len(mapped_lanes) > 1:
            full = True
            reasons.append(
                f"ambiguous lane mapping ({', '.join(sorted(mapped_lanes))}): {path}"
            )
        elif match_kinds > 1:
            full = True
            reasons.append(f"ambiguous path mapping: {path}")
        elif all_match:
            full = True
            reasons.append(f"full-workspace input changed: {path}")
        elif mapped_lanes:
            for lane in mapped_lanes:
                seed_packages.update(manifest.lanes[lane])
        elif ignore_match:
            continue
        else:
            full = True
            reasons.append(f"unmapped path changed: {path}")

    if full:
        seed_packages = set(packages)
    impacted = impacted_packages(seed_packages, metadata, packages)
    # Ordinary foundation-only changes retain every binary-free reverse
    # dependant, while node-launching checks belong to the explicit full tier.
    # A mixed source change or a direct consumer input still selects its checks.
    foundation_only = (
        not full and bool(seed_packages) and seed_packages.issubset(manifest.lanes.get("foundation", ()))
    )
    deferred_packages = impacted.intersection(
        set(manifest.package_binaries).union(manifest.daemon_packages)
    ) if foundation_only else set()
    selected_packages = impacted - deferred_packages
    if foundation_only:
        reasons.append(
            "foundation-only source tier retains binary-free reverse dependants; "
            "package-triggered network checks require ci/full or mixed source changes"
        )
    lane_packages = {
        lane: tuple(sorted(affected))
        for lane, members in manifest.lanes.items()
        if (affected := selected_packages.intersection(members))
    }
    package_binaries = {
        package: manifest.package_binaries[package]
        for package in sorted(selected_packages)
        if package in manifest.package_binaries
    }
    consumers = {
        name: full or (not foundation_only and bool(impacted.intersection(consumer.packages))) or any(
            _matches(path, consumer.paths) for path in source_paths
        ) or consumer.qualified_runner in source_paths
        for name, consumer in manifest.consumers.items()
    }
    for name, consumer in manifest.consumers.items():
        inventory = consumer.kotodama_document_inventory
        if consumers[name] or inventory is None:
            continue
        if inventory in normalized_paths:
            consumers[name] = True
            reasons.append(f"executable documentation inventory changed: {inventory}")
            continue
        try:
            documents = KOTODAMA_DOCS.changed_executable_documents(
                [Path(path) for path in normalized_paths
                 if not _matches(path, manifest.generated_patterns)],
                root, root / inventory, base_revision=base_revision,
            )
        except KOTODAMA_DOCS.DocumentationCheckError as error:
            consumers[name] = True
            reasons.append(f"executable documentation requires conservative validation: {error}")
        else:
            consumers[name] = bool(documents)
            reasons.extend(f"executable documentation source changed: {path}" for path in documents)
    binaries = {binary for names in package_binaries.values() for binary in names}
    for name, selected in consumers.items():
        if selected:
            binaries.update(manifest.consumers[name].binaries)
    return Classification(
        changed_paths=normalized_paths,
        changed_packages=tuple(sorted(seed_packages)),
        impacted_packages=tuple(sorted(impacted)),
        lane_packages=lane_packages,
        full=full,
        reasons=tuple(dict.fromkeys(reasons)),
        package_binaries=package_binaries,
        consumers=consumers,
        binaries=tuple(sorted(binaries)),
        foundation_only=foundation_only,
        deferred_packages=tuple(sorted(deferred_packages)),
        deferred_consumers=tuple(sorted(
            name for name, consumer in manifest.consumers.items()
            if foundation_only and not consumers[name] and impacted.intersection(consumer.packages)
        )),
    )


def git_changed_paths(base: str | None, *, root: Path = ROOT) -> tuple[str, ...]:
    """Return committed, staged, unstaged, and untracked paths for local routing."""

    paths: set[str] = set()
    if base:
        merge_base = _run(
            ("git", "merge-base", base, "HEAD"), cwd=root
        ).stdout.strip()
        if not merge_base:
            raise ClassificationError(f"cannot find merge base for {base!r}")
        paths.update(
            _git_nul_paths(
                (
                    "git",
                    "diff",
                    "--no-renames",
                    "--name-only",
                    "--diff-filter=ACDMRTUXB",
                    "-z",
                    f"{merge_base}...HEAD",
                ),
                root=root,
            )
        )
    paths.update(
        _git_nul_paths(
            (
                "git",
                "diff",
                "--no-renames",
                "--name-only",
                "--diff-filter=ACDMRTUXB",
                "-z",
                "HEAD",
            ),
            root=root,
        )
    )
    paths.update(
        _git_nul_paths(
            (
                "git",
                "diff",
                "--cached",
                "--no-renames",
                "--name-only",
                "--diff-filter=ACDMRTUXB",
                "-z",
                "HEAD",
            ),
            root=root,
        )
    )
    paths.update(
        _git_nul_paths(
            ("git", "ls-files", "--others", "--exclude-standard", "-z"),
            root=root,
        )
    )
    return tuple(sorted(path for path in paths if path))


def _git_nul_paths(command: Sequence[str], *, root: Path) -> tuple[str, ...]:
    """Read an unambiguous NUL-delimited path list from Git."""

    return tuple(path for path in _run(command, cwd=root).stdout.split("\0") if path)


def configured_base_ref(root: Path = ROOT) -> str | None:
    """Return the integration branch recorded in ci/default_base_ref, when there is one."""

    try:
        lines = (root / "ci" / "default_base_ref").read_text(encoding="utf-8").splitlines()
    except OSError:
        return None
    for line in lines:
        value = line.split("#", 1)[0].strip()
        if value:
            return value
    return None


def default_base(root: Path = ROOT) -> str | None:
    """Choose a discoverable local comparison base without network access."""

    configured = configured_base_ref(root)
    references = (*((configured,) if configured else ()), "origin/main", "@{upstream}", "HEAD^")
    for reference in references:
        result = subprocess.run(
            ("git", "rev-parse", "--verify", "--quiet", reference),
            cwd=root,
            capture_output=True,
            text=True,
        )
        if result.returncode == 0:
            return reference
    return None


# These owning features select spec §13.4 mutations and are deliberately rejected
# by ordinary non-test Model/Core/daemon/SDK/payment/Deploy/Torii compilation (Sumeragi isolates its cfg
# through build.rs). Dedicated nightly mutation jobs own their valid libtests.
MUTATION_FEATURE_OWNERS = frozenset(
    {"iroha_data_model", "iroha_core", "irohad_lib", "iroha_sumeragi", "iroha", "iroha_payment", "iroha_deploy", "iroha_torii", "norito", "iroha_p2p"}
)


def workspace_check_features(root: Path = ROOT) -> dict[str, tuple[str, ...]]:
    """Read every supported lint/doc feature, including implicit optional edges.

    Only owning ``mutation-testing`` features are excluded. Fixture constructors,
    simulator and isolated test-network features remain part of these diagnostic
    checks; this matrix does not qualify a shipping feature graph. A new feature
    forwarding a mutation switch is refused rather than silently losing coverage.
    """

    workspace = tomllib.loads((root / "Cargo.toml").read_text())["workspace"]
    excluded = {(root / path).resolve() for path in workspace.get("exclude", ())}
    workspace_dependencies = workspace.get("dependencies", {})
    inventory: dict[str, tuple[str, ...]] = {}
    for pattern in workspace["members"]:
        for directory in sorted(root.glob(pattern)):
            manifest = directory / "Cargo.toml"
            if directory.resolve() in excluded or not manifest.is_file():
                continue
            payload = tomllib.loads(manifest.read_text())
            package = payload["package"]["name"]
            if package in inventory:
                raise ClassificationError(f"duplicate workspace feature owner: {package}")
            features = payload.get("features", {})
            if not isinstance(features, dict) or any(
                not isinstance(name, str) or not isinstance(values, list)
                or not all(isinstance(value, str) for value in values)
                for name, values in features.items()
            ):
                raise ClassificationError(f"invalid feature table: {manifest}")
            if "mutation-testing" in features and package not in MUTATION_FEATURE_OWNERS:
                raise ClassificationError(f"unreviewed mutation feature owner: {package}")
            for name, values in features.items():
                if name == "mutation-testing":
                    continue
                if any(value == "mutation-testing" or value.endswith("/mutation-testing")
                       for value in values):
                    raise ClassificationError(
                        f"supported feature forwards a test-only mutation: {package}/{name}"
                    )
            dependency_tables = [payload]
            dependency_tables.extend(payload.get("target", {}).values())
            optional = set()
            for table in dependency_tables:
                for kind in ("dependencies", "build-dependencies", "dev-dependencies"):
                    for alias, spec in table.get(kind, {}).items():
                        if not isinstance(spec, dict):
                            continue
                        inherited = {}
                        if spec.get("workspace", False):
                            inherited = workspace_dependencies.get(alias)
                            if isinstance(inherited, str):
                                inherited = {}
                            elif not isinstance(inherited, dict):
                                raise ClassificationError(f"missing workspace dependency: {alias}")
                            selected_features = (*inherited.get("features", ()), *spec.get("features", ()))
                        else:
                            selected_features = spec.get("features", ())
                        dependency_owner = spec.get("package", inherited.get("package", alias))
                        if (kind == "dev-dependencies" and dependency_owner == package
                                and package in MUTATION_FEATURE_OWNERS):
                            raise ClassificationError(
                                f"self dev-dependency defeats owning mutation libtests: {package}/{alias}"
                            )
                        if "mutation-testing" in selected_features:
                            raise ClassificationError(
                                f"dependency forwards a test-only mutation: {package}/{alias}"
                            )
                        if spec.get("optional", False):
                            optional.add(alias)
            # `dep:alias` anywhere disables Cargo's implicit alias feature. Explicit
            # [features] keys still exist, even when their name equals that alias.
            hidden_optional = {value[4:] for values in features.values() for value in values
                               if value.startswith("dep:")}
            supported = set(features) | (optional - hidden_optional)
            supported.discard("mutation-testing")
            inventory[package] = tuple(sorted(supported))
    if not inventory:
        raise ClassificationError("workspace feature inventory is empty")
    return inventory


def _supported_feature_args(
    packages: Sequence[str], inventory: Mapping[str, Sequence[str]]
) -> list[str]:
    """Select the complete supported matrix without a non-test mutation switch."""

    missing = sorted(set(packages) - set(inventory))
    if missing:
        raise ClassificationError(f"missing workspace feature owners: {missing}")
    features = []
    for package in packages:
        names = inventory[package]
        if len(names) != len(set(names)) or any(
            not name or not set(name) <= PACKAGE_NAME_CHARACTERS or name == "mutation-testing"
            for name in names
        ):
            raise ClassificationError(f"invalid supported feature matrix: {package}")
        features.extend(f"{package}/{name}" for name in sorted(names))
    return ["--features", ",".join(features)] if features else []


# Per-package features that complete `cargo test` coverage of the package's own targets.
TEST_FEATURES = (
    ("iroha_torii", "iroha_torii/test-fixtures"),
    ("iroha_release_bundle", "iroha_release_bundle/dev-tools"),
    ("iroha_native_source_delivery", "iroha_native_source_delivery/dev-tools"),
    ("iroha_core", "iroha_core/dev-tools"),
    ("iroha_adoption_import", "iroha_adoption_import/adoption-tools"),
)


def commands_for_checks(
    packages: Sequence[str], checks: Sequence[str],
    *, features_by_package: Mapping[str, Sequence[str]] | None = None,
    workspace: bool = False,
) -> list[list[str]]:
    """Build locked, package-scoped Cargo validation commands."""

    if not packages:
        return []
    invalid_packages = [
        package
        for package in packages
        if not package or not set(package) <= PACKAGE_NAME_CHARACTERS
    ]
    if invalid_packages:
        raise ClassificationError(f"invalid Cargo package names: {invalid_packages}")
    package_args = (["--workspace"] if workspace else [
        argument for package in packages for argument in ("-p", package)
    ])
    diagnostics = []
    if any(check in ("clippy", "doc") for check in checks):
        inventory = workspace_check_features() if features_by_package is None else features_by_package
        # Cargo unifies features even across different selected packages. Neither the
        # Core cut source nor the offline runner that forwards it can share a build
        # with a daemon, including one pulled in by a test dependency. Keep ordinary
        # Core coverage and check each offline owner with its full matrix separately.
        shared = dict(inventory)
        if workspace or len(packages) > 1:
            for owner, feature in (
                ("iroha_core", "taira-cut"),
                ("iroha_adoption_import", "cut-run"),
            ):
                if owner in packages and feature in inventory.get(owner, ()):
                    shared[owner] = tuple(name for name in inventory[owner] if name != feature)
                    diagnostics.append([*_supported_feature_args((owner,), inventory), "-p", owner])
        diagnostics.insert(0, [*_supported_feature_args(packages, shared), *package_args])
    commands: list[list[str]] = []
    for check in checks:
        if check == "clippy":
            # One lint must not hide the lints of every crate that does not depend on it.
            for args in diagnostics:
                commands.append(
                    ["cargo", "clippy", "--locked", "--keep-going", "--all-targets", *args,
                     "--", "-D", "warnings"]
                )
        elif check == "build":
            commands.append(["cargo", "build", "--locked", *package_args])
        elif check == "test":
            # Test routes opt into Torii fixtures and optional binaries with unit tests,
            # including the offline adoption tools. A self
            # dev-dependency would also compile its owning mutation feature as a library.
            selected_test_features = [
                feature for package, feature in TEST_FEATURES if package in packages
            ]
            test_features = (["--features", ",".join(selected_test_features)]
                             if selected_test_features else [])
            commands.append(
                ["cargo", "test", "--locked", "--no-fail-fast", *test_features, *package_args]
            )
        elif check == "doc":
            for args in diagnostics:
                commands.append(["cargo", "doc", "--locked", "--no-deps", *args])
        else:
            raise ClassificationError(
                f"unknown check {check!r}; choose from {', '.join(CHECK_NAMES)}"
            )
    return commands


def isolated_test_matrix(
    *, root: Path = ROOT, manifest_path: Path = DEFAULT_MANIFEST
) -> dict[str, dict[str, list[dict[str, Any]]]]:
    """Group every workspace member for compilation, including network test owners."""

    result = _run(("cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"), cwd=root)
    packages = workspace_packages(json.loads(result.stdout), root=root)
    manifest = load_lane_manifest(manifest_path)
    validate_manifest(manifest, packages)
    # No test executable runs, so even the network suites need no daemon artifacts.
    standard, swap = _binary_free_jobs(manifest.lanes)
    return {"standard": {"include": standard}, "swap": {"include": swap}}


def run_isolated_tests(
    packages: Sequence[str], *, root: Path = ROOT, dry_run: bool = False
) -> None:
    """Compile each package's tests in a separate Cargo feature resolution."""

    failed = []
    for package in packages:
        if not re.fullmatch(r"[a-zA-Z0-9_][a-zA-Z0-9_-]*", package):
            raise ClassificationError(f"invalid Cargo package name: {package}")
        command = ["cargo", "test", "--locked", "--no-run", "--package", package]
        # These tools have no testable targets under their default features.
        if package in {"iroha_native_source_delivery", "kotlin-fixture-gen", "telemetry-schema-diff", "xtask"}:
            command.extend(["--features", f"{package}/dev-tools"])
        print("+", " ".join(command), flush=True)
        if not dry_run:
            try:
                _run(command, cwd=root, capture_output=False)
            except ClassificationError as error:
                print(error, file=sys.stderr)
                failed.append(package)
    if failed:
        raise ClassificationError(f"isolated test compilation failed: {', '.join(failed)}")


def _libtest_inventories(
    command: Sequence[str], filters: Sequence[str], root: Path, targets: int,
) -> list[set[str]]:
    """Require a complete listing per binary, including an explicit count for zero tests."""
    result = _run([*command, "--", "--list", *filters], cwd=root)
    inventories = []
    names: set[str] = set()
    for line in result.stdout.splitlines():
        if not line:
            continue
        summary = re.fullmatch(r"(\d+) tests?, 0 benchmarks?", line)
        if summary and len(names) == int(summary[1]):
            inventories.append(names)
            names = set()
            continue
        name = line.removesuffix(": test")
        if not name or name == line or name in names:
            raise ClassificationError("inconsistent libtest listing")
        names.add(name)
    if names or len(inventories) != targets:
        raise ClassificationError("missing or incomplete libtest listing")
    return inventories


def _libtest_list(command: Sequence[str], filters: Sequence[str], root: Path) -> set[str]:
    """Check the inventory of a single libtest target."""
    return _libtest_inventories(command, filters, root, 1)[0]


def _cargo_test_targets(command: list[str], root: Path) -> set[tuple[str, tuple[str, ...], str]]:
    """Identify each runnable Cargo target, including binaries and test-enabled examples."""
    print("+", " ".join(command), flush=True)
    # Cargo renders progress and diagnostics on stderr. Only stdout contains
    # artifact JSON, which can be large and should stay out of failure logs.
    result = _run(command, cwd=root, stream_stderr=True)
    try:
        events = [json.loads(line) for line in result.stdout.splitlines()]
        targets = {
            (event["package_id"], tuple(event["target"]["kind"]), event["target"]["name"])
            for event in events
            if event["reason"] == "compiler-artifact" and event.get("executable") and event["profile"]["test"]
        }
    except (ValueError, KeyError, TypeError) as error:
        raise ClassificationError("invalid Cargo test artifact evidence") from error
    return targets


def _node_test_commands(command: list[str], part: str, root: Path, dry_run: bool) -> list[list[str]]:
    """Partition all node harnesses together, preserving the complete Cargo feature graph."""
    first = part == NODE_SLICES[0]
    tests = [*command, "--tests"]
    compile_flags = ["--no-run", "--message-format=json-render-diagnostics"]
    docs = [[*command, "--doc"]] if first else []
    if dry_run:
        return [
            *([[*command, *compile_flags]] if first else []),
            [*tests, *compile_flags], [*tests, "--", "--list"],
            [*tests, "--", "--list", "--ignored"],
            [*tests, "--", "--list", "--exact", f"<node slice {part}>"],
            [*tests, "--", "--quiet", "--exact", f"<node slice {part}>"], *docs,
        ]

    # The first job also compiles Cargo's default examples. Refuse any
    # difference in runnable targets before separating out doctests.
    default = _cargo_test_targets([*command, *compile_flags], root) if first else None
    targets = _cargo_test_targets([*tests, *compile_flags], root)
    if not any(kind == ("lib",) and name == "iroha_core" for _, kind, name in targets):
        raise ClassificationError("missing iroha_core library test target")
    if default is not None and default != targets:
        raise ClassificationError(f"node default test inventory changed: {default ^ targets}")
    complete = _libtest_inventories(tests, [], root, len(targets))
    ignored = _libtest_inventories(tests, ["--ignored"], root, len(targets))
    if any(not skip <= cases for cases, skip in zip(complete, ignored)):
        raise ClassificationError("inconsistent node ignored tests")

    # A name shared across binaries must always land in the same job. Bound
    # argv (including pointer and terminator) well below Linux's exec limit.
    names = sorted(set().union(*complete))[NODE_SLICES.index(part)::len(NODE_SLICES)]
    batches: list[list[str]] = []
    size = 0
    for name in names:
        cost = len(name.encode()) + 9
        if not batches or size + cost > 768 * 1024:
            batches.append([])
            size = 0
        batches[-1].append(name)
        size += cost
    planned = []
    runnable = 0
    for batch in batches:
        filters = ["--exact", *batch]
        selected = _libtest_inventories(tests, filters, root, len(targets))
        expected = set(batch)
        if selected != [cases & expected for cases in complete]:
            raise ClassificationError(f"inconsistent node slice {part} selection")
        runnable += sum(len(cases - skip) for cases, skip in zip(selected, ignored))
        planned.append([*tests, "--", "--quiet", *filters])
    if not runnable:
        raise ClassificationError(f"empty node slice {part}")
    print(f"Node slice {part}: {runnable} runnable cases across {len(targets)} targets", flush=True)
    return [*planned, *docs]


def _deploy_test_command(command: list[str], part: str, root: Path, dry_run: bool) -> list[str]:
    """Check the actual libtest selection before running this part of the package."""
    filters = {
        "ordinary": ["--skip", DEPLOY_HISTORY],
        "history": [DEPLOY_HISTORY, "--skip", DEPLOY_DEEP],
        "deep": [DEPLOY_DEEP],
    }[part]
    if not dry_run:
        complete = _libtest_list([*command, "--lib"], [], root)
        ignored = _libtest_list([*command, "--lib"], ["--ignored"], root)
        history = {name for name in complete if DEPLOY_HISTORY in name}
        deep = {name for name in history if DEPLOY_DEEP in name}
        expected = {"ordinary": complete - history, "history": history - deep, "deep": deep}
        if DEPLOY_CAMPAIGN not in deep - ignored or not ignored <= complete:
            raise ClassificationError("missing or ignored Deploy deep history campaign")
        selected = _libtest_list([*command, "--lib"], filters, root)
        if selected != expected[part] or not selected - ignored:
            raise ClassificationError(f"empty or inconsistent Deploy {part} selection")
        print(f"Deploy {part}: {len(selected - ignored)} of {len(complete - ignored)} runnable library tests",
              flush=True)
    # Keep integration targets and doctests in the ordinary package run.
    targets = [] if part == "ordinary" else ["--lib"]
    output = ["--nocapture"] if part == "deep" else []
    return [*command, *targets, "--", *filters, *output]


def _integration_test_commands(
    command: list[str], part: str, root: Path, dry_run: bool
) -> list[list[str]]:
    """Split complete Cargo targets except for the serial NPoS campaigns."""
    if part in INTEGRATION_TARGETS:
        return [[*command, "--test", part]]
    if part == "ordinary":
        # Keep Cargo's default compilation (including examples) and verify
        # the actual runnable targets before applying any explicit selectors.
        manifest = tomllib.loads((root / "integration_tests/Cargo.toml").read_text())
        targets = {target["name"] for target in manifest["test"] if not target.get("required-features")}
        dedicated = {*INTEGRATION_TARGETS, NPOS_TARGET}
        if not dedicated < targets or manifest["package"].get("autotests", True):
            raise ClassificationError("missing or ambiguous integration test targets")
        compile_tests = [*command, "--no-run", "--message-format=json-render-diagnostics"]
        if not dry_run:
            built = {(kind, name) for _, kind, name in _cargo_test_targets(compile_tests, root)}
            inventory = {(("test",), name) for name in targets} | {(("lib",), "integration_tests")}
            if built != inventory:
                raise ClassificationError(f"integration default test inventory changed: {built ^ inventory}")
        remaining = [arg for name in sorted(targets - dedicated) for arg in ("--test", name)]
        return [
            *([compile_tests] if dry_run else []),
            [*command, "--lib", *remaining],
            [*command, "--doc"],
        ]

    # Exact exclusions prevent an unrelated test with a matching substring
    # from disappearing. Check libtest's actual selection in every job.
    target = [*command, "--test", NPOS_TARGET]
    campaigns = [case for cases in NPOS_CAMPAIGNS.values() for case in cases]
    filters = ["--exact"]
    if part == "npos":
        filters.extend(arg for name in campaigns for arg in ("--skip", name))
    else:
        filters.extend(NPOS_CAMPAIGNS[part])
    if not dry_run:
        complete = _libtest_list(target, [], root)
        ignored = _libtest_list(target, ["--ignored"], root)
        named = set(campaigns)
        if len(named) != len(campaigns) or not ignored <= complete or not named <= complete - ignored:
            raise ClassificationError("missing, repeated, or ignored integration campaign")
        expected = complete - named if part == "npos" else set(NPOS_CAMPAIGNS[part])
        selected = _libtest_list(target, filters, root)
        if selected != expected or not selected - ignored:
            raise ClassificationError(f"empty or inconsistent integration {part} selection")
    return [[*target, "--", *filters]]


def run_checks(
    packages: Sequence[str],
    checks: Sequence[str],
    *,
    root: Path = ROOT,
    dry_run: bool = False,
    workspace: bool = False,
    local: bool = False,
    deploy_slice: str | None = None,
    node_slice: str | None = None,
    integration_slice: str | None = None,
) -> None:
    """Execute locked checks, optionally reusing the local incremental build lane."""

    if deploy_slice:
        if (deploy_slice not in DEPLOY_SLICES or tuple(packages) != ("iroha_deploy",)
                or tuple(checks) != CHECK_NAMES or workspace or local):
            raise ClassificationError("Deploy slices require only iroha_deploy and all hosted checks")
        if deploy_slice != "ordinary":
            checks = ("test",)
    elif deploy_slice == "" and "iroha_deploy" in packages:
        raise ClassificationError("missing Deploy slice in hosted matrix")
    if node_slice:
        if (node_slice not in NODE_SLICES or "iroha_core" not in packages
                or not set(packages) <= set(load_lane_manifest().lanes["node"]) - {"iroha_deploy"}
                or tuple(checks) != CHECK_NAMES or workspace or local):
            raise ClassificationError("node slices require node packages including Core and all hosted checks")
        if node_slice != NODE_SLICES[0]:
            checks = ("test",)
    elif node_slice == "" and "iroha_core" in packages:
        raise ClassificationError("missing node slice in hosted matrix")
    if integration_slice:
        if (integration_slice not in INTEGRATION_SLICES or tuple(packages) != ("integration_tests",)
                or tuple(checks) != CHECK_NAMES or workspace or local):
            raise ClassificationError("integration slices require only integration_tests and all hosted checks")
        if integration_slice != "ordinary":
            checks = ("test",)
    elif integration_slice == "" and "integration_tests" in packages:
        raise ClassificationError("missing integration slice in hosted matrix")
    inventory = workspace_check_features(root)
    if workspace:
        packages = tuple(sorted(inventory))
    commands = commands_for_checks(
        packages, checks, features_by_package=inventory, workspace=workspace
    )
    if not commands:
        print("No affected Rust packages; Cargo validation is not required.")
        return
    for command in commands:
        if deploy_slice and command[1] == "test":
            command = _deploy_test_command(command, deploy_slice, root, dry_run)
        if local:
            command = [
                str(root / "scripts" / "cargo_fast.sh"),
                "--stable-local-metadata", "--incremental", "--", *command[1:],
            ]
        planned = [command]
        if node_slice and command[1] == "test":
            planned = _node_test_commands(command, node_slice, root, dry_run)
        if integration_slice and command[1] == "test":
            planned = _integration_test_commands(command, integration_slice, root, dry_run)
        failures = []
        for step in planned:
            print("+", _command_summary(step), flush=True)
            if not dry_run:
                try:
                    if node_slice and "--exact" in step:
                        _run(step, cwd=root, capture_output=False, node_console=True)
                    else:
                        _run(step, cwd=root, capture_output=False)
                except ClassificationError as error:
                    # Preserve --no-fail-fast across separate test and doctest commands.
                    failures.append(str(error))
        if failures:
            raise ClassificationError("\n".join(failures))


def _write_json(path: Path, rendered: str) -> None:
    """Write deterministic classifier JSON atomically."""

    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(
        mode="w",
        encoding="utf-8",
        dir=path.parent,
        prefix=f".{path.name}.",
        delete=False,
    ) as handle:
        print(rendered, file=handle)
        temporary = Path(handle.name)
    temporary.replace(path)


def _write_github_output(path: Path, document: dict[str, Any]) -> None:
    """Append compact values consumed by the PR workflow."""

    fields = (
        "has_rust", "full", "matrix", "package_count",
        "has_binary_free_rust", "has_standard_rust", "has_swap_rust", "has_privacy_rust",
        "privacy_compile_unit_budget", "has_binary_rust", "has_binaries",
        "binary_free_matrix", "standard_matrix", "swap_matrix", "binary_matrix",
    )
    with path.open("a", encoding="utf-8") as handle:
        for key in fields:
            value = len(document["impacted_packages"]) if key == "package_count" else document[key]
            handle.write(f"{key}={json.dumps(value, separators=(',', ':'))}\n")
        handle.write(f"privacy_packages={document['privacy_packages']}\n")
        handle.write(f"binaries={','.join(document['binaries'])}\n")
        for name, selected in document["consumers"].items():
            handle.write(f"run_{name}={str(selected).lower()}\n")


def build_binaries(
    binaries: Sequence[str], output_dir: Path, *, root: Path = ROOT
) -> None:
    """Build each selected feature group separately and stage only its exact artifacts."""

    selected = _binary_names(binaries, "binaries")
    if output_dir.exists():
        raise ClassificationError(f"binary staging directory already exists: {output_dir}")
    groups: dict[str, list[str]] = defaultdict(list)
    for name in selected:
        groups[BINARY_ARTIFACTS[name].target_group].append(name)
    target_root = root / "target" / "ci-binaries"
    for group, names in sorted(groups.items()):
        command = [
            "cargo", "build", "--locked", "--release", "--target-dir", str(target_root / group)
        ]
        for name in names:
            artifact = BINARY_ARTIFACTS[name]
            command.extend(("-p", artifact.package, "--bin", artifact.binary))
            if artifact.features:
                command.extend(("--features", ",".join(
                    f"{artifact.package}/{feature}" for feature in artifact.features
                )))
        _run(command, cwd=root, capture_output=False)
    output_dir.mkdir(parents=True, exist_ok=False)
    for name in selected:
        artifact = BINARY_ARTIFACTS[name]
        shutil.copy2(
            target_root / artifact.target_group / "release" / artifact.binary,
            output_dir / name,
        )


def _parse_packages(raw: str) -> tuple[str, ...]:
    """Require at least one package in an explicit comma-separated selection."""

    packages = tuple(sorted({package.strip() for package in raw.split(",") if package.strip()}))
    if not packages:
        raise ClassificationError("packages must select at least one Cargo package")
    return packages


def _parse_checks(raw: str) -> tuple[str, ...]:
    """Parse and validate a comma-separated check list."""

    checks = tuple(check.strip() for check in raw.split(",") if check.strip())
    invalid = sorted(set(checks) - set(CHECK_NAMES))
    if invalid or not checks:
        raise ClassificationError(
            f"checks must be a non-empty subset of {', '.join(CHECK_NAMES)}"
        )
    return checks


def _classification_from_args(args: argparse.Namespace) -> Classification:
    """Load inputs and produce one classification for CLI commands."""

    metadata = load_cargo_metadata(
        root=ROOT,
        metadata_path=Path(args.metadata) if args.metadata else None,
    )
    manifest = load_lane_manifest(Path(args.manifest))
    comparison_revision = "HEAD"
    if args.all:
        changed_paths = ("Cargo.toml",)
    elif args.paths:
        changed_paths = tuple(args.paths)
    elif args.paths_file:
        if args.paths_file == "-":
            changed_paths = tuple(line.rstrip("\n") for line in sys.stdin if line.strip())
        else:
            changed_paths = tuple(
                Path(args.paths_file).read_text(encoding="utf-8").splitlines()
            )
    else:
        base = args.base if args.base is not None else default_base()
        changed_paths = git_changed_paths(base)
        if base is not None:
            comparison_revision = _run(("git", "merge-base", base, "HEAD")).stdout.strip()
        if base is None:
            # A new repository without a comparison commit cannot prove that an
            # empty working tree is unaffected.
            changed_paths = (*changed_paths, "Cargo.toml")
    return classify_paths(
        changed_paths,
        metadata=metadata,
        manifest=manifest,
        root=ROOT,
        base_revision=comparison_revision,
    )


def _add_classification_arguments(parser: argparse.ArgumentParser) -> None:
    """Add common classifier input switches to an argparse parser."""

    parser.add_argument(
        "--manifest",
        default=str(DEFAULT_MANIFEST),
        help="lane manifest (default: ci/rust_lanes.toml)",
    )
    parser.add_argument(
        "--metadata",
        help="read Cargo metadata JSON from this file instead of invoking Cargo",
    )
    source = parser.add_mutually_exclusive_group()
    source.add_argument("--all", action="store_true", help="select every Rust lane")
    source.add_argument("--base", help="classify changes since this Git merge base")
    source.add_argument(
        "--paths", nargs="+", help="classify these repository-relative paths"
    )
    source.add_argument(
        "--paths-file", help="classify newline-delimited paths from a file or '-'"
    )


def build_parser() -> argparse.ArgumentParser:
    """Build the command-line interface."""

    parser = argparse.ArgumentParser(description=__doc__)
    subparsers = parser.add_subparsers(dest="command", required=True)

    validate = subparsers.add_parser(
        "validate", help="verify exhaustive lane ownership against Cargo metadata"
    )
    validate.add_argument("--manifest", default=str(DEFAULT_MANIFEST))
    validate.add_argument("--metadata")

    classify = subparsers.add_parser(
        "classify", help="classify changed paths and print affected lanes"
    )
    _add_classification_arguments(classify)
    classify.add_argument("--json-out", help="also write the complete JSON result")
    classify.add_argument(
        "--github-output", help="append matrix outputs to this GitHub output file"
    )

    run = subparsers.add_parser(
        "run", help="run locked Cargo checks for a classifier package list"
    )
    selection = run.add_mutually_exclusive_group(required=True)
    selection.add_argument(
        "--packages", help="comma-separated Cargo package names"
    )
    selection.add_argument(
        "--workspace", action="store_true", help="check every workspace feature owner"
    )
    run.add_argument(
        "--checks",
        default="clippy,build,test",
        help=f"comma-separated checks ({', '.join(CHECK_NAMES)})",
    )
    run.add_argument(
        "--dry-run", action="store_true", help="print commands without executing them"
    )
    run.add_argument(
        "--local", action="store_true",
        help="use cargo_fast with stable development metadata and incremental reuse",
    )
    run.add_argument(
        "--deploy-slice", choices=("", *DEPLOY_SLICES),
        help="hosted Deploy test partition, empty for other swap lanes",
    )
    run.add_argument(
        "--node-slice", choices=("", *NODE_SLICES),
        help="hosted node test partition, empty for other swap lanes",
    )
    run.add_argument(
        "--integration-slice", choices=("", *INTEGRATION_SLICES),
        help="hosted integration test partition, empty for other network lanes",
    )
    isolated = subparsers.add_parser(
        "isolated-tests", help="compile test targets one workspace package at a time"
    )
    mode = isolated.add_mutually_exclusive_group(required=True)
    mode.add_argument("--matrix", action="store_true", help="print GitHub job matrices")
    mode.add_argument("--packages", help="comma-separated Cargo package names")
    isolated.add_argument("--dry-run", action="store_true", help="only print Cargo commands")

    binaries = subparsers.add_parser(
        "build-binaries", help="build selected binaries with their declared feature isolation"
    )
    binaries.add_argument(
        "--binaries", required=True, help="comma-separated binary artifact names"
    )
    binaries.add_argument(
        "--output-dir", required=True, type=Path, help="new artifact staging directory"
    )
    return parser


def main(argv: Sequence[str] | None = None) -> int:
    """Run the CLI and return a process exit status."""

    args = build_parser().parse_args(argv)
    try:
        if args.command == "validate":
            metadata = load_cargo_metadata(
                metadata_path=Path(args.metadata) if args.metadata else None
            )
            packages = workspace_packages(metadata)
            manifest = load_lane_manifest(Path(args.manifest))
            validate_manifest(manifest, packages)
            print(
                f"Rust lane manifest covers {len(packages)} packages "
                f"across {len(manifest.lanes)} lanes."
            )
        elif args.command == "classify":
            document = _classification_from_args(args).as_dict()
            rendered = json.dumps(document, indent=2, sort_keys=True)
            print(rendered)
            if args.json_out:
                _write_json(Path(args.json_out), rendered)
            if args.github_output:
                _write_github_output(Path(args.github_output), document)
        elif args.command == "run":
            run_checks(
                () if args.workspace else _parse_packages(args.packages),
                _parse_checks(args.checks),
                dry_run=args.dry_run,
                workspace=args.workspace,
                local=args.local,
                **({} if args.deploy_slice is None else {"deploy_slice": args.deploy_slice}),
                **({} if args.node_slice is None else {"node_slice": args.node_slice}),
                **({} if args.integration_slice is None else {"integration_slice": args.integration_slice}),
            )
        elif args.command == "isolated-tests":
            if args.matrix:
                for name, matrix in isolated_test_matrix().items():
                    print(f"{name}={json.dumps(matrix, separators=(',', ':'))}")
            else:
                run_isolated_tests(_parse_packages(args.packages), dry_run=args.dry_run)
        elif args.command == "build-binaries":
            build_binaries(_parse_packages(args.binaries), args.output_dir)
        else:
            raise ClassificationError(f"unsupported command: {args.command}")
    except (ClassificationError, OSError) as error:
        print(f"error: {error}", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
