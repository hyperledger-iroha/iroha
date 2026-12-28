"""Tests for the Numeric V1 Criterion calibration verifier."""

from __future__ import annotations

import hashlib
import importlib.util
import json
import math
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch


ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location(
    "check_numeric_v1_calibration",
    ROOT / "scripts" / "check_numeric_v1_calibration.py",
)
assert SPEC is not None and SPEC.loader is not None
CALIBRATION = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = CALIBRATION
SPEC.loader.exec_module(CALIBRATION)


ADD8 = "ivm-numeric-limb-cal/checked_add/limbs=8;work=26"
MAX_DIVISION = (
    "ivm-numeric-limb-cal/decimal_div_round_max_adjusted/"
    "scale=28;numerator_limbs=11;work=1432"
)
SLOTS = ("new", "numeric-v1-release")


class NumericV1CalibrationTests(unittest.TestCase):
    """Exercise evidence discovery, normalization, and fail-closed limits."""

    def setUp(self) -> None:
        self.temporary = tempfile.TemporaryDirectory()
        self.root = Path(self.temporary.name)
        self.metadata = self.root / "reference-host.json"
        self.step = 0

    def tearDown(self) -> None:
        self.temporary.cleanup()

    def estimate(self, benchmark: str, median: float) -> None:
        """Write the paired raw Criterion outputs with distinct schedules."""

        self.step += 1
        group, function, *value = benchmark.split("/")
        mode = "Linear" if self.step % 2 else "Flat"
        iters = [self.step * (i if mode == "Linear" else 1) for i in range(1, 101)]
        files = {
            "benchmark.json": {
                "group_id": group,
                "function_id": function,
                "value_str": value[0] if value else None,
                "full_id": benchmark,
                "directory_name": benchmark,
            },
            "sample.json": {
                "sampling_mode": mode,
                "iters": iters,
                "times": [n * median for n in iters],
            },
            "estimates.json": {"median": {"point_estimate": median}},
            "tukey.json": [median] * 4,
        }
        for slot in SLOTS:
            directory = self.root / benchmark / slot
            directory.mkdir(parents=True, exist_ok=True)
            for name, data in files.items():
                (directory / name).write_text(json.dumps(data), encoding="utf-8")

    def write_metadata(
        self,
        *,
        profile: str = CALIBRATION.REFERENCE_PROFILE,
        **overrides: object,
    ) -> None:
        """Write a valid calibration-host record with optional adversarial fields."""

        host = CALIBRATION.CALIBRATION_HOST_PROFILES[profile]

        payload: dict[str, object] = {
            "format": CALIBRATION.REFERENCE_HOST_FORMAT,
            "profile": profile,
            "hardware_model": host.hardware_model,
            "chip": host.chip,
            "architecture": host.architecture,
            "runner_os": host.runner_os,
            "runner_arch": host.runner_arch,
            "logical_cpus": host.logical_cpus,
            "runner_name": f"numeric-v1-{profile}-01",
            "rustc_release": CALIBRATION.EXPECTED_RUSTC_RELEASE,
            "rustc_host": host.rustc_host,
            "rustc_commit_hash": CALIBRATION.EXPECTED_RUSTC_COMMIT_HASH,
            "rustc_commit_date": CALIBRATION.EXPECTED_RUSTC_COMMIT_DATE,
            "source_commit": "a" * 40,
            "release_tag": "v1.0.0-rc.1",
            "repository": "hyperledger/iroha",
            "workflow_ref": (
                "hyperledger/iroha/.github/workflows/"
                "numeric_v1_calibration.yml@refs/heads/release"
            ),
            "workflow_repository": "hyperledger/iroha",
            "workflow_sha": "a" * 40,
            "workflow_run_id": "1234",
            "workflow_run_attempt": "1",
        }
        payload.update(overrides)
        self.metadata.write_text(json.dumps(payload), encoding="utf-8")

    def main_arguments(
        self,
        *,
        output: Path | None = None,
        profile: str = CALIBRATION.REFERENCE_PROFILE,
    ) -> list[str]:
        """Return the complete fail-closed verifier command line."""

        arguments = [
            str(self.root),
            "--host-metadata",
            str(self.metadata),
            "--host-profile",
            profile,
            "--expected-commit",
            "a" * 40,
            "--expected-release-tag",
            "v1.0.0-rc.1",
            "--expected-repository",
            "hyperledger/iroha",
        ]
        if output is not None:
            arguments.extend(("--json-output", str(output)))
        return arguments

    def complete_fixture(self, ns_per_work: float = 10.0) -> None:
        """Pin every case independently of the verifier's roster."""

        self.estimate("ivm-gas-cal/EMPTY_HARNESS", 100.0)
        self.estimate("ivm-gas-cal/ADD", 500_100.0)
        self.estimate("ivm-gas-cal/MUL", 1_500_100.0)
        self.estimate("ivm-gas-cal/DIVU", 5_000_100.0)
        for family, weights in (
            ("checked_add", [5, 8, 11, 14, 17, 20, 23, 26]),
            ("checked_multiply", [5, 12, 21, 32, 45, 60, 77, 96]),
            ("divide_remainder", [9, 16, 23, 30, 37, 44, 51, 58]),
        ):
            for width, work in enumerate(weights, 1):
                self.estimate(
                    f"ivm-numeric-limb-cal/{family}/limbs={width};work={work}",
                    ns_per_work * work,
                )
        for case, work in (
            ("wrapping_multiply/limbs=8;source_limbs=16", 128),
            ("decimal_compare/aligned_limbs=10", 63),
            ("decimal_div_round/scale=28", 68),
        ):
            self.estimate(f"ivm-numeric-limb-cal/{case};work={work}", ns_per_work * work)
        self.estimate(MAX_DIVISION, ns_per_work * 1432)
        self.estimate("ivm-numeric-limb-cal/entry_control_pipeline/gas=391", 391 * 8 + 100)
        for direction, low, high in (("input", 187, 379), ("output", 175, 395)):
            for label, frame, gas in (("minimum", 44, low), ("maximum", 108, high)):
                self.estimate(
                    f"ivm-numeric-limb-cal/{direction}_envelope_pipeline/"
                    f"{label};envelope={frame + 39};frame={frame};gas={gas}",
                    gas * 8,
                )

    def test_accepts_safety_adjusted_ratios_at_or_below_four(self) -> None:
        self.complete_fixture()
        self.write_metadata()
        add_ns, samples = CALIBRATION.evaluate_calibration(self.root)
        self.assertEqual(add_ns, 10.0)
        self.assertEqual(len(samples), 33)
        self.assertEqual(samples[0].safety_adjusted_ratio, 1.0)
        self.assertEqual(samples[0].allowed_ratio, 1.0)
        self.assertTrue(
            any(sample.safety_adjusted_ratio == 1.25 for sample in samples)
        )
        output = self.root / "report.json"
        self.assertEqual(CALIBRATION.main(self.main_arguments(output=output)), 0)
        report = json.loads(output.read_text(encoding="utf-8"))
        self.assertTrue(report["accepted"])
        self.assertEqual(report["format"], CALIBRATION.REPORT_FORMAT)
        self.assertEqual(report["calibration_host"]["hardware_model"], "Mac13,2")
        self.assertRegex(report["criterion_estimates_sha256"], r"^[0-9a-f]{64}$")

    def test_exact_safety_ceiling_survives_normalization(self) -> None:
        self.complete_fixture()
        # One ADD takes 10.00004 ns. A single ULP of excess work can disappear
        # if the normalized ratio is rounded before the 25 percent check.
        self.estimate("ivm-gas-cal/ADD", 500_102.0)
        for workload, limit in (
            (ADD8, 832.003328),
            ("ivm-numeric-limb-cal/entry_control_pipeline/gas=391", 3228.012512),
            ("ivm-numeric-limb-cal/input_envelope_pipeline/minimum;envelope=83;frame=44;gas=187",
             1496.005984),
        ):
            with self.subTest(workload=workload):
                # A power-of-two count preserves these exact floating samples.
                self.step = 63
                self.estimate(workload, limit)
                CALIBRATION.evaluate_calibration(self.root)
                self.step = 63
                self.estimate(workload, math.nextafter(limit, math.inf))
                try:
                    with self.assertRaisesRegex(CALIBRATION.CalibrationError, "insufficient"):
                        CALIBRATION.evaluate_calibration(self.root)
                finally:
                    self.step = 63
                    self.estimate(workload, limit)

    def test_rejects_underpriced_or_incomplete_evidence(self) -> None:
        self.complete_fixture(ns_per_work=32.0)
        _, samples = CALIBRATION.evaluate_calibration(self.root)
        self.assertEqual(samples[0].safety_adjusted_ratio, 4.0)
        self.estimate(ADD8, 26 * 32 + 1)
        with self.assertRaisesRegex(CALIBRATION.CalibrationError, "insufficient"):
            CALIBRATION.evaluate_calibration(self.root)

        missing = self.root / "ivm-gas-cal" / "EMPTY_HARNESS" / "new" / "estimates.json"
        missing.unlink()
        with self.assertRaisesRegex(CALIBRATION.CalibrationError, "EMPTY_HARNESS"):
            CALIBRATION.evaluate_calibration(self.root)

    def test_rejects_malformed_estimates_and_undeclared_denominators(self) -> None:
        self.complete_fixture()
        bad = self.root / ADD8 / "new" / "estimates.json"
        bad.write_text("{}", encoding="utf-8")
        with self.assertRaisesRegex(CALIBRATION.CalibrationError, "Criterion"):
            CALIBRATION.evaluate_calibration(self.root)

        self.estimate(ADD8, 260.0)
        self.estimate("ivm-numeric-limb-cal/no-denominator", 1.0)
        with self.assertRaises(CALIBRATION.CalibrationError):
            CALIBRATION.evaluate_calibration(self.root)

    def test_rejects_missing_width_or_control(self) -> None:
        self.complete_fixture()
        for name in (ADD8, "ivm-gas-cal/MUL", "ivm-gas-cal/DIVU"):
            with self.subTest(name=name):
                path = self.root / name / "new" / "estimates.json"
                data = path.read_bytes()
                path.unlink()
                with self.assertRaises(CALIBRATION.CalibrationError):
                    CALIBRATION.evaluate_calibration(self.root)
                path.write_bytes(data)

    def test_rejects_changed_work_and_extra_rows(self) -> None:
        self.complete_fixture()
        path = self.root / ADD8
        renamed = self.root / ADD8.replace("work=26", "work=27")
        path.rename(renamed)
        # Keep the renamed benchmark's metadata and raw samples consistent.
        self.estimate(renamed.relative_to(self.root).as_posix(), 260.0)
        with self.subTest(case="wrong denominator"), self.assertRaises(CALIBRATION.CalibrationError):
            CALIBRATION.evaluate_calibration(self.root)
        renamed.rename(path)
        self.estimate(ADD8, 260.0)
        self.estimate(ADD8 + ";other=1", 260.0)
        with self.assertRaises(CALIBRATION.CalibrationError):
            CALIBRATION.evaluate_calibration(self.root)

    def test_rejects_coercion_and_ambiguous_estimates(self) -> None:
        self.complete_fixture()
        self.estimate(ADD8, 1.0)
        for value in ("true", '"1"', "1e999", "NaN", '0, "point_estimate": 1'):
            with self.subTest(value=value):
                for slot in SLOTS:
                    path = self.root / ADD8 / slot / "estimates.json"
                    path.write_text('{"median":{"point_estimate":' + value + '}}', encoding="utf-8")
                with self.assertRaises(CALIBRATION.CalibrationError):
                    CALIBRATION.evaluate_calibration(self.root)

    def test_rejects_ambiguous_host_metadata(self) -> None:
        self.write_metadata()
        original = self.metadata.read_text(encoding="utf-8")
        self.metadata.write_text('{"chip":"other",' + original[1:], encoding="utf-8")
        self.assertEqual(CALIBRATION.main(self.main_arguments() + ["--validate-host-only"]), 1)

    def test_rejects_incomplete_or_inconsistent_raw_data(self) -> None:
        self.complete_fixture()
        folder = self.root / ADD8
        for label, name, mutate in (
            ("identity", "benchmark.json", lambda d: d.update(full_id=MAX_DIVISION)),
            ("length", "sample.json", lambda d: d["times"].pop()),
            ("boolean", "sample.json", lambda d: d.update(iters=[True] * 100)),
            ("fractional", "sample.json", lambda d: d.update(iters=[0.5] * 100)),
            ("median", "sample.json", lambda d: d.update(times=[1.0] * 100)),
            ("fences", "tukey.json", lambda d: d.pop()),
        ):
            with self.subTest(record=name, reason=label):
                for slot in SLOTS:
                    path = folder / slot / name
                    record = json.loads(path.read_bytes())
                    mutate(record)
                    path.write_text(json.dumps(record), encoding="utf-8")
                with self.assertRaises(CALIBRATION.CalibrationError):
                    CALIBRATION.evaluate_calibration(self.root)
                self.estimate(ADD8, 260.0)
        saved = folder / SLOTS[1] / "sample.json"
        saved.write_bytes(saved.read_bytes() + b" ")
        with self.assertRaises(CALIBRATION.CalibrationError):
            CALIBRATION.evaluate_calibration(self.root)
        saved.unlink()
        with self.assertRaises(CALIBRATION.CalibrationError):
            CALIBRATION.evaluate_calibration(self.root)

    def test_rejects_reused_or_linked_raw_sample(self) -> None:
        self.complete_fixture()
        name = "ivm-numeric-limb-cal/checked_multiply/limbs=1;work=5"
        source = self.root / "ivm-numeric-limb-cal/checked_add/limbs=1;work=5"
        for slot in SLOTS:
            (self.root / name / slot / "sample.json").write_bytes(
                (source / slot / "sample.json").read_bytes()
            )
        with self.subTest(case="copy"), self.assertRaises(CALIBRATION.CalibrationError):
            CALIBRATION.evaluate_calibration(self.root)
        self.estimate(name, 50.0)
        path = self.root / name / "new" / "sample.json"
        target = self.root / name / SLOTS[1] / "sample.json"
        path.unlink()
        path.symlink_to(target)
        with self.assertRaises(CALIBRATION.CalibrationError):
            CALIBRATION.evaluate_calibration(self.root)

    def test_interpolates_median_of_per_iteration_averages(self) -> None:
        self.complete_fixture()
        self.estimate(ADD8, 50.5)
        for slot in SLOTS:
            path = self.root / ADD8 / slot / "sample.json"
            counts = list(range(1, 101))
            path.write_text(
                json.dumps({
                    "sampling_mode": "Linear",
                    "iters": counts,
                    "times": [n * (101 - n) for n in counts],
                }),
                encoding="utf-8",
            )
        _, samples = CALIBRATION.evaluate_calibration(self.root)
        self.assertEqual(next(s.median_ns for s in samples if s.benchmark == ADD8), 50.5)

    def test_report_hashes_the_same_estimates_once(self) -> None:
        self.complete_fixture()
        self.write_metadata()
        digest = hashlib.sha256(b"iroha.numeric-v1.criterion-estimates.v1\0")
        expected = sorted(self.root.rglob("new/estimates.json"))
        for path in expected:
            for item in (path.relative_to(self.root).as_posix().encode(), path.read_bytes()):
                digest.update(len(item).to_bytes(8, "big"))
                digest.update(item)
        reads = []
        open_path = Path.open

        def capture(path: Path, *args, **kwargs):
            if path in expected:
                reads.append(path)
            return open_path(path, *args, **kwargs)

        output = self.root / "report.json"
        with patch.object(Path, "open", capture):
            self.assertEqual(CALIBRATION.main(self.main_arguments(output=output)), 0)
        self.assertEqual(sorted(reads), expected)
        self.assertEqual(
            json.loads(output.read_bytes())["criterion_estimates_sha256"],
            digest.hexdigest(),
        )

    def test_reference_host_metadata_is_mandatory_and_exact(self) -> None:
        self.complete_fixture()
        with self.assertRaisesRegex(CALIBRATION.CalibrationError, "invalid calibration-host"):
            CALIBRATION.load_reference_host_metadata(
                self.metadata,
                expected_profile=CALIBRATION.REFERENCE_PROFILE,
                expected_commit="a" * 40,
                expected_release_tag="v1.0.0-rc.1",
                expected_repository="hyperledger/iroha",
            )

        for field, invalid in (
            ("hardware_model", "Mac14,13"),
            ("chip", "Apple M2 Ultra"),
            ("architecture", "x86_64"),
            ("runner_os", "Linux"),
            ("runner_arch", "X64"),
            ("logical_cpus", "19"),
            ("rustc_release", "1.93.1"),
            ("rustc_host", "x86_64-apple-darwin"),
            ("rustc_commit_hash", "0" * 40),
            ("rustc_commit_date", "2026-02-10"),
            ("source_commit", "b" * 40),
            ("release_tag", "v1.0.1"),
            ("repository", "fork/iroha"),
            ("workflow_repository", "fork/iroha"),
            ("workflow_sha", "b" * 40),
        ):
            with self.subTest(field=field):
                self.write_metadata(**{field: invalid})
                with self.assertRaisesRegex(
                    CALIBRATION.CalibrationError,
                    rf"{field} mismatch",
                ):
                    CALIBRATION.load_reference_host_metadata(
                        self.metadata,
                        expected_profile=CALIBRATION.REFERENCE_PROFILE,
                        expected_commit="a" * 40,
                        expected_release_tag="v1.0.0-rc.1",
                        expected_repository="hyperledger/iroha",
                    )

        self.write_metadata(workflow_ref="fork/other/.github/workflows/build.yml@main")
        with self.assertRaisesRegex(CALIBRATION.CalibrationError, "workflow_ref mismatch"):
            CALIBRATION.load_reference_host_metadata(
                self.metadata,
                expected_profile=CALIBRATION.REFERENCE_PROFILE,
                expected_commit="a" * 40,
                expected_release_tag="v1.0.0-rc.1",
                expected_repository="hyperledger/iroha",
            )

    def test_reference_host_schema_and_run_identity_fail_closed(self) -> None:
        self.write_metadata(unexpected="value")
        with self.assertRaisesRegex(CALIBRATION.CalibrationError, "invalid schema"):
            CALIBRATION.load_reference_host_metadata(
                self.metadata,
                expected_profile=CALIBRATION.REFERENCE_PROFILE,
                expected_commit="a" * 40,
                expected_release_tag="v1.0.0-rc.1",
                expected_repository="hyperledger/iroha",
            )

        self.write_metadata(runner_name="")
        with self.assertRaisesRegex(CALIBRATION.CalibrationError, "non-empty string"):
            CALIBRATION.load_reference_host_metadata(
                self.metadata,
                expected_profile=CALIBRATION.REFERENCE_PROFILE,
                expected_commit="a" * 40,
                expected_release_tag="v1.0.0-rc.1",
                expected_repository="hyperledger/iroha",
            )

        self.write_metadata(workflow_run_attempt="0")
        with self.assertRaisesRegex(CALIBRATION.CalibrationError, "positive decimal"):
            CALIBRATION.load_reference_host_metadata(
                self.metadata,
                expected_profile=CALIBRATION.REFERENCE_PROFILE,
                expected_commit="a" * 40,
                expected_release_tag="v1.0.0-rc.1",
                expected_repository="hyperledger/iroha",
            )

    def test_host_only_mode_does_not_require_criterion_evidence(self) -> None:
        self.write_metadata()
        empty_criterion = self.root / "does-not-exist"
        arguments = self.main_arguments()
        arguments[0] = str(empty_criterion)
        arguments.append("--validate-host-only")
        self.assertEqual(CALIBRATION.main(arguments), 0)

    def test_accepts_only_the_pinned_slowest_supported_tier(self) -> None:
        """The secondary release record must be the exact Graviton3 tier."""

        profile = CALIBRATION.SLOWEST_SUPPORTED_PROFILE
        self.write_metadata(profile=profile)
        metadata = CALIBRATION.load_reference_host_metadata(
            self.metadata,
            expected_profile=profile,
            expected_commit="a" * 40,
            expected_release_tag="v1.0.0-rc.1",
            expected_repository="hyperledger/iroha",
        )
        self.assertEqual(metadata.hardware_model, "c7g.4xlarge")
        self.assertEqual(metadata.chip, "Neoverse-V1")
        self.assertEqual(metadata.logical_cpus, "16")

        self.write_metadata(profile=profile, hardware_model="c7g.2xlarge")
        with self.assertRaisesRegex(
            CALIBRATION.CalibrationError,
            "hardware_model mismatch",
        ):
            CALIBRATION.load_reference_host_metadata(
                self.metadata,
                expected_profile=profile,
                expected_commit="a" * 40,
                expected_release_tag="v1.0.0-rc.1",
                expected_repository="hyperledger/iroha",
            )

    def test_criterion_digest_binds_paths_and_raw_estimates(self) -> None:
        self.complete_fixture()
        before = CALIBRATION.criterion_estimates_sha256(self.root)
        self.estimate(ADD8, 261.0)
        after = CALIBRATION.criterion_estimates_sha256(self.root)
        self.assertNotEqual(before, after)

    def test_rejection_report_records_the_fail_closed_reason(self) -> None:
        self.complete_fixture()
        self.write_metadata(rustc_release="1.92.0")
        output = self.root / "rejected.json"
        self.assertEqual(CALIBRATION.main(self.main_arguments(output=output)), 1)
        report = json.loads(output.read_text(encoding="utf-8"))
        self.assertFalse(report["accepted"])
        self.assertIn("rustc_release mismatch", report["error"])

    def test_release_workflow_keeps_the_reference_and_archive_gates(self) -> None:
        workflow = (ROOT / ".github/workflows/numeric_v1_calibration.yml").read_text(
            encoding="utf-8"
        )
        for required in (
            "workflow_dispatch:",
            "workflow_call:",
            "numeric-v1-release-calibration",
            "apple-m1-ultra",
            "mac13-2",
            "numeric-v1-slowest-supported-tier",
            "aws-graviton3",
            "c7g-4xlarge",
            "CALIBRATION_PROFILE: ${{ matrix.profile }}",
            "toolchain: 1.99.1",
            "GITHUB_REF_PROTECTED",
            "REPOSITORY: ${{ github.repository }}",
            "WORKFLOW_REF: ${{ github.workflow_ref }}",
            "WORKFLOW_REPOSITORY: ${{ github.repository }}",
            "WORKFLOW_SHA: ${{ github.workflow_sha }}",
            "actions/attest-build-provenance@4d101475d8b20a2381f78447822ac1eab6504dd8",
            'gh release upload "$EVIDENCE_RELEASE_TAG"',
            'asset.get("digest")',
        ):
            with self.subTest(required=required):
                self.assertIn(required, workflow)
        for forbidden in (
            "macos-14",
            "retention-days: 90",
            "push:\n    tags:",
            "job.workflow_",
        ):
            with self.subTest(forbidden=forbidden):
                self.assertNotIn(forbidden, workflow)

    def test_envelope_benchmarks_measure_snapshot_and_publication_work(self) -> None:
        """Calibration must cover the transport work named by its denominators."""

        benchmark = (ROOT / "crates/ivm/benches/gas_calibration.rs").read_text(
            encoding="utf-8"
        )
        self.assertIn("let snapshot = envelope.to_vec();", benchmark)
        self.assertIn(".alloc_host_tlv(&envelope)", benchmark)

    def test_maximum_scale_adjusted_division_is_a_required_sample(self) -> None:
        """The release archive must exercise the eleven-limb division bound."""

        self.complete_fixture()
        _, samples = CALIBRATION.evaluate_calibration(self.root)
        self.assertIn(MAX_DIVISION, {sample.benchmark for sample in samples})
        (self.root / MAX_DIVISION / "new" / "estimates.json").unlink()
        with self.assertRaises(CALIBRATION.CalibrationError):
            CALIBRATION.evaluate_calibration(self.root)
        benchmark = (ROOT / "crates/ivm/benches/gas_calibration.rs").read_text(
            encoding="utf-8"
        )
        self.assertIn('"decimal_div_round_max_adjusted"', benchmark)
        self.assertIn("assert_eq!(maximum_adjusted_limbs, 11);", benchmark)

    def test_architecture_parity_can_bind_post_merge_and_release_shas(self) -> None:
        """Cross-architecture evidence must not exist only on pull requests."""

        workflow = (
            ROOT / ".github/workflows/numeric_v1_architecture.yml"
        ).read_text(encoding="utf-8")
        for required in (
            "branches: [main]",
            'tags: ["v*"]',
            "workflow_dispatch:",
            "workflow_call:",
            "ubuntu-latest",
            "ubuntu-24.04-arm",
            "macos-latest",
            "shell: bash",
            "windows-latest",
            "toolchain: 1.99.1",
            "randomized_decimal_arithmetic_matches_independent_rational_reference",
        ):
            with self.subTest(required=required):
                self.assertIn(required, workflow)


if __name__ == "__main__":
    unittest.main()
