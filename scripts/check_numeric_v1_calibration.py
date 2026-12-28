#!/usr/bin/env python3
"""Verify Criterion evidence for the Kotodama Numeric V1 gas weights."""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
from dataclasses import asdict, dataclass, fields
from fractions import Fraction
from pathlib import Path
from typing import Sequence


SCRIPT_DIR = str(Path(__file__).resolve().parent)
if SCRIPT_DIR not in sys.path:
    sys.path.insert(0, SCRIPT_DIR)

import criterion_evidence as criterion


ADD_REPETITIONS = 50_000
SAFETY_MARGIN = 1.25
MAX_WEIGHT = 4.0
REFERENCE_HOST_FORMAT = "iroha.numeric-v1.calibration-host.v2"
REPORT_FORMAT = "iroha.numeric-v1.calibration.v3"
REFERENCE_PROFILE = "reference-m1-ultra"
SLOWEST_SUPPORTED_PROFILE = "slowest-graviton3-c7g-4xlarge"
EXPECTED_HARDWARE_MODEL = "Mac13,2"
EXPECTED_CHIP = "Apple M1 Ultra"
EXPECTED_ARCHITECTURE = "arm64"
EXPECTED_RUNNER_OS = "macOS"
EXPECTED_RUNNER_ARCH = "ARM64"
EXPECTED_LOGICAL_CPUS = "20"
EXPECTED_RUSTC_RELEASE = "1.99.1"
EXPECTED_RUSTC_HOST = "aarch64-apple-darwin"
EXPECTED_RUSTC_COMMIT_HASH = "58cf8f9c35b355199727627d07ae34a4e2846d67"
EXPECTED_RUSTC_COMMIT_DATE = "2026-10-13"
# Exact gas_calibration.rs inputs and numeric_gas.rs formula v6 denominators.
# A sample cannot nominate its own divisor, even within the right family.
NUMERIC_CASES = (
    *(f"checked_add/limbs={n};work={3 * n + 2}" for n in range(1, 9)),
    *(f"checked_multiply/limbs={n};work={n * n + 4 * n}" for n in range(1, 9)),
    *(f"divide_remainder/limbs={n};work={7 * n + 2}" for n in range(1, 9)),
    "entry_control_pipeline/gas=391",
    "wrapping_multiply/limbs=8;source_limbs=16;work=128",
    "decimal_div_round/scale=28;work=68",
    "decimal_div_round_max_adjusted/scale=28;numerator_limbs=11;work=1432",
    "decimal_compare/aligned_limbs=10;work=63",
    "input_envelope_pipeline/minimum;envelope=83;frame=44;gas=187",
    "input_envelope_pipeline/maximum;envelope=147;frame=108;gas=379",
    "output_envelope_pipeline/minimum;envelope=83;frame=44;gas=175",
    "output_envelope_pipeline/maximum;envelope=147;frame=108;gas=395",
)
BENCHMARKS = (
    *(f"ivm-numeric-limb-cal/{case}" for case in NUMERIC_CASES),
    *(f"ivm-gas-cal/{op}" for op in ("ADD", "EMPTY_HARNESS", "MUL", "DIVU")),
)
SAVED_BASELINE = "numeric-v1-release"
_COMMIT = re.compile(r"[0-9a-f]{40}")
_RELEASE_TAG = re.compile(r"[A-Za-z0-9][A-Za-z0-9._-]{0,127}")
_REPOSITORY = re.compile(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+")


class CalibrationError(RuntimeError):
    """Raised when Criterion evidence is missing, malformed, or underpriced."""


@dataclass(frozen=True)
class CalibrationSample:
    """One numeric benchmark normalized to scalar-ADD work."""

    benchmark: str
    denominator: int
    denominator_kind: str
    median_ns: float
    raw_ratio: float
    safety_adjusted_ratio: float
    allowed_ratio: float
    safety_utilization: float


@dataclass(frozen=True)
class CalibrationHostProfile:
    """Pinned host identity for one supported release-calibration tier."""

    hardware_model: str
    chip: str
    architecture: str
    runner_os: str
    runner_arch: str
    logical_cpus: str
    rustc_host: str


CALIBRATION_HOST_PROFILES = {
    REFERENCE_PROFILE: CalibrationHostProfile(
        hardware_model=EXPECTED_HARDWARE_MODEL,
        chip=EXPECTED_CHIP,
        architecture=EXPECTED_ARCHITECTURE,
        runner_os=EXPECTED_RUNNER_OS,
        runner_arch=EXPECTED_RUNNER_ARCH,
        logical_cpus=EXPECTED_LOGICAL_CPUS,
        rustc_host=EXPECTED_RUSTC_HOST,
    ),
    SLOWEST_SUPPORTED_PROFILE: CalibrationHostProfile(
        hardware_model="c7g.4xlarge",
        chip="Neoverse-V1",
        architecture="aarch64",
        runner_os="Linux",
        runner_arch="ARM64",
        logical_cpus="16",
        rustc_host="aarch64-unknown-linux-gnu",
    ),
}


@dataclass(frozen=True)
class ReferenceHostMetadata:
    """Authenticated identity fields required for one calibration tier."""

    format: str
    profile: str
    hardware_model: str
    chip: str
    architecture: str
    runner_os: str
    runner_arch: str
    logical_cpus: str
    runner_name: str
    rustc_release: str
    rustc_host: str
    rustc_commit_hash: str
    rustc_commit_date: str
    source_commit: str
    release_tag: str
    repository: str
    workflow_ref: str
    workflow_repository: str
    workflow_sha: str
    workflow_run_id: str
    workflow_run_attempt: str


def _load_json_object(path: Path, label: str) -> dict[str, object]:
    try:
        payload = criterion.strict_json(path.read_bytes())
    except (OSError, ValueError, RecursionError) as error:
        raise CalibrationError(f"invalid {label} {path}: {error}") from error
    if not isinstance(payload, dict):
        raise CalibrationError(f"{label} must be a JSON object: {path}")
    return payload


def _required_string(payload: dict[str, object], field: str) -> str:
    value = payload.get(field)
    if not isinstance(value, str) or not value:
        raise CalibrationError(
            f"calibration-host metadata field {field!r} must be a non-empty string"
        )
    return value


def load_reference_host_metadata(
    path: Path,
    *,
    expected_profile: str,
    expected_commit: str,
    expected_release_tag: str,
    expected_repository: str,
) -> ReferenceHostMetadata:
    """Load and strictly validate one normative calibration-host record."""

    if _COMMIT.fullmatch(expected_commit) is None:
        raise CalibrationError("expected commit must be a lowercase full Git SHA")
    if _RELEASE_TAG.fullmatch(expected_release_tag) is None:
        raise CalibrationError("expected release tag contains unsupported characters")
    if _REPOSITORY.fullmatch(expected_repository) is None:
        raise CalibrationError("expected repository must have owner/name form")
    try:
        host_profile = CALIBRATION_HOST_PROFILES[expected_profile]
    except KeyError as error:
        raise CalibrationError(
            f"unknown calibration host profile {expected_profile!r}"
        ) from error

    payload = _load_json_object(path, "calibration-host metadata")
    field_names = {field.name for field in fields(ReferenceHostMetadata)}
    unknown = sorted(set(payload) - field_names)
    missing = sorted(field_names - set(payload))
    if unknown or missing:
        details: list[str] = []
        if missing:
            details.append("missing " + ", ".join(missing))
        if unknown:
            details.append("unknown " + ", ".join(unknown))
        raise CalibrationError(
            "calibration-host metadata has an invalid schema: " + "; ".join(details)
        )
    metadata = ReferenceHostMetadata(
        **{field: _required_string(payload, field) for field in sorted(field_names)}
    )

    required_values = {
        "format": REFERENCE_HOST_FORMAT,
        "profile": expected_profile,
        "hardware_model": host_profile.hardware_model,
        "chip": host_profile.chip,
        "architecture": host_profile.architecture,
        "runner_os": host_profile.runner_os,
        "runner_arch": host_profile.runner_arch,
        "logical_cpus": host_profile.logical_cpus,
        "rustc_release": EXPECTED_RUSTC_RELEASE,
        "rustc_host": host_profile.rustc_host,
        "rustc_commit_hash": EXPECTED_RUSTC_COMMIT_HASH,
        "rustc_commit_date": EXPECTED_RUSTC_COMMIT_DATE,
        "source_commit": expected_commit,
        "release_tag": expected_release_tag,
        "repository": expected_repository,
        "workflow_repository": expected_repository,
        "workflow_sha": expected_commit,
    }
    for field, expected in required_values.items():
        actual = getattr(metadata, field)
        if actual != expected:
            raise CalibrationError(
                f"calibration-host metadata {field} mismatch: "
                f"expected {expected!r}, found {actual!r}"
            )
    expected_workflow_prefix = (
        f"{expected_repository}/.github/workflows/numeric_v1_calibration.yml@"
    )
    if not metadata.workflow_ref.startswith(expected_workflow_prefix):
        raise CalibrationError(
            "calibration-host metadata workflow_ref mismatch: expected prefix "
            f"{expected_workflow_prefix!r}, found {metadata.workflow_ref!r}"
        )
    for field in ("workflow_run_id", "workflow_run_attempt"):
        value = getattr(metadata, field)
        if not value.isascii() or not value.isdigit() or int(value) <= 0:
            raise CalibrationError(
                f"calibration-host metadata {field} must be a positive decimal integer"
            )
    return metadata


def _new_estimates(root: Path) -> tuple[dict[str, float], str]:
    """Read each measurement once and hash the same estimates used to price it."""

    if root.is_symlink() or not root.is_dir():
        raise CalibrationError(f"invalid Criterion root: {root}")
    expected = {
        Path(benchmark, slot, name)
        for benchmark in BENCHMARKS
        for slot in ("new", SAVED_BASELINE)
        for name in criterion.CRITERION_FILES
    }
    estimates: dict[str, float] = {}
    samples: set[bytes] = set()
    digest = hashlib.sha256()
    digest.update(b"iroha.numeric-v1.criterion-estimates.v1\0")
    try:
        for path in root.rglob("*"):
            if path.is_symlink() or not (path.is_file() or path.is_dir()):
                raise CalibrationError(f"invalid Criterion path: {path}")
            if path.name in criterion.CRITERION_FILES:
                relative = path.relative_to(root)
                if not path.is_file() or relative not in expected:
                    raise CalibrationError(f"unexpected Criterion measurement: {path}")
                expected.remove(relative)
        if expected:
            raise CalibrationError(f"missing Criterion measurement: {min(expected)}")
        for benchmark in sorted(BENCHMARKS, key=Path):
            files = criterion.read_sample(root, benchmark, "new")
            if files != criterion.read_sample(root, benchmark, SAVED_BASELINE):
                raise CalibrationError(f"saved Criterion baseline differs: {benchmark}")
            if files["sample.json"] in samples:
                raise CalibrationError(f"reused Criterion sample: {benchmark}")
            samples.add(files["sample.json"])
            estimates[benchmark] = criterion.criterion_median(benchmark, files)
            for item in (f"{benchmark}/new/estimates.json".encode(), files["estimates.json"]):
                digest.update(len(item).to_bytes(8, "big"))
                digest.update(item)
    except (OSError, criterion.CriterionError) as error:
        raise CalibrationError(f"invalid Criterion evidence: {error}") from error
    return estimates, digest.hexdigest()


def criterion_estimates_sha256(root: Path) -> str:
    """Hash every verified Criterion estimate consumed by the verifier, including its path."""

    return _new_estimates(root)[1]


def evaluate_calibration(root: Path) -> tuple[float, list[CalibrationSample]]:
    """Load Criterion output and return scalar-ADD latency plus numeric ratios."""

    return _evaluate(_new_estimates(root)[0])


def _evaluate(estimates: dict[str, float]) -> tuple[float, list[CalibrationSample]]:
    try:
        add_median = estimates["ivm-gas-cal/ADD"]
        empty_median = estimates["ivm-gas-cal/EMPTY_HARNESS"]
    except KeyError as error:
        raise CalibrationError(
            "Criterion evidence must contain ivm-gas-cal/ADD and EMPTY_HARNESS"
        ) from error
    # Compare the decimal medians before rounding any normalized ratio.
    # Even a one-ULP excess can round back to the limit after division.
    empty = Fraction(str(empty_median))
    add = (Fraction(str(add_median)) - empty) / ADD_REPETITIONS
    if add <= 0 or float(add) == 0:
        raise CalibrationError("ADD median must exceed EMPTY_HARNESS median")

    ranked: list[tuple[Fraction, CalibrationSample]] = []
    margin = Fraction(str(SAFETY_MARGIN))
    for benchmark, median_ns in estimates.items():
        if not benchmark.startswith("ivm-numeric-limb-cal/"):
            continue
        # _new_estimates iterates only exact, policy-owned benchmark names.
        prefix, value = benchmark.rsplit("=", 1)
        denominator = int(value)
        denominator_kind = "work" if prefix.endswith(";work") else "gas"
        measured = Fraction(str(median_ns))
        # Only the entry benchmark executes a VM program.
        if "/entry_control_pipeline/" in benchmark:
            measured -= empty
            if measured <= 0:
                raise CalibrationError(
                    "numeric entry median must exceed EMPTY_HARNESS median"
                )
        ratio = measured / (denominator * add)
        allowed = MAX_WEIGHT if denominator_kind == "work" else 1.0
        adjusted = ratio * margin
        utilization = adjusted / Fraction(str(allowed))
        try:
            sample = CalibrationSample(
                benchmark=benchmark,
                denominator=denominator,
                denominator_kind=denominator_kind,
                median_ns=float(measured),
                raw_ratio=float(ratio),
                safety_adjusted_ratio=float(adjusted),
                allowed_ratio=allowed,
                safety_utilization=float(utilization),
            )
        except OverflowError as error:
            raise CalibrationError(f"unrepresentable numeric ratio: {benchmark}") from error
        ranked.append((utilization, sample))

    ranked.sort(key=lambda item: item[0], reverse=True)
    worst_ratio, worst = ranked[0]
    if worst_ratio > 1:
        raise CalibrationError(
            "a numeric consensus weight is insufficient after the 25% safety margin: "
            f"{worst.benchmark} exceeds the {worst.allowed_ratio:g} limit"
        )
    return float(add), [sample for _, sample in ranked]


def _parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "criterion_root",
        nargs="?",
        type=Path,
        default=Path("target/criterion"),
        help="Criterion output root (default: target/criterion)",
    )
    parser.add_argument(
        "--host-metadata",
        required=True,
        type=Path,
        help="calibration-host JSON captured by the release workflow",
    )
    parser.add_argument(
        "--host-profile",
        required=True,
        choices=sorted(CALIBRATION_HOST_PROFILES),
        help="pinned release-calibration hardware profile",
    )
    parser.add_argument(
        "--expected-commit",
        required=True,
        help="lowercase full Git SHA being calibrated",
    )
    parser.add_argument(
        "--expected-release-tag",
        required=True,
        help="future release tag associated with the calibration evidence",
    )
    parser.add_argument(
        "--expected-repository",
        required=True,
        help="GitHub repository in owner/name form",
    )
    parser.add_argument(
        "--validate-host-only",
        action="store_true",
        help="validate calibration-host metadata without reading Criterion evidence",
    )
    parser.add_argument(
        "--json-output",
        type=Path,
        help="optional path for the machine-readable verification report",
    )
    return parser


