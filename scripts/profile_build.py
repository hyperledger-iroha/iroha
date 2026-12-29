#!/usr/bin/env python3
"""Measure reproducible Iroha build scenarios in an isolated target directory.

The profiler never runs ``cargo clean`` and refuses to reuse a non-empty target
directory unless ``--reuse`` is explicit. This keeps performance measurements
from destroying or contaminating a developer's normal Cargo cache.

Reported CPU time excludes the profiler's own ``ps`` sampler children. RSS is
sampled at least once, including when Cargo exits before the first poll.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import resource
import subprocess
import sys
import tempfile
import time
from dataclasses import asdict, dataclass
from pathlib import Path
from typing import Mapping, Sequence


SCENARIOS: dict[str, tuple[str, ...]] = {
    "default": ("build", "--locked", "--timings"),
    "workspace": ("build", "--locked", "--workspace", "--timings"),
    "data-model": (
        "build",
        "--locked",
        "-p",
        "iroha_data_model",
        "--lib",
        "--timings",
    ),
    "daemon": (
        "build",
        "--locked",
        "-p",
        "irohad",
        "--bin",
        "irohad",
        "--timings",
    ),
    "cli": (
        "build",
        "--locked",
        "-p",
        "iroha_cli",
        "--bin",
        "iroha",
        "--timings",
    ),
}

BUILD_ENVIRONMENT_KEYS = frozenset(
    {
        "AR",
        "CC",
        "CARGO_BUILD_JOBS",
        "CARGO_BUILD_RUSTC",
        "CARGO_BUILD_RUSTC_WRAPPER",
        "CARGO_BUILD_RUSTFLAGS",
        "CARGO_BUILD_TARGET",
        "CARGO_ENCODED_RUSTFLAGS",
        "CARGO_INCREMENTAL",
        "CFLAGS",
        "CPPFLAGS",
        "CXX",
        "CXXFLAGS",
        "HOST_AR",
        "HOST_CC",
        "HOST_CFLAGS",
        "HOST_CXX",
        "HOST_CXXFLAGS",
        "MACOSX_DEPLOYMENT_TARGET",
        "RUSTC",
        "RUSTC_WRAPPER",
        "RUSTC_WORKSPACE_WRAPPER",
        "RUSTDOC",
        "RUSTDOCFLAGS",
        "RUSTFLAGS",
        "SOURCE_DATE_EPOCH",
    }
)
BUILD_ENVIRONMENT_PREFIXES = ("CARGO_PROFILE_", "CARGO_TARGET_")
TARGET_SIZE_EXCLUDED_PREFIXES = ("cargo-timings/",)


@dataclass(frozen=True)
class CargoUnitCounts:
    """Cargo compiler-artifact messages split by cache disposition."""

    fresh: int
    rebuilt: int

    @property
    def total(self) -> int:
        """Return all observed Cargo compiler-artifact units."""

        return self.fresh + self.rebuilt


@dataclass(frozen=True)
class ReportContext:
    """Build identity inputs captured immediately before Cargo starts."""

    source: dict[str, object]
    build_environment: dict[str, str]
    platform: str
    machine: str
    rustc: str
    cargo: str


@dataclass(frozen=True)
class Measurement:
    """One completed Cargo invocation and its sampler-adjusted measurements."""

    scenario: str
    command: list[str]
    target_dir: str
    elapsed_seconds: float
    user_cpu_seconds: float
    system_cpu_seconds: float
    peak_process_tree_rss_bytes: int
    target_bytes: int
    cargo_units: CargoUnitCounts
    target_was_empty: bool
    return_code: int


def parse_args(argv: Sequence[str] | None = None) -> argparse.Namespace:
    """Parse command-line arguments."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "scenario",
        choices=sorted(SCENARIOS),
        help="Build surface to measure.",
    )
    parser.add_argument(
        "--target-dir",
        type=Path,
        required=True,
        help="Dedicated Cargo target directory; it is never deleted.",
    )
    parser.add_argument(
        "--jobs",
        type=int,
        help="Explicit Cargo job count; omit to measure Cargo's default jobserver.",
    )
    parser.add_argument(
        "--reuse",
        action="store_true",
        help="Allow a non-empty target directory for warm/no-op measurements.",
    )
    parser.add_argument(
        "--output",
        type=Path,
        help="Write the JSON result to this path instead of stdout.",
    )
    return parser.parse_args(argv)


