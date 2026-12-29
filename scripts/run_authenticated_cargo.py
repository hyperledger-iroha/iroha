#!/usr/bin/env python3
"""Run one Cargo-bearing CI command or one fixed suite in an authenticated snapshot.

The checked qualification file contains review metadata, never the external
lock path itself.  The operator supplies that immutable path at runtime.  A
pending qualification fails before tool resolution, snapshot creation, or any
child process execution.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import stat
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Sequence

import authenticated_cargo_target as cargo_target
import authenticated_four_validator_suite as four_validator
import profile_cargo_build as profile


SCHEMA_VERSION = 1
QUALIFICATION_STATUS = "qualified"
REQUIRED_RUST_RELEASE = "1.93.1"
MAX_QUALIFICATION_BYTES = 64 * 1024
MAX_LOCK_BYTES = 16 * 1024 * 1024
MAX_CACHE_BUNDLE_BYTES = 8 * 1024 * 1024 * 1024
MAX_CACHE_TREE_BYTES = 64 * 1024 * 1024 * 1024
MAX_CACHE_TREE_RECORDS = 250_000
PRIVATE_STATE_DIRECTORY = ".iroha-authenticated-cargo-state"
SCRIPT_ROOT = Path(__file__).resolve().parents[1]
ENV_NAME = re.compile(r"[A-Z][A-Z0-9_]*\Z")
FORBIDDEN_PASSTHROUGH = frozenset(
    {
        "CARGO",
        "CARGO_HOME",
        "CARGO_NET_OFFLINE",
        "CARGO_TARGET_DIR",
        "HOME",
        "IROHA_GIT_COMMIT_HASH",
        "RUSTC",
        "RUSTFLAGS",
        "RUSTUP_AUTO_INSTALL",
        "RUSTUP_HOME",
        "TEMP",
        "TMP",
        "TMPDIR",
        "VERGEN_GIT_SHA",
    }
)
LOCK_REQUIRED_SUBCOMMANDS = frozenset(
    {
        "build",
        "check",
        "clippy",
        "doc",
        "llvm-cov",
        "metadata",
        "run",
        "test",
    }
)
SUPPORTED_CARGO_SUBCOMMANDS = LOCK_REQUIRED_SUBCOMMANDS | frozenset(
    {"fmt"}
)
PROFILE_COMMANDS = {
    "iroha_data_model_lib": (
        "cargo",
        "build",
        "--locked",
        "-p",
        "iroha_data_model",
        "--lib",
    ),
    "irohad_iroha3d": (
        "cargo",
        "build",
        "--locked",
        "-p",
        "irohad",
        "--bin",
        "iroha3d",
    ),
    "iroha_cli_iroha": (
        "cargo",
        "build",
        "--locked",
        "-p",
        "iroha_cli",
        "--bin",
        "iroha",
    ),
    "workspace_release": (
        "cargo",
        "build",
        "--locked",
        "--workspace",
        "--release",
    ),
}


def _rust_ci_module() -> Any:
    """Load the optional lane expander only for an explicit ``rust-ci`` command.

    Ordinary Cargo lanes must remain importable on the stock Python 3.9
    installations used by hosted macOS runners.  ``rust_ci`` needs the
    third-party ``tomli`` backport there, while direct Cargo commands do not.
    """

    import rust_ci

    return rust_ci


SUPPLEMENTAL_CARGO_TOOLS = {
    "fmt": ("cargo-fmt", "rustfmt"),
    "clippy": ("cargo-clippy", "clippy-driver"),
    "llvm-cov": ("cargo-llvm-cov",),
}
DOC_BEARING_SUBCOMMANDS = frozenset({"doc"})


@dataclass(frozen=True)
class Qualification:
    """Reviewed lock and manifest identity required by the corridor."""

    artifact_id: str
    cargo_cache_bundle_bytes: int
    cargo_cache_bundle_sha256: str
    cargo_cache_tree: profile.TreeFingerprint
    cargo_lock_bytes: int
    cargo_lock_sha256: str
    manifest_tree_sha256: str
    reviewed_by: str
    rust_release: str
    file: profile.AuthenticatedFile | None = None


def _sha256(value: Any, field: str) -> str:
    if not isinstance(value, str) or re.fullmatch(r"[0-9a-f]{64}", value) is None:
        raise ValueError(f"{field} must be a lowercase 64-character SHA-256")
    return value


def _qualification_object(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
    """Build one qualification object while rejecting duplicate field names."""

    value: dict[str, Any] = {}
    for key, item in pairs:
        if key in value:
            raise ValueError(
                f"qualification contains duplicate JSON object key: {key!r}"
            )
        value[key] = item
    return value


def _reject_qualification_constant(value: str) -> None:
    """Reject the non-finite numeric extensions accepted by ``json.loads``."""

    raise ValueError(f"qualification contains non-finite JSON number: {value}")


def load_qualification(path: Path) -> Qualification:
    """Read one qualification through an fd and bind its complete identity."""

    argument = path.absolute()
    resolved = argument.resolve(strict=True)
    if resolved != argument:
        raise ValueError("--qualification must be a canonical path")
    flags = os.O_RDONLY | getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
    descriptor = os.open(resolved, flags)
    try:
        before = os.fstat(descriptor)
        if (
            not stat.S_ISREG(before.st_mode)
            or before.st_nlink != 1
            or before.st_size <= 0
            or before.st_size > MAX_QUALIFICATION_BYTES
        ):
            raise ValueError("--qualification must be a bounded singly linked regular file")
        chunks: list[bytes] = []
        observed = 0
        while True:
            chunk = os.read(
                descriptor,
                min(1024 * 1024, MAX_QUALIFICATION_BYTES + 1 - observed),
            )
            if not chunk:
                break
            observed += len(chunk)
            if observed > MAX_QUALIFICATION_BYTES:
                raise ValueError("--qualification exceeds its byte limit")
            chunks.append(chunk)
        after = os.fstat(descriptor)
    finally:
        os.close(descriptor)
    identity = tuple(
        getattr(before, field) for field in profile._STABLE_STAT_FIELDS
    )
    if identity != tuple(
        getattr(after, field) for field in profile._STABLE_STAT_FIELDS
    ):
        raise ValueError("--qualification changed while it was read")
    path_metadata = os.stat(resolved, follow_symlinks=False)
    if identity != tuple(
        getattr(path_metadata, field) for field in profile._STABLE_STAT_FIELDS
    ):
        raise ValueError("--qualification changed identity while it was read")
    payload = b"".join(chunks)
    if len(payload) != before.st_size:
        raise ValueError("--qualification changed length while it was read")
    try:
        raw = json.loads(
            payload.decode("utf-8", errors="strict"),
            object_pairs_hook=_qualification_object,
            parse_constant=_reject_qualification_constant,
        )
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise ValueError(f"cannot read qualification: {error}") from error
    expected_keys = {
        "cargo_cache",
        "cargo_lock",
        "manifest_tree_sha256",
        "qualification",
        "required_rust_release",
        "review",
        "schema_version",
    }
    if not isinstance(raw, dict) or set(raw) != expected_keys:
        raise ValueError("qualification must contain exactly the reviewed schema fields")
    if raw.get("schema_version") != SCHEMA_VERSION:
        raise ValueError(f"qualification schema_version must be {SCHEMA_VERSION}")
    if raw.get("qualification") != QUALIFICATION_STATUS:
        raise ValueError(
            "reviewed external Cargo.lock metadata is unavailable; "
            "qualification must be 'qualified'"
        )
    if raw.get("required_rust_release") != REQUIRED_RUST_RELEASE:
        raise ValueError(f"qualification must require Rust {REQUIRED_RUST_RELEASE}")
    lock = raw.get("cargo_lock")
    cache = raw.get("cargo_cache")
    review = raw.get("review")
    if not isinstance(lock, dict) or not isinstance(cache, dict) or not isinstance(review, dict):
        raise ValueError("qualification cargo_cache, cargo_lock, and review must be objects")
    if set(lock) != {"bytes", "sha256"} or set(review) != {
        "artifact_id",
        "reviewed_by",
    }:
        raise ValueError("qualification lock or review fields are ambiguous")
    if (
        set(cache) != {"bundle", "tree"}
        or not isinstance(cache.get("bundle"), dict)
        or set(cache["bundle"]) != {"bytes", "sha256"}
        or not isinstance(cache.get("tree"), dict)
        or set(cache["tree"]) != {"bytes", "files", "records", "sha256"}
    ):
        raise ValueError("qualification cargo_cache fields are ambiguous")
    lock_bytes = lock.get("bytes")
    if (
        not isinstance(lock_bytes, int)
        or isinstance(lock_bytes, bool)
        or lock_bytes <= 0
        or lock_bytes > MAX_LOCK_BYTES
    ):
        raise ValueError("qualification cargo_lock.bytes must be positive")
    artifact_id = review.get("artifact_id")
    reviewed_by = review.get("reviewed_by")
    if not isinstance(artifact_id, str) or re.fullmatch(r"[1-9][0-9]{0,19}", artifact_id) is None:
        raise ValueError("qualification review.artifact_id must be a positive decimal ID")
    if (
        not isinstance(reviewed_by, str)
        or not reviewed_by
        or reviewed_by != reviewed_by.strip()
        or len(reviewed_by) > 256
        or any(ord(character) < 0x21 or ord(character) > 0x7E for character in reviewed_by)
    ):
        raise ValueError("qualification review.reviewed_by must be printable ASCII")
    bundle_bytes = cache["bundle"].get("bytes")
    if (
        not isinstance(bundle_bytes, int)
        or isinstance(bundle_bytes, bool)
        or bundle_bytes <= 0
        or bundle_bytes > MAX_CACHE_BUNDLE_BYTES
    ):
        raise ValueError("qualification cargo_cache.bundle.bytes must be positive")
    tree_values: dict[str, int] = {}
    for field in ("bytes", "files", "records"):
        value = cache["tree"].get(field)
        if not isinstance(value, int) or isinstance(value, bool) or value <= 0:
            raise ValueError(f"qualification cargo_cache.tree.{field} must be positive")
        tree_values[field] = value
    if tree_values["bytes"] > MAX_CACHE_TREE_BYTES:
        raise ValueError("qualification cargo_cache.tree.bytes exceeds its limit")
    if tree_values["records"] > MAX_CACHE_TREE_RECORDS:
        raise ValueError("qualification cargo_cache.tree.records exceeds its limit")
    if tree_values["records"] < tree_values["files"] + 2:
        raise ValueError("qualification cargo_cache.tree.records is inconsistent")
    return Qualification(
        artifact_id=artifact_id,
        cargo_cache_bundle_bytes=bundle_bytes,
        cargo_cache_bundle_sha256=_sha256(
            cache["bundle"].get("sha256"), "cargo_cache.bundle.sha256"
        ),
        cargo_cache_tree=profile.TreeFingerprint(
            _sha256(cache["tree"].get("sha256"), "cargo_cache.tree.sha256"),
            tree_values["records"],
            tree_values["files"],
            tree_values["bytes"],
        ),
        cargo_lock_bytes=lock_bytes,
        cargo_lock_sha256=_sha256(lock.get("sha256"), "cargo_lock.sha256"),
        manifest_tree_sha256=_sha256(
            raw.get("manifest_tree_sha256"), "manifest_tree_sha256"
        ),
        reviewed_by=reviewed_by,
        rust_release=REQUIRED_RUST_RELEASE,
        file=profile.AuthenticatedFile(
            path=resolved,
            payload=payload,
            sha256=hashlib.sha256(payload).hexdigest(),
            size=len(payload),
            identity=identity,
        ),
    )


def assert_qualification_unchanged(qualification: Qualification) -> None:
    """Reauthenticate the qualification bytes and complete file identity."""

    if qualification.file is None:
        raise ValueError("qualification file identity is unavailable")
    observed = load_qualification(qualification.file.path)
    if observed != qualification:
        raise ValueError("--qualification changed during corridor execution")


def qualification_evidence(qualification: Qualification) -> dict[str, Any]:
    """Return the stable qualification provenance carried into evidence."""

    if qualification.file is None:
        raise ValueError("qualification file identity is unavailable")
    return {
        "artifact_id": qualification.artifact_id,
        "bytes": qualification.file.size,
        "cargo_cache_bundle_bytes": qualification.cargo_cache_bundle_bytes,
        "cargo_cache_bundle_sha256": qualification.cargo_cache_bundle_sha256,
        "cargo_cache_tree": profile.tree_fingerprint_json(
            qualification.cargo_cache_tree
        ),
        "cargo_lock_bytes": qualification.cargo_lock_bytes,
        "cargo_lock_sha256": qualification.cargo_lock_sha256,
        "manifest_tree_sha256": qualification.manifest_tree_sha256,
        "reviewed_by": qualification.reviewed_by,
        "rust_release": qualification.rust_release,
        "sha256": qualification.file.sha256,
    }


def parse_args(argv: Sequence[str] | None = None) -> argparse.Namespace:
    """Parse and validate corridor arguments without executing a child."""

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--root",
        type=Path,
        default=SCRIPT_ROOT,
        help="Git worktree to snapshot.",
    )
    parser.add_argument(
        "--control-root",
        type=Path,
        help=(
            "Audited driver checkout that tracks --qualification. Profile mode "
            "only; defaults to --root."
        ),
    )
    parser.add_argument(
        "--control-commit",
        help=(
            "Exact commit for --control-root. Profile mode only; defaults to "
            "--source-commit."
        ),
    )
    parser.add_argument(
        "--qualification",
        type=Path,
        default=Path("ci/authenticated_cargo_lock.json"),
        help="Checked operator-review metadata.",
    )
    parser.add_argument(
        "--cargo-lock",
        type=Path,
        required=True,
        help="Canonical external operator-published Cargo.lock.",
    )
    parser.add_argument(
        "--source-commit",
        required=True,
        help="Expected exact 40-character Git commit.",
    )
    parser.add_argument(
        "--target-dir",
        type=Path,
        required=True,
        help="External writable Cargo target directory.",
    )
    parser.add_argument(
        "--target-session",
        help="Stable lowercase SHA-256 identity of this job/run/attempt.",
    )
    parser.add_argument(
        "--evidence",
        type=Path,
        required=True,
        help="External JSON evidence path.",
    )
    parser.add_argument(
        "--pass-env",
        action="append",
        default=[],
        help="Explicit non-corridor environment variable passed to the child.",
    )
    parser.add_argument(
        "--profile-label",
        choices=tuple(PROFILE_COMMANDS),
        help=(
            "Emit one cold schema-v3 compile-unit profile for the named, exact "
            "build lane instead of ordinary corridor evidence."
        ),
    )
    parser.add_argument(
        "--suite",
        choices=(four_validator.SUITE_NAME,),
        help=(
            "Execute the fixed authenticated four-validator release suite. "
            "This mode accepts no command tail or caller environment."
        ),
    )
    parser.add_argument(
        "command",
        nargs=argparse.REMAINDER,
        help="Cargo-bearing command after --.",
    )
    args = parser.parse_args(argv)
    if args.command and args.command[0] == "--":
        args.command = args.command[1:]
    if args.suite is None and not args.command:
        parser.error("a Cargo-bearing command is required after --")
    if args.suite is not None and args.command:
        parser.error("--suite does not accept a command tail")
    if re.fullmatch(r"[0-9a-f]{40}", args.source_commit) is None:
        parser.error("--source-commit must be a lowercase 40-character commit")
    if (args.control_root is None) != (args.control_commit is None):
        parser.error("--control-root and --control-commit must be supplied together")
    if args.control_commit is not None and re.fullmatch(
        r"[0-9a-f]{40}", args.control_commit
    ) is None:
        parser.error("--control-commit must be a lowercase 40-character commit")
    if args.profile_label is not None and args.suite is not None:
        parser.error("--profile-label and --suite are mutually exclusive")
    if args.suite is not None:
        if args.control_root is not None:
            parser.error("--suite does not accept --control-root/--control-commit")
        if args.pass_env:
            parser.error("--suite does not accept --pass-env")
        try:
            cargo_target.validate_target_session(args.target_session)
        except ValueError as error:
            parser.error(str(error))
    elif args.profile_label is None:
        if args.control_root is not None:
            parser.error(
                "--control-root/--control-commit require --profile-label"
            )
        try:
            cargo_target.validate_target_session(args.target_session)
        except ValueError as error:
            parser.error(str(error))
    duplicate = sorted(
        name for name in set(args.pass_env) if args.pass_env.count(name) > 1
    )
    if duplicate:
        parser.error(f"--pass-env names must be unique: {', '.join(duplicate)}")
    for name in args.pass_env:
        if ENV_NAME.fullmatch(name) is None or name in FORBIDDEN_PASSTHROUGH:
            parser.error(f"--pass-env is invalid or corridor-owned: {name}")
    return args


def profile_arguments(
    args: argparse.Namespace, qualification: Qualification
) -> list[str]:
    """Build the sealed profiler invocation for one canonical compile lane."""

    label = args.profile_label
    if label is None:
        raise ValueError("compile-unit profiling requires --profile-label")
    expected = PROFILE_COMMANDS[label]
    if tuple(args.command) != expected:
        raise ValueError(
            f"profile lane {label} requires exactly: {' '.join(expected)}"
        )
    if args.pass_env:
        raise ValueError("compile-unit profiles do not accept --pass-env")

    cargo_home_argument = os.environ.get("IROHA_CI_CARGO_HOME")
    if not cargo_home_argument:
        raise ValueError(
            "IROHA_CI_CARGO_HOME must name the prepared authenticated Cargo cache"
        )
    cargo_home = Path(cargo_home_argument)
    rustup_home = Path(os.environ.get("RUSTUP_HOME", Path.home() / ".rustup"))
    if qualification.file is None:
        raise ValueError("qualification file identity is unavailable")
    control_root = args.control_root or args.root
    control_commit = args.control_commit or args.source_commit
    if control_root.absolute() != SCRIPT_ROOT:
        raise ValueError(
            "profile --control-root must be the checkout containing this audited runner"
        )
    arguments = [
        "--root",
        str(args.root),
        "--control-root",
        str(control_root),
        "--control-commit",
        control_commit,
        "--target-dir",
        str(args.target_dir),
        "--out",
        str(args.evidence),
        "--cargo-home",
        str(cargo_home),
        "--cargo-cache-bundle-sha256",
        qualification.cargo_cache_bundle_sha256,
        "--cargo-cache-bundle-bytes",
        str(qualification.cargo_cache_bundle_bytes),
        "--cargo-cache-tree-sha256",
        qualification.cargo_cache_tree.sha256,
        "--cargo-cache-tree-bytes",
        str(qualification.cargo_cache_tree.bytes),
        "--cargo-cache-tree-files",
        str(qualification.cargo_cache_tree.files),
        "--cargo-cache-tree-records",
        str(qualification.cargo_cache_tree.records),
        "--rustup-home",
        str(rustup_home),
        "--qualification",
        str(qualification.file.path),
        "--qualification-sha256",
        qualification.file.sha256,
        "--qualification-bytes",
        str(qualification.file.size),
        "--qualification-artifact-id",
        qualification.artifact_id,
        "--qualification-reviewed-by",
        qualification.reviewed_by,
        "--cargo-lock",
        str(args.cargo_lock),
        "--cargo-lock-sha256",
        qualification.cargo_lock_sha256,
        "--cargo-lock-bytes",
        str(qualification.cargo_lock_bytes),
        "--source-commit",
        args.source_commit,
        "--manifest-tree-sha256",
        qualification.manifest_tree_sha256,
        "--rust-release",
        qualification.rust_release,
        "--jobs",
        "1",
        "--label",
        label,
    ]
    return [*arguments, "--", *args.command[1:]]


def _canonical_external_directory(path: Path, *, label: str, root: Path) -> Path:
    absolute = path.absolute()
    resolved = absolute.resolve(strict=True)
    if resolved != absolute or not resolved.is_dir() or resolved.is_symlink():
        raise ValueError(f"{label} must be a canonical directory")
    if profile.paths_overlap(resolved, root) or resolved == Path(resolved.anchor):
        raise ValueError(f"{label} must be external to the source and non-root")
    return resolved


def _evidence_identity(metadata: os.stat_result) -> tuple[int, ...]:
    return tuple(
        getattr(metadata, field)
        for field in ("st_dev", "st_ino", "st_mode", "st_uid", "st_gid", "st_nlink")
    )


def _reserve_evidence(
    path: Path, *, root: Path, target_dir: Path
) -> tuple[int, Path, tuple[int, ...]]:
    absolute = path.absolute()
    parent = absolute.parent.resolve(strict=True)
    if absolute != parent / absolute.name or absolute.name in ("", ".", ".."):
        raise ValueError("--evidence must be a normalized file path")
    if profile.paths_overlap(absolute, root) or profile.paths_overlap(
        absolute, target_dir
    ):
        raise ValueError("--evidence must be outside source and --target-dir")
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_CLOEXEC", 0)
    flags |= getattr(os, "O_NOFOLLOW", 0)
    descriptor = os.open(absolute, flags, 0o600)
    metadata = os.fstat(descriptor)
    if not stat.S_ISREG(metadata.st_mode) or metadata.st_nlink != 1:
        os.close(descriptor)
        raise ValueError("reserved evidence must be a singly linked regular file")
    return descriptor, absolute, _evidence_identity(metadata)


def _private_state_path(evidence_path: Path) -> Path:
    """Return the stable job-private state path used by every ordinary lane."""

    return evidence_path.parent / PRIVATE_STATE_DIRECTORY


def _cargo_subcommand(command: Sequence[str]) -> tuple[int, str]:
    cargo_positions = [index for index, value in enumerate(command) if value == "cargo"]
    if len(cargo_positions) != 1:
        raise ValueError("command must contain exactly one literal cargo executable")
    cargo_index = cargo_positions[0]
    if cargo_index not in (0, 2) or (
        cargo_index == 2 and command[:2] != ["mold", "--run"]
    ):
        raise ValueError("Cargo may be direct or exactly `mold --run cargo ...`")
    index = cargo_index + 1
    while index < len(command) and command[index].startswith("+"):
        raise ValueError("toolchain override syntax is forbidden inside the corridor")
    if index >= len(command):
        raise ValueError("Cargo subcommand is missing")
    subcommand = command[index]
    if subcommand not in SUPPORTED_CARGO_SUBCOMMANDS:
        raise ValueError(f"unsupported Cargo subcommand: {subcommand}")
    return cargo_index, subcommand


def validate_command(command: Sequence[str]) -> tuple[int, str]:
    """Require a finite Cargo command whose lock/offline policy is explicit."""

    if any(not value or "\0" in value for value in command):
        raise ValueError("command arguments must be non-empty and NUL-free")
    if command[0] == "rust-ci":
        if len(command) != 5 or command[1] != "--packages" or command[3] != "--checks":
            raise ValueError(
                "rust-ci command must be `rust-ci --packages LIST --checks LIST`"
            )
        rust_ci = _rust_ci_module()
        packages = rust_ci._parse_packages(command[2])
        checks = rust_ci._parse_checks(command[4])
        if not packages:
            raise ValueError("rust-ci package list must not be empty")
        rust_ci.commands_for_checks(packages, checks)
        return -1, "rust-ci"
    cargo_index, subcommand = _cargo_subcommand(command)
    cargo_args = list(command[cargo_index + 2 :])
    prefix = cargo_args[: cargo_args.index("--")] if "--" in cargo_args else cargo_args
    forbidden = (
        "--manifest-path",
        "--target-dir",
        "--config",
        "--frozen",
        "--offline",
    )
    if any(
        value == option or value.startswith(f"{option}=")
        for value in prefix
        for option in forbidden
    ):
        raise ValueError("runner owns manifest, target, configuration, and offline flags")
    if subcommand in LOCK_REQUIRED_SUBCOMMANDS and prefix.count("--locked") != 1:
        raise ValueError(f"cargo {subcommand} requires exactly one --locked flag")
    if subcommand not in LOCK_REQUIRED_SUBCOMMANDS and "--locked" in prefix:
        raise ValueError(f"cargo {subcommand} does not accept --locked")
    return cargo_index, subcommand


def required_supplemental_tools(
    cargo_commands: Sequence[Sequence[str]],
) -> tuple[str, ...]:
    """Return every Cargo plugin/driver or wrapper used by the command set."""

    names: set[str] = set()
    for command in cargo_commands:
        cargo_index, subcommand = _cargo_subcommand(command)
        names.update(SUPPLEMENTAL_CARGO_TOOLS.get(subcommand, ()))
        cargo_args = command[cargo_index + 2 :]
        if subcommand == "llvm-cov" and "nextest" in cargo_args:
            names.add("cargo-nextest")
        if subcommand in DOC_BEARING_SUBCOMMANDS or (
            subcommand == "llvm-cov" and "--doc" in cargo_args
        ):
            names.add("rustdoc")
        if cargo_index == 2:
            names.add("mold")
    return tuple(sorted(names))


def snapshot_lock_identity(snapshot: Path, qualification: Qualification) -> tuple[Any, ...]:
    """Authenticate the installed snapshot lock and return its full identity."""

    lock = snapshot / "Cargo.lock"
    metadata = lock.lstat()
    if not stat.S_ISREG(metadata.st_mode) or metadata.st_nlink != 1:
        raise ValueError("snapshot Cargo.lock is not a singly linked regular file")
    payload = profile._read_regular_stable(lock, metadata)
    if len(payload) != qualification.cargo_lock_bytes:
        raise ValueError("snapshot Cargo.lock byte length changed")
    if profile.sha256_bytes(payload) != qualification.cargo_lock_sha256:
        raise ValueError("snapshot Cargo.lock SHA-256 changed")
    return tuple(getattr(metadata, field) for field in profile._STABLE_STAT_FIELDS)


def assert_snapshot_lock_unchanged(
    snapshot: Path,
    qualification: Qualification,
    opening_identity: tuple[Any, ...],
) -> None:
    if snapshot_lock_identity(snapshot, qualification) != opening_identity:
        raise ValueError("snapshot Cargo.lock identity changed during child execution")


def _source_checkpoint(
    *,
    root: Path,
    source_paths: Sequence[str],
    source_identity: tuple[int, int],
    expected_source: profile.SourceFingerprint,
    expected_commit: str,
    qualification: Qualification,
    gitlinks: dict[str, str],
    git_environment: dict[str, str],
    git: str,
    safe_cwd: Path,
) -> None:
    observed_paths = profile.require_clean_source_at_commit(
        root,
        git_environment,
        git,
        safe_cwd,
        expected_commit,
    )
    if list(source_paths) != observed_paths:
        raise ValueError("caller source inventory changed during corridor execution")
    observed = profile.source_fingerprint(
        root,
        source_paths,
        expected_identity=source_identity,
        reject_hardlinks=True,
        gitlinks=gitlinks,
    )
    if observed != expected_source:
        raise ValueError("caller source changed during corridor execution")
    manifests = profile.cargo_manifest_tree_fingerprint(
        root,
        source_paths,
        expected_identity=source_identity,
    )
    if manifests.sha256 != qualification.manifest_tree_sha256:
        raise ValueError("caller Cargo manifest tree changed during corridor execution")


def _snapshot_checkpoint(
    snapshot: Path,
    expected: profile.TreeFingerprint,
) -> None:
    if profile.bounded_tree_fingerprint(snapshot, reject_hardlinks=True) != expected:
        raise ValueError("disposable source snapshot changed during child execution")


def _child_environment(
    *,
    snapshot: Path,
    target_dir: Path,
    cargo: Path,
    cargo_home: Path,
    rustup_home: Path,
    rustc: Path,
    state: Path,
    pass_env: Sequence[str],
    source_commit: str,
) -> dict[str, str]:
    environment = {
        key: os.environ[key]
        for key in ("PATH", "SYSTEMROOT")
        if key in os.environ and os.environ[key]
    }
    environment.setdefault("PATH", os.defpath)
    environment.update(
        {
            "CARGO": str(cargo),
            "CARGO_HOME": str(cargo_home),
            "CARGO_NET_OFFLINE": "true",
            "CARGO_TARGET_DIR": str(target_dir),
            "CARGO_TERM_COLOR": "never",
            "GIT_CEILING_DIRECTORIES": str(snapshot.parent),
            "GIT_ATTR_NOSYSTEM": "1",
            "GIT_CONFIG_COUNT": "5",
            "GIT_CONFIG_GLOBAL": os.devnull,
            "GIT_CONFIG_KEY_0": "core.fsmonitor",
            "GIT_CONFIG_KEY_1": "core.hooksPath",
            "GIT_CONFIG_KEY_2": "core.untrackedCache",
            "GIT_CONFIG_KEY_3": "core.excludesFile",
            "GIT_CONFIG_KEY_4": "core.pager",
            "GIT_CONFIG_NOSYSTEM": "1",
            "GIT_CONFIG_SYSTEM": os.devnull,
            "GIT_CONFIG_VALUE_0": "false",
            "GIT_CONFIG_VALUE_1": os.devnull,
            "GIT_CONFIG_VALUE_2": "false",
            "GIT_CONFIG_VALUE_3": os.devnull,
            "GIT_CONFIG_VALUE_4": "",
            "GIT_NO_LAZY_FETCH": "1",
            "GIT_OPTIONAL_LOCKS": "0",
            "GIT_PAGER": "",
            "GIT_TERMINAL_PROMPT": "0",
            "HOME": str(state / "home"),
            "IROHA_GIT_COMMIT_HASH": source_commit,
            "LANG": "C",
            "LC_ALL": "C",
            "RUSTC": str(rustc),
            "RUSTUP_AUTO_INSTALL": "0",
            "RUSTUP_HOME": str(rustup_home),
            "RUSTUP_TOOLCHAIN": REQUIRED_RUST_RELEASE,
            "TEMP": str(state / "tmp"),
            "TMP": str(state / "tmp"),
            "TMPDIR": str(state / "tmp"),
            "VERGEN_GIT_SHA": source_commit,
        }
    )
    for name in pass_env:
        if name in os.environ:
            environment[name] = os.environ[name]
    return environment


def _write_evidence(
    descriptor: int,
    path: Path,
    identity: tuple[int, ...],
    payload: dict[str, Any],
) -> None:
    """Publish evidence only while the reserved path names the held file."""

    if _evidence_identity(os.fstat(descriptor)) != identity:
        raise ValueError("reserved evidence file identity changed")
    if _evidence_identity(os.stat(path, follow_symlinks=False)) != identity:
        raise ValueError("reserved evidence path was replaced")
    encoded = (json.dumps(payload, indent=2, sort_keys=True) + "\n").encode("utf-8")
    os.lseek(descriptor, 0, os.SEEK_SET)
    os.ftruncate(descriptor, 0)
    view = memoryview(encoded)
    while view:
        written = os.write(descriptor, view)
        if written <= 0:
            raise OSError("evidence write did not make progress")
        view = view[written:]
    os.fsync(descriptor)


def run(argv: Sequence[str] | None = None) -> int:
    """Prepare, verify, execute, and re-verify one command or fixed suite."""

    args = parse_args(argv)
    # This check is intentionally first: pending review state cannot start a
    # Git, rustc, Cargo, mold, or any other child process.
    qualification = load_qualification(args.qualification)
    if args.suite is not None:
        for command in four_validator.BUILD_COMMANDS:
            validate_command(command)
        subcommand = "suite"
    else:
        _, subcommand = validate_command(args.command)
    if args.profile_label is not None:
        # profile_cargo_build owns the cold target, report reservation, isolated
        # source/tool/cache copies, Cargo JSON stream, and all pre/post identity
        # checkpoints.  Passing only reviewed qualification values here keeps
        # this adapter from creating a second, weaker profiling path.
        assert_qualification_unchanged(qualification)
        return profile.main(profile_arguments(args, qualification))
    root = args.root.resolve(strict=True)
    if not (root / "Cargo.toml").is_file():
        raise ValueError("--root is not a Cargo workspace")
    if os.path.lexists(root / "Cargo.lock"):
        raise ValueError("workspace Cargo.lock must be absent")
    if qualification.file is None or not profile.resolve_inside(
        qualification.file.path, root
    ):
        raise ValueError("--qualification must be the checked source artifact")
    target_dir = cargo_target.normalized_target_path(args.target_dir)
    if profile.paths_overlap(target_dir, root) or target_dir == Path(target_dir.anchor):
        raise ValueError("--target-dir must be external to the source and non-root")
    descriptor, evidence_path, evidence_identity = _reserve_evidence(
        args.evidence, root=root, target_dir=target_dir
    )
    private_state: profile.PrivateState | None = None
    target_lease: cargo_target.TargetLease | None = None
    target_child_started = False
    evidence: dict[str, Any] = {
        "schema_version": SCHEMA_VERSION,
        "valid": False,
        "qualification": qualification_evidence(qualification),
        "source_commit": args.source_commit,
        "command": list(args.command),
        "cargo_subcommand": None,
        "cargo_commands": None,
        "cargo_cache": None,
        "returncode": None,
        "rustup_tree": None,
        "snapshot": None,
        "source": None,
        "target": None,
        "tools": None,
        "error": None,
    }
    try:
        authenticated_lock = profile.read_authenticated_lock(
            args.cargo_lock,
            expected_sha256=qualification.cargo_lock_sha256,
            expected_bytes=qualification.cargo_lock_bytes,
        )
        for forbidden in (root, target_dir, evidence_path):
            if profile.paths_overlap(authenticated_lock.path, forbidden):
                raise ValueError("--cargo-lock must be external and disjoint")

        cache_argument = os.environ.get("IROHA_CI_CARGO_HOME")
        if not cache_argument:
            raise ValueError(
                "IROHA_CI_CARGO_HOME must name the prepared authenticated Cargo cache"
            )
        authenticated_cache = _canonical_external_directory(
            Path(cache_argument), label="IROHA_CI_CARGO_HOME", root=root
        )
        cache_identity = profile._directory_identity(authenticated_cache)
        cache_opening = profile.cargo_cache_tree_fingerprint(
            authenticated_cache,
            expected_identity=cache_identity,
            reject_hardlinks=False,
        )
        if cache_opening != qualification.cargo_cache_tree:
            raise ValueError("prepared Cargo cache tree differs from qualification")
        for forbidden in (target_dir, evidence_path, authenticated_lock.path):
            if profile.paths_overlap(authenticated_cache, forbidden):
                raise ValueError("IROHA_CI_CARGO_HOME must be external and disjoint")

        rustup_argument = os.environ.get("RUSTUP_HOME")
        if not rustup_argument:
            raise ValueError("RUSTUP_HOME must name the reviewed caller toolchain tree")
        caller_rustup_home = _canonical_external_directory(
            Path(rustup_argument), label="RUSTUP_HOME", root=root
        )
        caller_rustup_identity = profile._directory_identity(caller_rustup_home)
        for forbidden in (
            target_dir,
            evidence_path,
            authenticated_lock.path,
            authenticated_cache,
        ):
            if profile.paths_overlap(caller_rustup_home, forbidden):
                raise ValueError("RUSTUP_HOME must be external and disjoint")

        target_lease = cargo_target.acquire_target(
            target_dir,
            source_root=root,
            source_commit=args.source_commit,
            session=args.target_session,
        )
        target_initial = target_lease.fingerprint()
        evidence["target"] = {
            "initial": cargo_target.fingerprint_json(target_initial),
            "final": None,
            "provenance": target_lease.provenance_json(),
        }

        # The path is stable across sequential lanes so a reused Cargo target
        # does not see a different workspace/cache/HOME prefix every time.  Its
        # exclusive mkdir and held descriptors still make concurrent use or a
        # pre-planted entry fail closed, and cleanup remains inode-bound.
        private_state = profile.create_private_state(
            _private_state_path(evidence_path)
        )
        state = private_state.root
        private_cargo_home = state / "cargo-home"
        profile.copy_bounded_tree(
            authenticated_cache,
            private_cargo_home,
            roots=("git", "registry"),
            expected_source_identity=cache_identity,
            reject_source_hardlinks=False,
        )
        private_cache_opening = profile.cargo_cache_tree_fingerprint(
            private_cargo_home, reject_hardlinks=True
        )
        if private_cache_opening != cache_opening:
            raise ValueError("private Cargo cache copy differs from qualification")
        private_rustup_home = state / "rustup-home"
        rustup_opening = profile.copy_bounded_tree(
            caller_rustup_home,
            private_rustup_home,
            expected_source_identity=caller_rustup_identity,
            reject_source_hardlinks=True,
        )
        private_rustup_opening = profile.bounded_tree_fingerprint(
            private_rustup_home, reject_hardlinks=True
        )
        if private_rustup_opening != rustup_opening:
            raise ValueError("private Rustup tree copy differs from caller toolchain")
        snapshot = state / "source"
        cargo_target.assert_no_ancestor_cargo_config(state)
        discovery_environment = dict(os.environ)
        discovery_environment.setdefault("PATH", os.defpath)
        discovery_environment["RUSTUP_AUTO_INSTALL"] = "0"
        discovery_environment["RUSTUP_HOME"] = str(private_rustup_home)
        discovery_environment["RUSTUP_TOOLCHAIN"] = qualification.rust_release
        git = profile.resolve_tool(
            "git", root, discovery_environment["PATH"], discovery_environment
        )
        profile.validate_git_worktree(
            root, discovery_environment, git["resolved_path"], state
        )
        source_identity = profile._directory_identity(root)
        source_paths = profile.require_clean_source_at_commit(
            root,
            discovery_environment,
            git["resolved_path"],
            state,
            args.source_commit,
        )
        gitlinks = profile.gitlinks_at_commit(
            root,
            discovery_environment,
            git["resolved_path"],
            state,
            args.source_commit,
        )
        qualification_relative = str(qualification.file.path.relative_to(root))
        if qualification_relative not in source_paths:
            raise ValueError("--qualification must be tracked by the claimed commit")
        if "Cargo.lock" in source_paths:
            raise ValueError("source inventory contains workspace Cargo.lock")
        source_commit = profile.closed_git_revision(
            root, discovery_environment, git["resolved_path"], state
        )
        if source_commit != args.source_commit:
            raise ValueError(
                f"source commit mismatch: expected {args.source_commit}, observed {source_commit}"
            )
        manifest_tree = profile.cargo_manifest_tree_fingerprint(
            root, source_paths, expected_identity=source_identity
        )
        if manifest_tree.sha256 != qualification.manifest_tree_sha256:
            raise ValueError(
                "Cargo manifest-tree SHA-256 mismatch: expected "
                f"{qualification.manifest_tree_sha256}, observed {manifest_tree.sha256}"
            )
        source = profile.capture_source_snapshot(
            root,
            source_paths,
            snapshot,
            expected_root_identity=source_identity,
            reject_source_hardlinks=True,
            gitlinks=gitlinks,
        )
        profile.build_minimal_git_database(
            caller_root=root,
            snapshot=snapshot,
            git=git["resolved_path"],
            environment=discovery_environment,
            safe_cwd=state,
            expected_commit=args.source_commit,
        )
        profile.install_authenticated_lock(snapshot, authenticated_lock)

        cargo = profile.resolve_tool(
            "cargo", root, discovery_environment["PATH"], discovery_environment
        )
        rustc = profile.resolve_tool(
            "rustc", root, discovery_environment["PATH"], discovery_environment
        )
        rustc_output = profile.command_output(
            [rustc["resolved_path"], "-Vv"], state, discovery_environment
        )
        cargo_output = profile.command_output(
            [cargo["resolved_path"], "-Vv"], state, discovery_environment
        )
        if profile.rustc_release(rustc_output) != qualification.rust_release:
            raise ValueError(f"rustc release must be {qualification.rust_release}")
        if profile.cargo_release(cargo_output) != qualification.rust_release:
            raise ValueError(f"cargo release must be {qualification.rust_release}")
        cargo_path = Path(cargo["resolved_path"])
        rustc_path = Path(rustc["resolved_path"])

        if args.suite is not None:
            cargo_commands = [list(command) for command in four_validator.BUILD_COMMANDS]
        elif subcommand == "rust-ci":
            rust_ci = _rust_ci_module()
            packages = rust_ci._parse_packages(args.command[2])
            checks = rust_ci._parse_checks(args.command[4])
            cargo_commands = rust_ci.commands_for_checks(packages, checks)
        else:
            cargo_commands = [list(args.command)]
        supplemental = {
            name: profile.resolve_tool(
                name,
                root,
                discovery_environment["PATH"],
                discovery_environment,
            )
            for name in required_supplemental_tools(cargo_commands)
        }

        snapshot_manifest = profile.cargo_manifest_tree_fingerprint(
            snapshot, source_paths
        )
        if snapshot_manifest != manifest_tree:
            raise ValueError("snapshot manifest tree differs from caller source")
        profile.make_source_read_only(snapshot)
        lock_identity = snapshot_lock_identity(snapshot, qualification)
        snapshot_tree = profile.bounded_tree_fingerprint(
            snapshot, reject_hardlinks=True
        )
        profile.assert_authenticated_lock_unchanged(authenticated_lock)
        assert_qualification_unchanged(qualification)
        profile.assert_snapshot_git_unchanged(
            snapshot=snapshot,
            git=git["resolved_path"],
            expected_commit=args.source_commit,
            safe_cwd=state,
            environment=discovery_environment,
        )
        _source_checkpoint(
            root=root,
            source_paths=source_paths,
            source_identity=source_identity,
            expected_source=source,
            expected_commit=args.source_commit,
            qualification=qualification,
            gitlinks=gitlinks,
            git_environment=discovery_environment,
            git=git["resolved_path"],
            safe_cwd=state,
        )
        _snapshot_checkpoint(snapshot, snapshot_tree)

        environment = _child_environment(
            snapshot=snapshot,
            target_dir=target_dir,
            cargo=cargo_path,
            cargo_home=private_cargo_home,
            rustup_home=private_rustup_home,
            rustc=rustc_path,
            state=state,
            pass_env=args.pass_env,
            source_commit=args.source_commit,
        )

        def checkpoint() -> dict[str, Any]:
            if target_lease is None:
                raise ValueError("Cargo target lease is unavailable")
            target_checkpoint = target_lease.fingerprint()
            cargo_target.assert_no_ancestor_cargo_config(state)
            assert_qualification_unchanged(qualification)
            profile.assert_authenticated_lock_unchanged(authenticated_lock)
            if profile.cargo_cache_tree_fingerprint(
                authenticated_cache,
                expected_identity=cache_identity,
                reject_hardlinks=False,
            ) != cache_opening:
                raise ValueError("prepared authenticated Cargo cache changed")
            if profile.bounded_tree_fingerprint(
                caller_rustup_home,
                expected_identity=caller_rustup_identity,
                reject_hardlinks=True,
            ) != rustup_opening:
                raise ValueError("caller Rustup toolchain tree changed")
            if profile.bounded_tree_fingerprint(
                private_rustup_home, reject_hardlinks=True
            ) != private_rustup_opening:
                raise ValueError("private Rustup toolchain tree changed")
            assert_snapshot_lock_unchanged(snapshot, qualification, lock_identity)
            profile.assert_snapshot_git_unchanged(
                snapshot=snapshot,
                git=git["resolved_path"],
                expected_commit=args.source_commit,
                safe_cwd=state,
                environment=discovery_environment,
            )
            _snapshot_checkpoint(snapshot, snapshot_tree)
            _source_checkpoint(
                root=root,
                source_paths=source_paths,
                source_identity=source_identity,
                expected_source=source,
                expected_commit=args.source_commit,
                qualification=qualification,
                gitlinks=gitlinks,
                git_environment=discovery_environment,
                git=git["resolved_path"],
                safe_cwd=state,
            )
            observed_commit = profile.closed_git_revision(
                root, discovery_environment, git["resolved_path"], state
            )
            if observed_commit != args.source_commit:
                raise ValueError("source commit changed during corridor execution")
            observed_rustc = profile.command_output(
                [str(rustc_path), "-Vv"], state, environment
            )
            if observed_rustc != rustc_output:
                raise ValueError("rustc identity output changed during corridor execution")
            observed_cargo = profile.command_output(
                [str(cargo_path), "-Vv"], state, environment
            )
            if observed_cargo != cargo_output:
                raise ValueError("cargo identity output changed during corridor execution")
            profile.verify_isolated_tool("cargo", cargo, discovery_environment["PATH"])
            profile.verify_isolated_tool("rustc", rustc, discovery_environment["PATH"])
            for name, tool in supplemental.items():
                profile.verify_isolated_tool(
                    name, tool, discovery_environment["PATH"]
                )

            return {
                "cargo_cache": profile.tree_fingerprint_json(
                    profile.cargo_cache_tree_fingerprint(
                        private_cargo_home, reject_hardlinks=True
                    )
                ),
                "qualification_sha256": qualification.file.sha256,
                "rustup_tree": profile.tree_fingerprint_json(
                    profile.bounded_tree_fingerprint(
                        private_rustup_home, reject_hardlinks=True
                    )
                ),
                "snapshot": profile.tree_fingerprint_json(snapshot_tree),
                "source_sha256": source.sha256,
                "target": cargo_target.fingerprint_json(target_checkpoint),
                "tool_versions_sha256": hashlib.sha256(
                    (cargo_output + "\0" + rustc_output).encode("utf-8")
                ).hexdigest(),
            }

        returncode = 0
        if args.suite is not None:
            transcript_root = evidence_path.parent / f"{evidence_path.stem}-transcripts"
            os.mkdir(transcript_root, 0o700)
            target_child_started = True
            four_validator.execute_suite(
                cargo=cargo_path,
                snapshot=snapshot,
                target_dir=target_dir,
                state=state,
                transcript_root=transcript_root,
                base_environment=environment,
                checkpoint=checkpoint,
                evidence=evidence,
            )
        else:
            for raw_command in cargo_commands:
                command = list(raw_command)
                command_cargo_index, _ = _cargo_subcommand(command)
                command[command_cargo_index] = str(cargo_path)
                if command_cargo_index == 2:
                    command[0] = supplemental["mold"]["resolved_path"]
                checkpoint()
                target_child_started = True
                result = subprocess.run(command, cwd=snapshot, env=environment, check=False)
                checkpoint()
                if result.returncode != 0:
                    returncode = result.returncode
                    break
        if target_lease is None:
            raise ValueError("Cargo target lease is unavailable")
        target_final = target_lease.fingerprint()
        evidence.update(
            {
                "cargo_subcommand": subcommand,
                "cargo_commands": len(cargo_commands),
                "cargo_cache": {
                    "copied_to_invocation_private_state": True,
                    "input": profile.tree_fingerprint_json(cache_opening),
                    "private_initial": profile.tree_fingerprint_json(
                        private_cache_opening
                    ),
                },
                "returncode": returncode,
                "rustup_tree": {
                    "copied_to_invocation_private_state": True,
                    "input": profile.tree_fingerprint_json(rustup_opening),
                    "private_initial": profile.tree_fingerprint_json(
                        private_rustup_opening
                    ),
                },
                "snapshot": {
                    "disposable": True,
                    "source": profile.tree_fingerprint_json(snapshot_tree),
                },
                "source": {
                    "bytes": source.bytes,
                    "deleted": source.deleted,
                    "files": source.files,
                    "sha256": source.sha256,
                },
                "target": {
                    **evidence["target"],
                    "final": cargo_target.fingerprint_json(target_final),
                },
                "tools": {
                    "cargo": {
                        **profile.public_tool_identity(cargo),
                        "version": cargo_output,
                    },
                    "git": profile.public_tool_identity(git),
                    "rustc": {
                        **profile.public_tool_identity(rustc),
                        "version": rustc_output,
                    },
                    **{
                        name: profile.public_tool_identity(tool)
                        for name, tool in supplemental.items()
                    },
                },
                "valid": returncode == 0,
            }
        )
        assert_qualification_unchanged(qualification)
        _write_evidence(descriptor, evidence_path, evidence_identity, evidence)
        return returncode
    except BaseException as error:
        evidence["error"] = f"{type(error).__name__}: {error}"
        try:
            _write_evidence(
                descriptor, evidence_path, evidence_identity, evidence
            )
        except BaseException as evidence_error:
            raise ValueError(
                "corridor failed "
                f"({error}); fail-closed evidence write also failed ({evidence_error})"
            ) from error
        raise
    finally:
        os.close(descriptor)
        cleanup_errors: list[str] = []
        if target_lease is not None:
            try:
                if target_child_started or not target_lease.created_root:
                    target_lease.release()
                else:
                    target_lease.abort_initialization()
            except (OSError, ValueError) as error:
                cleanup_errors.append(f"Cargo target cleanup failed: {error}")
        if private_state is not None:
            try:
                profile.remove_private_state(private_state)
            except (OSError, ValueError) as error:
                cleanup_errors.append(f"private state cleanup failed: {error}")
        if cleanup_errors:
            raise ValueError("; ".join(cleanup_errors))


def main(argv: Sequence[str] | None = None) -> int:
    try:
        return run(argv)
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(f"run_authenticated_cargo: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