def main(argv: Sequence[str] | None = None) -> int:
    """Validate one calibration directory and print its worst-case ratio."""

    args = _parser().parse_args(argv)
    try:
        metadata = load_reference_host_metadata(
            args.host_metadata,
            expected_profile=args.host_profile,
            expected_commit=args.expected_commit,
            expected_release_tag=args.expected_release_tag,
            expected_repository=args.expected_repository,
        )
        if args.validate_host_only:
            print(
                f"numeric V1 calibration host {metadata.profile} accepted: "
                f"{metadata.chip} ({metadata.hardware_model}), "
                f"rustc {metadata.rustc_release}"
            )
            return 0
        estimates, estimates_sha256 = _new_estimates(args.criterion_root)
        add_ns, samples = _evaluate(estimates)
    except CalibrationError as error:
        if args.json_output is not None:
            args.json_output.parent.mkdir(parents=True, exist_ok=True)
            args.json_output.write_text(
                json.dumps(
                    {
                        "accepted": False,
                        "error": str(error),
                        "format": REPORT_FORMAT,
                    },
                    indent=2,
                    sort_keys=True,
                )
                + "\n",
                encoding="utf-8",
            )
        print(f"numeric V1 calibration rejected: {error}", file=sys.stderr)
        return 1
    report = {
        "accepted": True,
        "format": REPORT_FORMAT,
        "add_repetitions": ADD_REPETITIONS,
        "criterion_estimates_sha256": estimates_sha256,
        "empty_harness_subtracted_from": [
            "scalar_add",
            "entry_control_pipeline",
        ],
        "scalar_add_ns": add_ns,
        "calibration_host": asdict(metadata),
        "safety_margin": SAFETY_MARGIN,
        "maximum_weight": MAX_WEIGHT,
        "worst": asdict(samples[0]),
        "samples": [asdict(sample) for sample in samples],
    }
    encoded = json.dumps(report, indent=2, sort_keys=True) + "\n"
    if args.json_output is not None:
        args.json_output.parent.mkdir(parents=True, exist_ok=True)
        args.json_output.write_text(encoded, encoding="utf-8")
    print(
        "numeric V1 calibration accepted: "
        f"ADD={add_ns:.6f} ns, worst utilization={samples[0].safety_utilization:.6f} "
        f"({samples[0].benchmark})"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