def validate_target_dir(path: Path, *, reuse: bool) -> Path:
    """Create and validate an isolated target directory without deleting data."""
    resolved = path.resolve()
    if resolved == Path(resolved.anchor):
        raise ValueError("target directory must not be a filesystem root")
    if resolved.exists() and not resolved.is_dir():
        raise ValueError(f"target directory is not a directory: {resolved}")
    if resolved.exists() and any(resolved.iterdir()) and not reuse:
        raise ValueError(
            f"target directory is not empty: {resolved}; pass --reuse for a warm build"
        )
    resolved.mkdir(parents=True, exist_ok=True)
    return resolved


def directory_size(
    path: Path,
    *,
    excluded_prefixes: Sequence[str] = (),
) -> int:
    """Return regular-file bytes below ``path``, excluding relative prefixes."""

    normalized_prefixes = tuple(
        f"{prefix.strip('/')}/" for prefix in excluded_prefixes if prefix.strip("/")
    )

    def excluded(relative: Path, *, directory: bool = False) -> bool:
        rendered = relative.as_posix()
        if directory:
            rendered += "/"
        return any(rendered.startswith(prefix) for prefix in normalized_prefixes)

    total = 0
    for root, directories, files in os.walk(path, followlinks=False):
        root_path = Path(root)
        directories[:] = [
            name
            for name in directories
            if not (root_path / name).is_symlink()
            and not excluded((root_path / name).relative_to(path), directory=True)
        ]
        for name in files:
            candidate = root_path / name
            if not candidate.is_symlink() and not excluded(candidate.relative_to(path)):
                total += candidate.stat().st_size
    return total


def parse_cargo_messages(output: str) -> tuple[CargoUnitCounts, tuple[str, ...]]:
    """Count compiler-artifact JSON messages and retain rendered diagnostics."""

    fresh = 0
    rebuilt = 0
    diagnostics: list[str] = []
    for raw_line in output.splitlines():
        try:
            message = json.loads(raw_line)
        except json.JSONDecodeError:
            continue
        if not isinstance(message, dict):
            continue
        reason = message.get("reason")
        if reason == "compiler-artifact":
            disposition = message.get("fresh")
            if disposition is True:
                fresh += 1
            elif disposition is False:
                rebuilt += 1
        elif reason == "compiler-message":
            diagnostic = message.get("message")
            if isinstance(diagnostic, dict):
                rendered = diagnostic.get("rendered")
                if isinstance(rendered, str) and rendered:
                    diagnostics.append(rendered)
    return CargoUnitCounts(fresh=fresh, rebuilt=rebuilt), tuple(diagnostics)


def build_environment(environment: Mapping[str, str]) -> dict[str, str]:
    """Return a stable allowlist of environment inputs that affect compilation."""

    return {
        key: environment[key]
        for key in sorted(environment)
        if key != "CARGO_TARGET_DIR"
        and (
            key in BUILD_ENVIRONMENT_KEYS
            or any(key.startswith(prefix) for prefix in BUILD_ENVIRONMENT_PREFIXES)
        )
    }


def json_fingerprint(payload: object) -> str:
    """Hash a JSON-compatible value using a canonical representation."""

    encoded = json.dumps(
        payload,
        ensure_ascii=False,
        separators=(",", ":"),
        sort_keys=True,
    ).encode("utf-8")
    return hashlib.sha256(encoded).hexdigest()


