#!/usr/bin/env python3
"""Execute the fixed four-validator release suite inside an authenticated corridor.

This module is an internal implementation detail of ``run_authenticated_cargo.py``.
It accepts no operator-selected command, environment, target, or test inventory.
The caller owns source/lock/cache/tool authentication and supplies a checkpoint
callback that reauthenticates those inputs before and after every child.
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import stat
import subprocess
import threading
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Callable, Sequence


SUITE_NAME = "four-validator-release-v1"
EVIDENCE_SCHEMA = "authenticated-four-validator-suite-v1"
MAX_BUILD_STDOUT_BYTES = 32 * 1024 * 1024
MAX_BUILD_STDERR_BYTES = 32 * 1024 * 1024
MAX_TEST_STDOUT_BYTES = 64 * 1024 * 1024
MAX_TEST_STDERR_BYTES = 64 * 1024 * 1024
MAX_JSON_LINE_BYTES = 1024 * 1024
MAX_EXECUTABLE_BYTES = 2 * 1024 * 1024 * 1024
BUILD_SOFT_TIMEOUT_SECONDS = 60 * 60
TEST_SOFT_TIMEOUT_SECONDS = 2 * 60 * 60

BUILD_COMMANDS: tuple[tuple[str, ...], ...] = (
    ("cargo", "build", "--locked", "--release", "-p", "irohad", "--bin", "iroha3d"),
    ("cargo", "build", "--locked", "--release", "-p", "iroha_cli", "--bin", "iroha"),
    ("cargo", "build", "--locked", "--release", "-p", "iroha_kagami", "--bin", "kagami"),
    (
        "cargo", "test", "-j1", "--release", "--locked", "-p", "integration_tests",
        "--test", "nexus_and_streaming", "--no-run",
        "--message-format=json-render-diagnostics",
    ),
    (
        "cargo", "test", "-j1", "--release", "--locked", "-p", "integration_tests",
        "--test", "native_amx_routing", "--no-run",
        "--message-format=json-render-diagnostics",
    ),
)

TESTS: tuple[tuple[str, str], ...] = (
    (
        "nexus_and_streaming",
        "nexus::autoscale_localnet::"
        "nexus_autoscale_four_peer_release_lifecycle_recreates_lane_"
        "and_rejects_stale_artifacts",
    ),
    (
        "nexus_and_streaming",
        "nexus::autoscale_localnet::"
        "nexus_autoscale_certified_merge_recovers_missing_sidecar_after_restart",
    ),
    (
        "nexus_and_streaming",
        "nexus::autoscale_localnet::"
        "nexus_autoscale_two_phase_drain_closes_certifies_then_retires_after_restart",
    ),
    (
        "native_amx_routing",
        "native_amx_rotating_validator_fault_soak_preserves_independent_participant_qcs",
    ),
)

PROGRAMS: tuple[tuple[str, str], ...] = (
    ("iroha3d", "iroha3d"),
    ("iroha", "iroha"),
    ("kagami", "kagami"),
)

NATIVE_GROUPED_MARKER = (
    "[multilane-release-native-evidence] grouped_sources=2 "
    "durable_manifest=passed body_eviction_recovery=passed "
    "authenticated_remote_recovery=passed exact_once=passed"
)
SUMMARY = re.compile(
    r"^test result: ok[.] 1 passed; 0 failed; 0 ignored; 0 measured; "
    r"([0-9]+) filtered out; finished in .+$"
)
CORRIDOR_ENV_KEYS = frozenset(
    {
        "CARGO",
        "CARGO_HOME",
        "CARGO_NET_OFFLINE",
        "CARGO_TARGET_DIR",
        "CARGO_TERM_COLOR",
        "GIT_ATTR_NOSYSTEM",
        "GIT_CEILING_DIRECTORIES",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_GLOBAL",
        "GIT_CONFIG_KEY_0",
        "GIT_CONFIG_KEY_1",
        "GIT_CONFIG_KEY_2",
        "GIT_CONFIG_KEY_3",
        "GIT_CONFIG_KEY_4",
        "GIT_CONFIG_NOSYSTEM",
        "GIT_CONFIG_SYSTEM",
        "GIT_CONFIG_VALUE_0",
        "GIT_CONFIG_VALUE_1",
        "GIT_CONFIG_VALUE_2",
        "GIT_CONFIG_VALUE_3",
        "GIT_CONFIG_VALUE_4",
        "GIT_NO_LAZY_FETCH",
        "GIT_OPTIONAL_LOCKS",
        "GIT_PAGER",
        "GIT_TERMINAL_PROMPT",
        "HOME",
        "IROHA_GIT_COMMIT_HASH",
        "LANG",
        "LC_ALL",
        "PATH",
        "RUSTC",
        "RUSTUP_AUTO_INSTALL",
        "RUSTUP_HOME",
        "RUSTUP_TOOLCHAIN",
        "SYSTEMROOT",
        "TEMP",
        "TMP",
        "TMPDIR",
        "VERGEN_GIT_SHA",
    }
)


@dataclass(frozen=True)
class ChildResult:
    """Bounded bytes and return status for one fully reaped child."""

    returncode: int
    stdout: bytes
    stderr: bytes
    stdout_path: Path
    stderr_path: Path
    stdout_total_bytes: int
    stderr_total_bytes: int
    stdout_total_sha256: str
    stderr_total_sha256: str
    stdout_descriptor: int
    stderr_descriptor: int
    stdout_identity: tuple[int, ...]
    stderr_identity: tuple[int, ...]


@dataclass
class SealedExecutable:
    """Held identity and digest for one invocation-private executable."""

    logical_name: str
    path: Path
    descriptor: int
    identity: tuple[int, ...]
    sha256: str
    bytes: int
    source: str


def _identity(metadata: os.stat_result) -> tuple[int, ...]:
    return tuple(
        getattr(metadata, field)
        for field in (
            "st_dev", "st_ino", "st_mode", "st_uid", "st_gid", "st_nlink",
            "st_size", "st_mtime_ns", "st_ctime_ns",
        )
    )


def _ownership_identity(metadata: os.stat_result) -> tuple[int, ...]:
    return tuple(
        getattr(metadata, field)
        for field in ("st_dev", "st_ino", "st_mode", "st_uid", "st_gid")
    )


def run_bounded_child(
    command: Sequence[str],
    *,
    cwd: Path,
    environment: dict[str, str],
    stdout_limit: int,
    stderr_limit: int,
    soft_timeout_seconds: float,
    transcript_prefix: Path,
) -> ChildResult:
    """Run one child, persist bounded output, and naturally reap its leader.

    Overflow is drained and hashed but discarded after the byte cap. The child
    is never signalled; an overflow becomes an error only after natural exit.
    """

    if not command or any(not value or "\0" in value for value in command):
        raise ValueError("suite child argv must be finite, non-empty, and NUL-free")
    for label, limit in (("stdout", stdout_limit), ("stderr", stderr_limit)):
        if not isinstance(limit, int) or isinstance(limit, bool) or limit <= 0:
            raise ValueError(f"suite child {label} limit must be a positive integer")
    if (
        not isinstance(soft_timeout_seconds, (int, float))
        or isinstance(soft_timeout_seconds, bool)
        or soft_timeout_seconds <= 0
    ):
        raise ValueError("suite child soft timeout must be positive")
    transcript_prefix = transcript_prefix.absolute()
    transcript_parent = transcript_prefix.parent.resolve(strict=True)
    if transcript_prefix != transcript_parent / transcript_prefix.name:
        raise ValueError("suite transcript prefix must be normalized")
    output_descriptors: dict[str, int] = {}
    output_paths: dict[str, Path] = {}
    output_identities: dict[str, tuple[int, ...]] = {}
    keep_descriptors = False
    try:
        for label in ("stdout", "stderr"):
            path = transcript_parent / f"{transcript_prefix.name}.{label}"
            descriptor = os.open(
                path,
                os.O_RDWR | os.O_CREAT | os.O_EXCL | getattr(os, "O_CLOEXEC", 0),
                0o600,
            )
            metadata = os.fstat(descriptor)
            output_descriptors[label] = descriptor
            output_paths[label] = path
            output_identities[label] = _identity(metadata)
        process = subprocess.Popen(
            list(command),
            cwd=cwd,
            env=environment,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        assert process.stdout is not None and process.stderr is not None
        retained = {"stdout": bytearray(), "stderr": bytearray()}
        totals = {"stdout": 0, "stderr": 0}
        digests = {"stdout": hashlib.sha256(), "stderr": hashlib.sha256()}
        overflow = {"stdout": False, "stderr": False}
        drain_errors: list[BaseException] = []

        def drain(label: str, stream: Any, limit: int) -> None:
            write_enabled = True
            try:
                while True:
                    chunk = stream.read(64 * 1024)
                    if not chunk:
                        break
                    totals[label] += len(chunk)
                    digests[label].update(chunk)
                    remaining = max(0, limit - len(retained[label]))
                    kept = chunk[:remaining]
                    if kept:
                        retained[label].extend(kept)
                        if write_enabled:
                            try:
                                view = memoryview(kept)
                                while view:
                                    written = os.write(output_descriptors[label], view)
                                    if written <= 0:
                                        raise OSError(
                                            "suite transcript write did not make progress"
                                        )
                                    view = view[written:]
                            except BaseException as error:
                                # Keep draining so the child can exit naturally.
                                write_enabled = False
                                drain_errors.append(error)
                    if len(kept) != len(chunk):
                        overflow[label] = True
            except BaseException as error:
                drain_errors.append(error)

        threads = (
            threading.Thread(
                target=drain,
                args=("stdout", process.stdout, stdout_limit),
                name="four-validator-stdout-drain",
            ),
            threading.Thread(
                target=drain,
                args=("stderr", process.stderr, stderr_limit),
                name="four-validator-stderr-drain",
            ),
        )
        for thread in threads:
            thread.start()
        # There is deliberately no timeout or signal path: the surrounding CI
        # job owns its wall-clock deadline and repository policy requires Cargo,
        # rustc, and test children to exit naturally.
        deadline_exceeded = False
        try:
            try:
                returncode = process.wait(timeout=soft_timeout_seconds)
            except subprocess.TimeoutExpired:
                deadline_exceeded = True
                # A soft deadline never authorizes a signal. Continue waiting
                # and publish invalid evidence after the child exits naturally.
                returncode = process.wait()
        finally:
            if process.poll() is None:
                process.wait()
            for thread in threads:
                thread.join()
            process.stdout.close()
            process.stderr.close()
        for label, descriptor in output_descriptors.items():
            os.fchmod(descriptor, 0o400)
            os.fsync(descriptor)
            metadata = os.fstat(descriptor)
            if (
                not stat.S_ISREG(metadata.st_mode)
                or metadata.st_nlink != 1
                or stat.S_IMODE(metadata.st_mode) != 0o400
                or _identity(os.stat(output_paths[label], follow_symlinks=False))
                != _identity(metadata)
            ):
                raise ValueError(f"suite {label} transcript changed identity")
            output_identities[label] = _identity(metadata)
        if drain_errors:
            raise ValueError(f"suite transcript drain failed: {drain_errors[0]}")
        if overflow["stdout"] or overflow["stderr"]:
            labels = ", ".join(label for label, value in overflow.items() if value)
            raise ValueError(f"suite child transcript exceeded its bound: {labels}")
        if deadline_exceeded:
            raise ValueError(
                "suite child exceeded its soft deadline and then exited naturally"
            )
        result = ChildResult(
            returncode=returncode,
            stdout=bytes(retained["stdout"]),
            stderr=bytes(retained["stderr"]),
            stdout_path=output_paths["stdout"],
            stderr_path=output_paths["stderr"],
            stdout_total_bytes=totals["stdout"],
            stderr_total_bytes=totals["stderr"],
            stdout_total_sha256=digests["stdout"].hexdigest(),
            stderr_total_sha256=digests["stderr"].hexdigest(),
            stdout_descriptor=output_descriptors["stdout"],
            stderr_descriptor=output_descriptors["stderr"],
            stdout_identity=output_identities["stdout"],
            stderr_identity=output_identities["stderr"],
        )
        keep_descriptors = True
        return result
    finally:
        if not keep_descriptors:
            for descriptor in output_descriptors.values():
                os.close(descriptor)


def assert_transcript_unchanged(result: ChildResult) -> None:
    """Reauthenticate held transcript paths, identities, and retained bytes."""

    for label in ("stdout", "stderr"):
        descriptor = getattr(result, f"{label}_descriptor")
        expected_identity = getattr(result, f"{label}_identity")
        path = getattr(result, f"{label}_path")
        if (
            _identity(os.fstat(descriptor)) != expected_identity
            or _identity(os.stat(path, follow_symlinks=False)) != expected_identity
        ):
            raise ValueError(f"suite {label} transcript changed identity")
        os.lseek(descriptor, 0, os.SEEK_SET)
        digest = hashlib.sha256()
        observed = 0
        while True:
            chunk = os.read(descriptor, 1024 * 1024)
            if not chunk:
                break
            observed += len(chunk)
            digest.update(chunk)
        if (
            observed != getattr(result, f"{label}_total_bytes")
            or digest.hexdigest() != getattr(result, f"{label}_total_sha256")
        ):
            raise ValueError(f"suite {label} transcript bytes changed")


def close_transcripts(result: ChildResult) -> None:
    """Close the two held transcript descriptors."""

    os.close(result.stdout_descriptor)
    os.close(result.stderr_descriptor)


def _output_evidence(result: ChildResult) -> dict[str, Any]:
    return {
        "returncode": result.returncode,
        "stderr_bytes": result.stderr_total_bytes,
        "stderr_path": str(result.stderr_path),
        "stderr_sha256": result.stderr_total_sha256,
        "stdout_bytes": result.stdout_total_bytes,
        "stdout_path": str(result.stdout_path),
        "stdout_sha256": result.stdout_total_sha256,
    }


def _strict_text(payload: bytes, label: str) -> str:
    try:
        return payload.decode("utf-8", errors="strict")
    except UnicodeDecodeError as error:
        raise ValueError(f"{label} is not strict UTF-8: {error}") from error


def discover_test_executable(
    payload: bytes, *, target: str, target_dir: Path
) -> Path:
    """Extract exactly one bounded Cargo JSON executable for one test target."""

    candidates: list[str] = []
    for line_number, line in enumerate(payload.splitlines(), start=1):
        if not line or len(line) > MAX_JSON_LINE_BYTES:
            raise ValueError(f"Cargo JSON line {line_number} is empty or oversized")
        try:
            value = json.loads(line.decode("utf-8", errors="strict"))
        except (UnicodeDecodeError, json.JSONDecodeError) as error:
            raise ValueError(f"Cargo JSON line {line_number} is invalid: {error}") from error
        if not isinstance(value, dict):
            raise ValueError(f"Cargo JSON line {line_number} is not an object")
        executable = value.get("executable")
        if executable is None:
            continue
        target_value = value.get("target")
        profile_value = value.get("profile")
        if (
            value.get("reason") != "compiler-artifact"
            or not isinstance(target_value, dict)
            or target_value.get("name") != target
            or target_value.get("kind") != ["test"]
            or not isinstance(profile_value, dict)
            or profile_value.get("test") is not True
            or not isinstance(executable, str)
        ):
            raise ValueError("Cargo emitted an unexpected executable artifact")
        candidates.append(executable)
    if len(candidates) != 1:
        raise ValueError(
            f"Cargo must emit exactly one executable for {target}; found {len(candidates)}"
        )
    raw = Path(candidates[0])
    if not raw.is_absolute() or "\0" in candidates[0]:
        raise ValueError("Cargo test executable path must be absolute and NUL-free")
    expected_parent = (target_dir / "release" / "deps").resolve(strict=True)
    absolute = raw.absolute()
    resolved = absolute.resolve(strict=True)
    if resolved != absolute or resolved.parent != expected_parent:
        raise ValueError("Cargo test executable escaped target/release/deps")
    if not resolved.name.startswith(f"{target}-"):
        raise ValueError("Cargo test executable basename does not match its target")
    metadata = resolved.lstat()
    if (
        not stat.S_ISREG(metadata.st_mode)
        or metadata.st_nlink != 1
        or metadata.st_size <= 0
        or metadata.st_size > MAX_EXECUTABLE_BYTES
        or metadata.st_mode & 0o111 == 0
    ):
        raise ValueError("Cargo test executable is not a bounded singly linked executable")
    return resolved


def _copy_sealed_executable(source: Path, destination: Path, logical_name: str) -> SealedExecutable:
    flags = os.O_RDONLY | getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
    source_descriptor = os.open(source, flags)
    destination_descriptor = -1
    try:
        before = os.fstat(source_descriptor)
        if (
            not stat.S_ISREG(before.st_mode)
            or before.st_nlink != 1
            or before.st_size <= 0
            or before.st_size > MAX_EXECUTABLE_BYTES
            or before.st_mode & 0o111 == 0
        ):
            raise ValueError(f"{logical_name} source is not a bounded regular executable")
        destination_descriptor = os.open(
            destination,
            os.O_RDWR | os.O_CREAT | os.O_EXCL | getattr(os, "O_CLOEXEC", 0),
            0o500,
        )
        digest = hashlib.sha256()
        copied = 0
        while True:
            chunk = os.read(source_descriptor, 1024 * 1024)
            if not chunk:
                break
            copied += len(chunk)
            if copied > MAX_EXECUTABLE_BYTES:
                raise ValueError(f"{logical_name} changed beyond its byte bound")
            digest.update(chunk)
            view = memoryview(chunk)
            while view:
                written = os.write(destination_descriptor, view)
                if written <= 0:
                    raise OSError("sealed executable copy did not make progress")
                view = view[written:]
        after = os.fstat(source_descriptor)
        if _identity(before) != _identity(after) or copied != before.st_size:
            raise ValueError(f"{logical_name} source changed while it was sealed")
        if _identity(after) != _identity(os.stat(source, follow_symlinks=False)):
            raise ValueError(f"{logical_name} source path changed while it was sealed")
        os.fchmod(destination_descriptor, 0o500)
        os.fsync(destination_descriptor)
        sealed = os.fstat(destination_descriptor)
        if (
            not stat.S_ISREG(sealed.st_mode)
            or sealed.st_nlink != 1
            or stat.S_IMODE(sealed.st_mode) != 0o500
            or sealed.st_size != copied
        ):
            raise ValueError(f"{logical_name} sealed executable identity is invalid")
        return SealedExecutable(
            logical_name=logical_name,
            path=destination,
            descriptor=destination_descriptor,
            identity=_identity(sealed),
            sha256=digest.hexdigest(),
            bytes=copied,
            source=str(source),
        )
    except BaseException:
        if destination_descriptor >= 0:
            os.close(destination_descriptor)
        raise
    finally:
        os.close(source_descriptor)


def _assert_sealed(executable: SealedExecutable, *, content: bool) -> None:
    held = os.fstat(executable.descriptor)
    path = os.stat(executable.path, follow_symlinks=False)
    if _identity(held) != executable.identity or _identity(path) != executable.identity:
        raise ValueError(f"sealed executable changed identity: {executable.logical_name}")
    if stat.S_IMODE(held.st_mode) != 0o500:
        raise ValueError(f"sealed executable mode changed: {executable.logical_name}")
    if content:
        os.lseek(executable.descriptor, 0, os.SEEK_SET)
        digest = hashlib.sha256()
        observed = 0
        while True:
            chunk = os.read(executable.descriptor, 1024 * 1024)
            if not chunk:
                break
            observed += len(chunk)
            digest.update(chunk)
        if observed != executable.bytes or digest.hexdigest() != executable.sha256:
            raise ValueError(f"sealed executable bytes changed: {executable.logical_name}")


def _write_manifest(
    bundle: Path, executables: Sequence[SealedExecutable]
) -> tuple[int, tuple[int, ...], str]:
    manifest = bundle / "manifest.json"
    payload = (
        json.dumps(
            {
                "executables": [
                    {
                        "bytes": item.bytes,
                        "logical_name": item.logical_name,
                        "mode": "0500",
                        "sha256": item.sha256,
                        "source": item.source,
                    }
                    for item in executables
                ],
                "schema": EVIDENCE_SCHEMA,
            },
            indent=2,
            sort_keys=True,
        )
        + "\n"
    ).encode("utf-8")
    descriptor = os.open(
        manifest,
        os.O_RDWR | os.O_CREAT | os.O_EXCL | getattr(os, "O_CLOEXEC", 0),
        0o400,
    )
    view = memoryview(payload)
    while view:
        written = os.write(descriptor, view)
        if written <= 0:
            os.close(descriptor)
            raise OSError("sealed manifest write did not make progress")
        view = view[written:]
    os.fchmod(descriptor, 0o400)
    os.fsync(descriptor)
    metadata = os.fstat(descriptor)
    return descriptor, _identity(metadata), hashlib.sha256(payload).hexdigest()


class ReceiptChain:
    """Append-only authenticated boundary receipts for the suite lifecycle."""

    def __init__(self, evidence: dict[str, Any], checkpoint: Callable[[], dict[str, Any]]) -> None:
        self._evidence = evidence
        self._checkpoint = checkpoint
        self._previous = "0" * 64

    def add(self, boundary: str) -> None:
        state = self._checkpoint()
        receipt = {
            "boundary": boundary,
            "previous_sha256": self._previous,
            "sequence": len(self._evidence["receipts"]),
            "state": state,
        }
        encoded = json.dumps(receipt, sort_keys=True, separators=(",", ":")).encode()
        receipt["sha256"] = hashlib.sha256(encoded).hexdigest()
        self._previous = receipt["sha256"]
        self._evidence["receipts"].append(receipt)


def _validate_test_transcript(test_name: str, result: ChildResult) -> int:
    text = _strict_text(result.stdout + result.stderr, f"{test_name} transcript")
    lines = text.splitlines()
    if lines.count(f"running 1 test") != 1:
        raise ValueError(f"{test_name} did not schedule exactly one test")
    if lines.count(f"test {test_name} ... ok") != 1:
        raise ValueError(f"{test_name} did not report one exact passing result")
    summaries = [match for line in lines if (match := SUMMARY.fullmatch(line))]
    if len(summaries) != 1:
        raise ValueError(f"{test_name} has no unique exact one-test summary")
    if "developer opt-out" in text:
        raise ValueError(f"{test_name} reported a forbidden developer opt-out")
    if test_name in (TESTS[0][1], TESTS[3][1]):
        for marker in (
            f"[multilane-release-gate] started: {test_name}",
            f"[multilane-release-gate] completed: {test_name}",
        ):
            if lines.count(marker) != 1:
                raise ValueError(f"{test_name} is missing exact release marker: {marker}")
    if test_name == TESTS[3][1] and lines.count(NATIVE_GROUPED_MARKER) != 1:
        raise ValueError(f"{test_name} is missing exact grouped Native AMX evidence")
    return int(summaries[0].group(1))


def _execute_suite(
    *,
    cargo: Path,
    snapshot: Path,
    target_dir: Path,
    state: Path,
    transcript_root: Path,
    base_environment: dict[str, str],
    checkpoint: Callable[[], dict[str, Any]],
    evidence: dict[str, Any],
    held_transcripts: list[ChildResult],
) -> None:
    """Build, seal, and execute the immutable four-validator suite inventory."""

    evidence.update(
        {
            "schema": EVIDENCE_SCHEMA,
            "suite": SUITE_NAME,
            "builds": [],
            "bundle": None,
            "expected_runs": 4,
            "passed_runs": 0,
            "failed_runs": 0,
            "skipped_runs": 0,
            "tests": [],
            "receipts": [],
        }
    )
    transcript_root = transcript_root.absolute()
    if transcript_root.resolve(strict=True) != transcript_root:
        raise ValueError("suite transcript root must be canonical")
    transcript_metadata = transcript_root.lstat()
    if (
        not stat.S_ISDIR(transcript_metadata.st_mode)
        or stat.S_IMODE(transcript_metadata.st_mode) != 0o700
    ):
        raise ValueError("suite transcript root must be a private mode-0700 directory")
    evidence["transcript_root"] = str(transcript_root)
    suite_environment = {
        name: value
        for name, value in base_environment.items()
        if name in CORRIDOR_ENV_KEYS
    }
    chain = ReceiptChain(evidence, checkpoint)
    discovered: dict[str, Path] = {}
    for index, raw_command in enumerate(BUILD_COMMANDS):
        command = [str(cargo), *raw_command[1:]]
        label = f"build-{index:02d}"
        chain.add(f"{label}:pre")
        result = run_bounded_child(
            command,
            cwd=snapshot,
            environment=suite_environment,
            stdout_limit=MAX_BUILD_STDOUT_BYTES,
            stderr_limit=MAX_BUILD_STDERR_BYTES,
            soft_timeout_seconds=BUILD_SOFT_TIMEOUT_SECONDS,
            transcript_prefix=transcript_root / label,
        )
        held_transcripts.append(result)
        record = {"argv": list(raw_command), **_output_evidence(result)}
        evidence["builds"].append(record)
        chain.add(f"{label}:post")
        if result.returncode != 0:
            raise ValueError(f"fixed suite build {index} failed with {result.returncode}")
        if index >= 3:
            target = raw_command[raw_command.index("--test") + 1]
            discovered[target] = discover_test_executable(
                result.stdout, target=target, target_dir=target_dir
            )

    bundle = state / "four-validator-executables"
    bundle.mkdir(mode=0o700)
    sealed: list[SealedExecutable] = []
    manifest_descriptor = -1
    bundle_descriptor = -1
    try:
        for logical_name, filename in PROGRAMS:
            source = (target_dir / "release" / filename).absolute()
            if source.resolve(strict=True) != source:
                raise ValueError(f"release program path is not canonical: {filename}")
            sealed.append(
                _copy_sealed_executable(source, bundle / logical_name, logical_name)
            )
        for target in ("nexus_and_streaming", "native_amx_routing"):
            sealed.append(
                _copy_sealed_executable(discovered[target], bundle / target, target)
            )
        manifest_descriptor, manifest_identity, manifest_sha256 = _write_manifest(
            bundle, sealed
        )
        os.chmod(bundle, 0o500)
        bundle_identity = _identity(bundle.stat())
        bundle_descriptor = os.open(
            bundle,
            os.O_RDONLY
            | getattr(os, "O_CLOEXEC", 0)
            | getattr(os, "O_DIRECTORY", 0)
            | getattr(os, "O_NOFOLLOW", 0),
        )

        def assert_bundle(*, content: bool) -> None:
            bundle_path_metadata = os.stat(bundle, follow_symlinks=False)
            if (
                _identity(os.fstat(bundle_descriptor)) != bundle_identity
                or _identity(bundle_path_metadata) != bundle_identity
                or stat.S_IMODE(bundle_path_metadata.st_mode) != 0o500
            ):
                raise ValueError("sealed executable bundle changed identity")
            manifest_path = bundle / "manifest.json"
            if (
                _identity(os.fstat(manifest_descriptor)) != manifest_identity
                or _identity(os.stat(manifest_path, follow_symlinks=False)) != manifest_identity
            ):
                raise ValueError("sealed executable manifest changed identity")
            for executable in sealed:
                _assert_sealed(executable, content=content)

        assert_bundle(content=True)
        evidence["bundle"] = {
            "directory_mode": "0500",
            "executables": [
                {
                    "bytes": item.bytes,
                    "logical_name": item.logical_name,
                    "mode": "0500",
                    "sha256": item.sha256,
                    "source": item.source,
                }
                for item in sealed
            ],
            "manifest_mode": "0400",
            "manifest_sha256": manifest_sha256,
        }
        chain.add("bundle-sealed")
        assert_bundle(content=False)

        artifacts = state / "four-validator-artifacts"
        permits = state / "four-validator-network-permits"
        artifacts.mkdir(mode=0o700)
        permits.mkdir(mode=0o700)
        harness_environment = dict(suite_environment)
        harness_environment.update(
            {
                "CARGO_BIN_EXE_iroha": str(bundle / "iroha"),
                "CARGO_BIN_EXE_iroha3d": str(bundle / "iroha3d"),
                "CARGO_BIN_EXE_kagami": str(bundle / "kagami"),
                "IROHA_MULTILANE_RELEASE_MODE": "1",
                "IROHA_NATIVE_AMX_SOAK_ITERATIONS": "10",
                "IROHA_RELEASE_ARTIFACT_ROOT": str(artifacts),
                "IROHA_RELEASE_CANCEL_REQUEST_PATH": str(state / "cancel-request.json"),
                "IROHA_TEST_ALLOW_REENTRANT_BUILD": "0",
                "IROHA_TEST_NETWORK_PERMIT_DIR": str(permits),
                "IROHA_TEST_NETWORK_START_ATTEMPTS": "1",
                "IROHA_TEST_REQUIRE_NETWORK": "1",
                "IROHA_TEST_SKIP_BUILD": "1",
                "KAGAMI_BIN": str(bundle / "kagami"),
                "RUST_TEST_THREADS": "1",
                "TEST_NETWORK_BIN_IROHA": str(bundle / "iroha"),
                "TEST_NETWORK_BIN_IROHAD": str(bundle / "iroha3d"),
            }
        )
        sealed_by_name = {item.logical_name: item for item in sealed}
        for run_index, (target, test_name) in enumerate(TESTS):
            executable = sealed_by_name[target]
            commands = (
                ("ordinary", [str(executable.path), "--list", "--format", "terse"]),
                (
                    "ignored",
                    [str(executable.path), "--list", "--ignored", "--format", "terse"],
                ),
                (
                    "exact",
                    [
                        str(executable.path), test_name, "--exact", "--show-output",
                        "--test-threads=1",
                    ],
                ),
            )
            run_record: dict[str, Any] = {"target": target, "test": test_name}
            for kind, command in commands:
                assert_bundle(content=False)
                boundary = f"test-{run_index:02d}-{kind}"
                chain.add(f"{boundary}:pre")
                result = run_bounded_child(
                    command,
                    cwd=snapshot,
                    environment=harness_environment,
                    stdout_limit=MAX_TEST_STDOUT_BYTES,
                    stderr_limit=MAX_TEST_STDERR_BYTES,
                    soft_timeout_seconds=TEST_SOFT_TIMEOUT_SECONDS,
                    transcript_prefix=transcript_root / boundary,
                )
                held_transcripts.append(result)
                run_record[kind] = _output_evidence(result)
                chain.add(f"{boundary}:post")
                assert_bundle(content=False)
                if result.returncode != 0:
                    evidence["failed_runs"] += 1
                    raise ValueError(
                        f"{test_name} {kind} invocation failed with {result.returncode}"
                    )
                if kind == "ordinary":
                    lines = _strict_text(result.stdout, "ordinary test inventory").splitlines()
                    if lines.count(f"{test_name}: test") != 1:
                        raise ValueError(f"mandatory test is missing or ambiguous: {test_name}")
                elif kind == "ignored":
                    lines = _strict_text(result.stdout, "ignored test inventory").splitlines()
                    if lines.count(f"{test_name}: test") != 0:
                        evidence["skipped_runs"] += 1
                        raise ValueError(f"mandatory test is ignored: {test_name}")
                else:
                    run_record["filtered_out"] = _validate_test_transcript(test_name, result)
            evidence["tests"].append(run_record)
            evidence["passed_runs"] += 1
        assert_bundle(content=True)
        chain.add("suite-complete")
        if (
            evidence["passed_runs"] != 4
            or evidence["failed_runs"] != 0
            or evidence["skipped_runs"] != 0
        ):
            raise ValueError("four-validator suite did not produce exact 4/0/0 evidence")
    finally:
        if bundle_descriptor >= 0:
            os.close(bundle_descriptor)
        if manifest_descriptor >= 0:
            os.close(manifest_descriptor)
        for executable in sealed:
            os.close(executable.descriptor)


def execute_suite(
    *,
    cargo: Path,
    snapshot: Path,
    target_dir: Path,
    state: Path,
    transcript_root: Path,
    base_environment: dict[str, str],
    checkpoint: Callable[[], dict[str, Any]],
    evidence: dict[str, Any],
) -> None:
    """Execute the suite while holding and rechecking every transcript root/file."""

    transcript_root = transcript_root.absolute()
    if transcript_root.resolve(strict=True) != transcript_root:
        raise ValueError("suite transcript root must be canonical")
    descriptor = os.open(
        transcript_root,
        os.O_RDONLY
        | getattr(os, "O_CLOEXEC", 0)
        | getattr(os, "O_DIRECTORY", 0)
        | getattr(os, "O_NOFOLLOW", 0),
    )
    root_identity = _ownership_identity(os.fstat(descriptor))
    held_transcripts: list[ChildResult] = []
    cleanup_errors: list[str] = []
    try:
        _execute_suite(
            cargo=cargo,
            snapshot=snapshot,
            target_dir=target_dir,
            state=state,
            transcript_root=transcript_root,
            base_environment=base_environment,
            checkpoint=checkpoint,
            evidence=evidence,
            held_transcripts=held_transcripts,
        )
    finally:
        for result in held_transcripts:
            try:
                assert_transcript_unchanged(result)
            except (OSError, ValueError) as error:
                cleanup_errors.append(str(error))
            finally:
                close_transcripts(result)
        try:
            if (
                _ownership_identity(os.fstat(descriptor)) != root_identity
                or _ownership_identity(os.stat(transcript_root, follow_symlinks=False))
                != root_identity
            ):
                cleanup_errors.append("suite transcript root changed identity")
        except OSError as error:
            cleanup_errors.append(f"suite transcript root recheck failed: {error}")
        os.close(descriptor)
        if cleanup_errors:
            raise ValueError("; ".join(cleanup_errors))