def git_state(root: Path) -> dict[str, object]:
    """Return the revision and a content-sensitive fingerprint of local changes."""

    revision = subprocess.run(
        ["git", "rev-parse", "HEAD"],
        cwd=root,
        check=True,
        capture_output=True,
        text=True,
    ).stdout.strip()
    status = subprocess.run(
        ["git", "status", "--porcelain=v1", "-z", "--untracked-files=all"],
        cwd=root,
        check=True,
        capture_output=True,
    ).stdout
    tracked_diff = subprocess.run(
        ["git", "diff", "--binary", "HEAD", "--"],
        cwd=root,
        check=True,
        capture_output=True,
    ).stdout
    untracked = subprocess.run(
        ["git", "ls-files", "--others", "--exclude-standard", "-z"],
        cwd=root,
        check=True,
        capture_output=True,
    ).stdout

    fingerprint = hashlib.sha256()
    fingerprint.update(b"tracked-diff\0")
    fingerprint.update(tracked_diff)
    fingerprint.update(b"untracked\0")
    for raw_path in sorted(path for path in untracked.split(b"\0") if path):
        relative = os.fsdecode(raw_path)
        candidate = root / relative
        fingerprint.update(len(raw_path).to_bytes(8, "big"))
        fingerprint.update(raw_path)
        if candidate.is_symlink():
            fingerprint.update(b"symlink\0")
            fingerprint.update(os.fsencode(os.readlink(candidate)))
        elif candidate.is_file():
            fingerprint.update(b"file\0")
            with candidate.open("rb") as source:
                for chunk in iter(lambda: source.read(1024 * 1024), b""):
                    fingerprint.update(chunk)
        else:
            fingerprint.update(b"other\0")

    return {
        "revision": revision,
        "dirty": bool(status),
        "dirty_fingerprint_sha256": fingerprint.hexdigest(),
    }


def collect_report_context(root: Path) -> ReportContext:
    """Capture source, environment, host, and toolchain identity before a build."""

    rustc = subprocess.run(
        ["rustc", "--version", "--verbose"],
        cwd=root,
        check=True,
        capture_output=True,
        text=True,
    ).stdout.strip()
    cargo = subprocess.run(
        ["cargo", "--version", "--verbose"],
        cwd=root,
        check=True,
        capture_output=True,
        text=True,
    ).stdout.strip()
    return ReportContext(
        source=git_state(root),
        build_environment=build_environment(os.environ),
        platform=platform.platform(),
        machine=platform.machine(),
        rustc=rustc,
        cargo=cargo,
    )


def parse_process_table(output: str) -> dict[int, tuple[int, int]]:
    """Parse portable ``ps`` PID, parent PID, and RSS-kibibyte output."""
    processes: dict[int, tuple[int, int]] = {}
    for raw_line in output.splitlines():
        fields = raw_line.split()
        if len(fields) != 3:
            continue
        try:
            pid, parent_pid, rss_kib = (int(field) for field in fields)
        except ValueError:
            continue
        processes[pid] = (parent_pid, rss_kib * 1024)
    return processes


def process_tree_rss_bytes(root_pid: int) -> int:
    """Return aggregate resident bytes for a process and all descendants."""
    output = subprocess.run(
        ["ps", "-axo", "pid=,ppid=,rss="],
        check=True,
        capture_output=True,
        text=True,
    ).stdout
    processes = parse_process_table(output)
    descendants = {root_pid}
    changed = True
    while changed:
        changed = False
        for pid, (parent_pid, _rss) in processes.items():
            if parent_pid in descendants and pid not in descendants:
                descendants.add(pid)
                changed = True
    return sum(processes.get(pid, (0, 0))[1] for pid in descendants)


def _child_cpu_seconds() -> tuple[float, float]:
    """Return cumulative user and system CPU for reaped child processes."""
    usage = resource.getrusage(resource.RUSAGE_CHILDREN)
    return usage.ru_utime, usage.ru_stime


def measure(
    root: Path,
    scenario: str,
    target_dir: Path,
    jobs: int | None,
) -> Measurement:
    """Run and measure one Cargo scenario."""
    command = ["cargo", *SCENARIOS[scenario]]
    if jobs is not None:
        if jobs <= 0:
            raise ValueError("--jobs must be greater than zero")
        command.extend(("--jobs", str(jobs)))
    command.extend(("--message-format", "json-render-diagnostics"))

    environment = os.environ.copy()
    environment["CARGO_TARGET_DIR"] = str(target_dir)
    target_was_empty = not any(target_dir.iterdir())
    before_user_cpu, before_system_cpu = _child_cpu_seconds()
    started = time.monotonic()
    with tempfile.TemporaryFile(mode="w+", encoding="utf-8") as cargo_output:
        process = subprocess.Popen(
            command,
            cwd=root,
            env=environment,
            stdout=cargo_output,
        )
        peak_process_tree_rss = 0
        sampler_user_cpu = 0.0
        sampler_system_cpu = 0.0
        while True:
            sampler_before_user, sampler_before_system = _child_cpu_seconds()
            try:
                peak_process_tree_rss = max(
                    peak_process_tree_rss,
                    process_tree_rss_bytes(process.pid),
                )
            except (OSError, subprocess.SubprocessError):
                # Resource sampling must never terminate the build being measured.
                pass
            finally:
                sampler_after_user, sampler_after_system = _child_cpu_seconds()
                sampler_user_cpu += max(
                    0.0, sampler_after_user - sampler_before_user
                )
                sampler_system_cpu += max(
                    0.0, sampler_after_system - sampler_before_system
                )
            if process.poll() is not None:
                break
            time.sleep(0.25)
        return_code = process.wait()
        cargo_output.seek(0)
        cargo_units, diagnostics = parse_cargo_messages(cargo_output.read())
    if return_code != 0:
        for diagnostic in diagnostics:
            sys.stderr.write(diagnostic)
    elapsed = time.monotonic() - started
    after_user_cpu, after_system_cpu = _child_cpu_seconds()

    return Measurement(
        scenario=scenario,
        command=command,
        target_dir=str(target_dir),
        elapsed_seconds=elapsed,
        user_cpu_seconds=max(
            0.0, after_user_cpu - before_user_cpu - sampler_user_cpu
        ),
        system_cpu_seconds=max(
            0.0, after_system_cpu - before_system_cpu - sampler_system_cpu
        ),
        peak_process_tree_rss_bytes=peak_process_tree_rss,
        target_bytes=directory_size(
            target_dir,
            excluded_prefixes=TARGET_SIZE_EXCLUDED_PREFIXES,
        ),
        cargo_units=cargo_units,
        target_was_empty=target_was_empty,
        return_code=return_code,
    )


def render_report(
    root: Path,
    measurement: Measurement,
    *,
    context: ReportContext | None = None,
) -> dict[str, object]:
    """Add reproducibility metadata to a measurement."""
    if context is None:
        context = collect_report_context(root)
    measurement_payload = asdict(measurement)
    measurement_payload["cargo_units"]["total"] = measurement.cargo_units.total
    fingerprint_inputs = {
        "cargo": context.cargo,
        "command": measurement.command,
        "environment": context.build_environment,
        "machine": context.machine,
        "platform": context.platform,
        "rustc": context.rustc,
        "source": context.source,
    }
    return {
        "schema_version": 2,
        "git_revision": context.source["revision"],
        "git_dirty": context.source["dirty"],
        "git_dirty_fingerprint_sha256": context.source[
            "dirty_fingerprint_sha256"
        ],
        "build_environment": context.build_environment,
        "build_environment_fingerprint_sha256": json_fingerprint(
            context.build_environment
        ),
        "build_fingerprint_sha256": json_fingerprint(fingerprint_inputs),
        "platform": context.platform,
        "machine": context.machine,
        "rustc": context.rustc,
        "cargo": context.cargo,
        "measurement_method": {
            "cargo_units": "Cargo compiler-artifact JSON messages grouped by fresh",
            "cpu_seconds": "reaped Cargo child CPU excluding profiler samplers",
            "elapsed_seconds": "monotonic wall clock",
            "peak_process_tree_rss_bytes": "Cargo process-tree RSS sampled every 250 ms",
            "target_bytes": "regular non-symlink files excluding cargo-timings/",
        },
        "measurement": measurement_payload,
    }


def main(argv: Sequence[str] | None = None) -> int:
    """Run the selected measurement and emit its JSON report."""
    args = parse_args(argv)
    root = Path(__file__).resolve().parents[1]
    try:
        target_dir = validate_target_dir(args.target_dir, reuse=args.reuse)
        context = collect_report_context(root)
        measurement = measure(root, args.scenario, target_dir, args.jobs)
        report = render_report(root, measurement, context=context)
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(f"ERROR: build profiling failed: {error}", file=sys.stderr)
        return 2

    rendered = json.dumps(report, indent=2, sort_keys=True) + "\n"
    if args.output is None:
        sys.stdout.write(rendered)
    else:
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(rendered, encoding="utf-8")
        print(f"wrote build profile to {args.output}")
    return measurement.return_code


if __name__ == "__main__":
    raise SystemExit(main())
