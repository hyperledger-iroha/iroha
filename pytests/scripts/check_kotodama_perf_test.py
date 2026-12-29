"""Tests for the strict Kotodama Criterion regression gate."""

from __future__ import annotations

import contextlib
import hashlib
import importlib.util
import io
import json
import math
import os
import re
import runpy
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock


ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location(
    "check_kotodama_perf", ROOT / "scripts" / "check_kotodama_perf.py"
)
assert SPEC is not None and SPEC.loader is not None
PERF = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = PERF
SPEC.loader.exec_module(PERF)

EXPECTED_DECIMAL_BENCHMARKS = {
    "kotodama_decimal_add",
    "kotodama_decimal_sub",
    "kotodama_decimal_mul",
    "kotodama_decimal_div_exact",
    "kotodama_decimal_div_round_floor",
    "kotodama_decimal_div_round_ceil",
    "kotodama_decimal_div_round_nearest_even",
}
EXPECTED_RUNTIME_PHASE_BENCHMARKS = {
    "kotodama_runtime_phase_prepare_validate_predecode",
    "kotodama_runtime_phase_argument_decode",
    "kotodama_runtime_phase_load_prepared",
    "kotodama_runtime_phase_dirty_reset",
    "kotodama_runtime_phase_execute_prepared",
}
EXPECTED_INTERFACE_PHASE_BENCHMARKS = {
    "kotodama_phase_interface_summary",
}
EXPECTED_SOURCE_BOUND_BENCHMARKS = (
    EXPECTED_DECIMAL_BENCHMARKS
    | EXPECTED_INTERFACE_PHASE_BENCHMARKS
    | EXPECTED_RUNTIME_PHASE_BENCHMARKS
)


def write_estimate(path: Path, median: float) -> None:
    name = path.parents[1].name
    step = 2 if path.parent.name == "base" else 3
    record = {
        "benchmark.json": {
            "group_id": name,
            "function_id": None,
            "value_str": None,
            "full_id": name,
            "directory_name": name,
        },
        "sample.json": {
            "sampling_mode": "Flat",
            "iters": [step] * 100,
            "times": [median * step] * 100,
        },
        "estimates.json": {"median": {"point_estimate": median}},
        "tukey.json": [median] * 4,
    }
    # Model Criterion's named snapshot in addition to its current output.
    destinations = [path.parent]
    if path.parent.name == "new":
        destinations.append(path.parents[1] / "candidate")
    for folder in destinations:
        folder.mkdir(parents=True, exist_ok=True)
        for filename, payload in record.items():
            (folder / filename).write_text(json.dumps(payload), encoding="utf-8")


def populate(root: Path, sample: str, multiplier: float = 1.0) -> None:
    for index, name in enumerate(PERF.REPRESENTATIVE_BENCHMARKS, start=1):
        write_estimate(
            root / name / sample / "estimates.json", index * 1000.0 * multiplier
        )


class KotodamaPerfGateTests(unittest.TestCase):
    """Exercise baseline capture, strict coverage, and the 5% ceiling."""

    def setUp(self) -> None:
        self.temporary = tempfile.TemporaryDirectory()
        self.root = Path(self.temporary.name)

    def tearDown(self) -> None:
        self.temporary.cleanup()

    def run_gate(self) -> int:
        """Run sample checks with the provenance boundary mocked as satisfied."""

        baseline = self.root / "baseline"
        with mock.patch.object(
            PERF, "validate_baseline_provenance"
        ) as validate:
            result = PERF.main(
                [
                    "--criterion-dir",
                    str(self.root),
                    "--baseline-root",
                    str(baseline),
                ]
            )
        validate.assert_called_once_with(baseline)
        return result

    def test_gate_accepts_five_percent_and_rejects_more(self) -> None:
        populate(self.root, "base")
        populate(self.root, "new", 1.05)
        self.assertEqual(self.run_gate(), 0)

        populate(self.root, "new", 1.051)
        self.assertEqual(self.run_gate(), 1)

    def test_boundaries_reject_the_next_representable_slowdown(self) -> None:
        for threshold, allowed in ((0.05, 105.0), (0.0, 100.0)):
            with self.subTest(threshold=threshold):
                PERF.enforce([PERF.Comparison("bench", 100.0, allowed)], threshold)
                slower = math.nextafter(allowed, math.inf)
                with self.assertRaises(PERF.GateError):
                    PERF.enforce([PERF.Comparison("bench", 100.0, slower)], threshold)
        with self.assertRaises(PERF.GateError):
            PERF.enforce_list_sugar({
                PERF.LIST_SUGAR_BENCHMARK: math.nextafter(100.0, math.inf),
                PERF.LIST_MANUAL_BENCHMARK: 100.0,
            })

    def test_gate_binds_raw_samples_and_saved_candidate(self) -> None:
        populate(self.root, "base")
        populate(self.root, "new")
        name = PERF.REGRESSION_BENCHMARKS[0]
        damaged = {
            "sample.json": b'{"sampling_mode":"Flat","iters":[1],"times":[1]}',
            "benchmark.json": b'{"full_id":"another_workload"}',
            "tukey.json": b'[0,3,2,4]',
            "estimates.json": b'{"median":{"point_estimate":9999,"point_estimate":1000}}',
        }
        for slot in ("base", "new", "candidate"):
            for filename, value in damaged.items():
                path = self.root / name / slot / filename
                old = path.read_bytes()
                with self.subTest(slot=slot, filename=filename):
                    try:
                        path.write_bytes(value)
                        with contextlib.redirect_stdout(io.StringIO()):
                            self.assertEqual(self.run_gate(), 1)
                    finally:
                        path.write_bytes(old)
        for slot in ("candidate", "new"):
            path = self.root / name / slot / "sample.json"
            sample = json.loads(path.read_bytes())
            sample["times"] = [9999] * 100
            path.write_text(json.dumps(sample))
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(self.run_gate(), 1)

    def test_gate_rejects_equivalent_replacement_between_check_and_receipt(self) -> None:
        populate(self.root, "base")
        populate(self.root, "new")
        report = self.root / "report.json"
        revision = "c" * 40

        def replace_samples(*_args: object) -> tuple[str, str]:
            # Preserve both reported medians and the copy equality. Only the
            # actual measured bytes and thus the evidence digest change.
            for slot in ("candidate", "new"):
                path = self.root / PERF.REGRESSION_BENCHMARKS[0] / slot / "estimates.json"
                with path.open("ab") as stream:
                    stream.write(b" ")
            return revision, PERF.CANDIDATE_CARGO_LOCK_SHA256

        with (
            mock.patch.object(PERF, "validate_baseline_provenance"),
            mock.patch.object(PERF, "validate_candidate_provenance",
                              side_effect=replace_samples) as checked,
            contextlib.redirect_stdout(io.StringIO()),
        ):
            rc = PERF.main([
                "--criterion-dir", str(self.root),
                "--baseline-root", str(self.root / "baseline"),
                "--candidate-root", str(self.root / "current"),
                "--expected-candidate-commit", revision,
                "--json-output", str(report),
            ])
        checked.assert_called_once()
        self.assertEqual(rc, 1)
        self.assertFalse(report.exists())

    def test_criterion_estimates_reject_ambiguous_numbers(self) -> None:
        path = self.root / "estimates.json"
        for data in (
            b'{"median":{"point_estimate":1,"point_estimate":2}}',
            b'{"median":{"point_estimate":2},"other":NaN}',
            b'{"median":{"point_estimate":' + b'9' * 400 + b'}}',
            b'{"median":{"point_estimate":1},"other":"\xff"}',
        ):
            with self.subTest(data=data):
                path.write_bytes(data)
                with self.assertRaises(PERF.GateError):
                    PERF.read_criterion_median(path)

    def test_gate_fails_closed_on_missing_or_invalid_samples(self) -> None:
        populate(self.root, "base")
        populate(self.root, "new")
        missing = (
            self.root
            / PERF.REPRESENTATIVE_BENCHMARKS[0]
            / "new"
            / "estimates.json"
        )
        missing.unlink()
        self.assertEqual(self.run_gate(), 1)

        write_estimate(missing, float("nan"))
        self.assertEqual(self.run_gate(), 1)

    def test_portable_and_self_baseline_cli_paths_are_rejected(self) -> None:
        common = ["--baseline-root", str(self.root / "baseline")]
        for option in ("--baseline", "--write-baseline"):
            with self.subTest(option=option):
                with (
                    contextlib.redirect_stderr(io.StringIO()),
                    self.assertRaises(SystemExit),
                ):
                    PERF.parse_args([*common, option, str(self.root / "baseline.json")])
        self.assertFalse(hasattr(PERF, "read_baseline"))
        self.assertFalse(hasattr(PERF, "write_baseline"))

    def test_threshold_cannot_be_loosened(self) -> None:
        comparisons = [PERF.Comparison("bench", 100.0, 100.0)]
        with self.assertRaisesRegex(PERF.GateError, "cannot be loosened"):
            PERF.enforce(comparisons, 0.051)

    def test_gate_fails_before_comparison_when_lock_policy_is_unset(self) -> None:
        populate(self.root, "base")
        populate(self.root, "new")
        stdout = io.StringIO()
        stderr = io.StringIO()
        self.assertEqual(
            "0ddb3f3938cf32035371317100674cd1601c3cb41232237f7a7d28b3aeab6222",
            PERF.BASELINE_CARGO_LOCK_SHA256,
        )
        with (
            mock.patch.object(PERF, "BASELINE_CARGO_LOCK_SHA256", None),
            contextlib.redirect_stdout(stdout),
            contextlib.redirect_stderr(stderr),
        ):
            result = PERF.main(
                [
                    "--criterion-dir",
                    str(self.root),
                    "--baseline-root",
                    str(self.root / "baseline"),
                ]
            )
        self.assertEqual(result, 1)
        self.assertIn(
            "authenticated baseline Cargo.lock provenance is unavailable",
            stderr.getvalue(),
        )
        self.assertNotIn("benchmark | baseline ns", stdout.getvalue())
        self.assertNotIn("within the 5% V1 budget", stdout.getvalue())

    def test_baseline_provenance_rejects_identity_and_source_drift(
        self,
    ) -> None:
        baseline = self.root / "baseline"
        baseline.mkdir()
        lock = baseline / "Cargo.lock"
        lock.write_bytes(b"authenticated baseline lock fixture\n")
        lock_digest = hashlib.sha256(lock.read_bytes()).hexdigest()
        candidates = (self.root / "candidate.rs",)

        with mock.patch.object(
            PERF, "BASELINE_CARGO_LOCK_SHA256", "0" * 63
        ):
            with self.assertRaisesRegex(PERF.GateError, "lowercase 64-hex"):
                PERF.validate_baseline_provenance(baseline, candidates)

        with (
            mock.patch.object(
                PERF, "BASELINE_CARGO_LOCK_SHA256", lock_digest
            ),
            mock.patch.object(PERF, "_git_head", return_value="f" * 40),
        ):
            with self.assertRaisesRegex(PERF.GateError, "revision mismatch"):
                PERF.validate_baseline_provenance(baseline, candidates)

        with (
            mock.patch.object(
                PERF, "BASELINE_CARGO_LOCK_SHA256", lock_digest
            ),
            mock.patch.object(
                PERF, "_git_head", return_value=PERF.BASELINE_SHA
            ),
            mock.patch.object(
                PERF,
                "_require_git_paths_clean",
                side_effect=PERF.GateError("source drift"),
            ),
        ):
            with self.assertRaisesRegex(PERF.GateError, "source drift"):
                PERF.validate_baseline_provenance(baseline, candidates)

        with (
            mock.patch.object(
                PERF, "BASELINE_CARGO_LOCK_SHA256", "1" * 64
            ),
            mock.patch.object(
                PERF, "_git_head", return_value=PERF.BASELINE_SHA
            ),
            mock.patch.object(PERF, "_require_git_paths_clean"),
        ):
            with self.assertRaisesRegex(PERF.GateError, "digest mismatch"):
                PERF.validate_baseline_provenance(baseline, candidates)

        inventory = mock.Mock()
        with (
            mock.patch.object(
                PERF, "BASELINE_CARGO_LOCK_SHA256", lock_digest
            ),
            mock.patch.object(
                PERF, "_git_head", return_value=PERF.BASELINE_SHA
            ),
            mock.patch.object(PERF, "_require_git_paths_clean") as clean,
            mock.patch.object(
                PERF, "validate_revision_inventories", inventory
            ),
        ):
            PERF.validate_baseline_provenance(baseline, candidates)
        clean.assert_called_once_with(baseline.resolve(), ())
        inventory.assert_called_once_with(
            base_sources=tuple(
                baseline.resolve() / relative
                for relative in PERF.BENCHMARK_SOURCE_PATHS
            ),
            candidate_sources=candidates,
        )

    def test_baseline_provenance_rejects_missing_or_symlink_lock(self) -> None:
        baseline = self.root / "baseline"
        baseline.mkdir()
        expected = hashlib.sha256(b"lock").hexdigest()
        shared_patches = (
            mock.patch.object(
                PERF, "BASELINE_CARGO_LOCK_SHA256", expected
            ),
            mock.patch.object(
                PERF, "_git_head", return_value=PERF.BASELINE_SHA
            ),
            mock.patch.object(PERF, "_require_git_paths_clean"),
        )
        with (
            shared_patches[0],
            shared_patches[1],
            shared_patches[2],
        ):
            with self.assertRaisesRegex(PERF.GateError, "regular, non-symlink"):
                PERF.validate_baseline_provenance(baseline)

        target = self.root / "archived.lock"
        target.write_bytes(b"lock")
        try:
            (baseline / "Cargo.lock").symlink_to(target)
        except OSError as error:
            self.skipTest(f"symlinks unavailable: {error}")
        with (
            mock.patch.object(
                PERF, "BASELINE_CARGO_LOCK_SHA256", expected
            ),
            mock.patch.object(
                PERF, "_git_head", return_value=PERF.BASELINE_SHA
            ),
            mock.patch.object(PERF, "_require_git_paths_clean"),
        ):
            with self.assertRaisesRegex(PERF.GateError, "regular, non-symlink"):
                PERF.validate_baseline_provenance(baseline)

    def test_list_sugar_must_not_be_slower_than_the_manual_loop(self) -> None:
        samples = {
            PERF.LIST_SUGAR_BENCHMARK: 100.0,
            PERF.LIST_MANUAL_BENCHMARK: 100.0,
        }
        PERF.enforce_list_sugar(samples)

        samples[PERF.LIST_SUGAR_BENCHMARK] = 100.1
        with self.assertRaisesRegex(PERF.GateError, "manual-loop baseline"):
            PERF.enforce_list_sugar(samples)

        samples[PERF.LIST_SUGAR_BENCHMARK] = 99.9
        PERF.enforce_list_sugar(samples)

    def test_v1_list_numeric_runtime_phase_and_typed_query_samples_are_required(self) -> None:
        required = {
            PERF.LIST_SUGAR_BENCHMARK,
            PERF.LIST_MANUAL_BENCHMARK,
            "kotodama_list_get_64",
            "kotodama_quantity_add",
            "kotodama_quantity_mul_decimal",
            "kotodama_quantity_div_decimal_exact",
            "kotodama_quantity_div_round_nearest_even",
            *EXPECTED_DECIMAL_BENCHMARKS,
            *EXPECTED_INTERFACE_PHASE_BENCHMARKS,
            "typed_core_query_accounts_page_64",
            "typed_core_query_assets_page_64",
            "typed_core_query_asset_definitions_page_64",
            "typed_core_query_domains_page_64",
            "typed_core_query_nfts_page_64",
            *EXPECTED_RUNTIME_PHASE_BENCHMARKS,
        }
        self.assertLessEqual(required, set(PERF.REPRESENTATIVE_BENCHMARKS))
        self.assertLessEqual(required, set(PERF.REGRESSION_BENCHMARKS))
        self.assertEqual(
            set(PERF.REPRESENTATIVE_BENCHMARKS),
            set(PERF.REGRESSION_BENCHMARKS),
        )
        self.assertEqual(46, len(PERF.REGRESSION_BENCHMARKS))
        self.assertEqual(
            set(PERF.REGRESSION_BENCHMARKS),
            set(PERF.BASELINE_TIMED_BODY_SHA256),
        )
        self.assertEqual(
            "fc09b635df385d0488067f09baaa92a8d16fa124",
            PERF.BASELINE_SHA,
        )

        populate(self.root, "base")
        populate(self.root, "new")
        for name in required:
            with self.subTest(name=name):
                sample = self.root / name / "new" / "estimates.json"
                median = PERF.read_criterion_median(sample)
                sample.unlink()
                self.assertEqual(self.run_gate(), 1)
                write_estimate(sample, median)

    def test_source_bound_benchmark_source_and_policy_cannot_drift(self) -> None:
        self.assertEqual(
            EXPECTED_DECIMAL_BENCHMARKS, set(PERF.DECIMAL_BENCHMARKS)
        )
        self.assertEqual(
            EXPECTED_RUNTIME_PHASE_BENCHMARKS,
            set(PERF.RUNTIME_PHASE_BENCHMARKS),
        )
        self.assertEqual(
            EXPECTED_INTERFACE_PHASE_BENCHMARKS,
            set(PERF.INTERFACE_PHASE_BENCHMARKS),
        )
        self.assertEqual(
            EXPECTED_SOURCE_BOUND_BENCHMARKS,
            set(PERF.SOURCE_BOUND_BENCHMARKS),
        )
        PERF.validate_benchmark_policy()

        source = PERF.IVM_BENCHMARK_SOURCE.read_text(encoding="utf-8")
        removed = self.root / "missing_decimal.rs"
        removed.write_text(
            source.replace(
                '"kotodama_decimal_add"', '"untracked_decimal_add"', 1
            ),
            encoding="utf-8",
        )
        with self.assertRaisesRegex(
            PERF.GateError, "missing: kotodama_decimal_add"
        ):
            PERF.validate_benchmark_policy(
                (removed, *PERF.BENCHMARK_SOURCES[1:])
            )

        added = self.root / "extra_decimal.rs"
        added.write_text(
            source + '\nconst _: &str = "kotodama_decimal_pow";\n',
            encoding="utf-8",
        )
        with self.assertRaisesRegex(
            PERF.GateError, "missing from policy: kotodama_decimal_pow"
        ):
            PERF.validate_benchmark_policy((added, *PERF.BENCHMARK_SOURCES[1:]))

    def test_semantic_identity_keeps_its_comparable_workload(self) -> None:
        source = PERF.IVM_BENCHMARK_SOURCE.read_text(encoding="utf-8")

        def benchmark_block(name: str) -> str:
            marker = f'c.bench_function("{name}"'
            start = source.index(marker)
            end = source.find("c.bench_function(", start + len(marker))
            return source[start:] if end < 0 else source[start:end]

        semantic = benchmark_block("kotodama_phase_semantic")
        self.assertIn("resolved.clone()", semantic)
        self.assertIn(".type_effect()", semantic)
        self.assertNotIn("resolve_function_signatures", semantic)

        interface = benchmark_block("kotodama_phase_interface_summary")
        self.assertIn("SemanticContext::new()", interface)
        self.assertIn("resolve_function_signatures", interface)
        self.assertNotIn(".type_effect()", interface)

    def test_timed_iterator_ignores_nested_and_quoted_separators(self) -> None:
        body = '|x| { let y = f(x, [1, 2]); g(y, br##"),]"##) }'
        setup = '|| (r#"a,b)"#, /* a /* ) */ , */ vec![1, 2])'
        call = f"b.iter_batched({setup}, {body}, BatchSize::SmallInput,)"
        self.assertEqual(PERF._criterion_timed_closure(call, "base", "test"), body)
        with self.assertRaisesRegex(PERF.GateError, "timed closure is missing"):
            PERF._criterion_timed_closure(f"b.iter_batched({setup})", "base", "test")
        # An invalid later argument must fail even when the timed closure is complete.
        with self.assertRaisesRegex(PERF.GateError, "mismatched delimiters"):
            PERF._criterion_timed_closure("b.iter(|| run(), [1})", "base", "test")

    def test_statement_ends_only_on_an_unquoted_top_level_semicolon(self) -> None:
        marker = "let values = "
        statement = marker + 'map(|x| { let y = ";"; // );\n f(y, x) });'
        self.assertEqual(
            PERF._rust_statement_from_marker(statement + " x;", marker, "base", "test"),
            " ".join(statement.split()),
        )
        with self.assertRaisesRegex(PERF.GateError, "statement is unterminated"):
            PERF._rust_statement_from_marker(statement[:-1], marker, "base", "test")
        with self.assertRaisesRegex(PERF.GateError, "statement is malformed"):
            PERF._rust_statement_from_marker(marker + "f([);", marker, "base", "test")

    def test_all_comparable_workload_classes_reject_timed_body_drift(self) -> None:
        def mutate_after(
            source: str, anchor: str, old: str, new: str
        ) -> str:
            anchor_index = source.index(anchor)
            old_index = source.find(old, anchor_index)
            self.assertGreaterEqual(old_index, 0, f"{old!r} after {anchor!r}")
            return source[:old_index] + new + source[old_index + len(old) :]

        mutations = (
            (
                "parse",
                0,
                '"kotodama_phase_parse"',
                ".parse()",
                ".resolve()",
            ),
            (
                "semantic",
                0,
                '"kotodama_phase_semantic"',
                ".type_effect()",
                ".lower_ir()",
            ),
            (
                "lowering",
                0,
                '"kotodama_phase_ir_lower"',
                ".lower_ir()",
                ".construct_ssa()",
            ),
            (
                "list-native",
                0,
                '"kotodama_list_get_64"',
                "get_words(&vm, handle, layout, 62)",
                "get_words(&vm, handle, layout, 61)",
            ),
            (
                "list-sugar",
                0,
                '"kotodama_list_comprehension_runtime_64"',
                "sugar_vm.register(10)",
                "sugar_vm.register(11)",
            ),
            (
                "quantity-direct",
                0,
                '"kotodama_quantity_add"',
                ".checked_add(&add_rhs)",
                ".checked_sub(&add_rhs)",
            ),
            (
                "quantity-shared",
                0,
                '"kotodama_quantity_div_round_floor"',
                ".try_div_decimal_round(",
                ".try_div_decimal_exact(",
            ),
            (
                "quantity-mode-binding",
                0,
                '"kotodama_quantity_div_round_floor"',
                "RoundingMode::Floor",
                "RoundingMode::Ceil",
            ),
            (
                "typed-query",
                2,
                PERF.TYPED_QUERY_BENCHMARK_MARKER,
                "host.reset_core_query_page_metrics();",
                "std::hint::black_box(0); host.reset_core_query_page_metrics();",
            ),
            (
                "typed-query-family-binding",
                2,
                '"typed_core_query_accounts_page_64"',
                "CoreQueryEntityTagV1::Account",
                "CoreQueryEntityTagV1::Domain",
            ),
            (
                "ivm-runtime",
                0,
                '"kotodama_runtime_warm_add"',
                "std::hint::black_box(vm.register(10));",
                "std::hint::black_box(vm.register(11));",
            ),
            (
                "core-runtime",
                1,
                '"kotodama_core_runtime_warm_add"',
                "std::hint::black_box(runtime.register(10));",
                "std::hint::black_box(runtime.register(11));",
            ),
        )

        for label, source_index, anchor, old, new in mutations:
            with self.subTest(workload_class=label):
                sources = list(PERF.BENCHMARK_SOURCES)
                original = sources[source_index].read_text(encoding="utf-8")
                mutated = self.root / f"{label}.rs"
                mutated.write_text(
                    mutate_after(original, anchor, old, new),
                    encoding="utf-8",
                )
                sources[source_index] = mutated
                with self.assertRaisesRegex(
                    PERF.GateError, "comparable timed-body drift"
                ):
                    PERF.validate_benchmark_policy(tuple(sources))

    def test_timed_body_policy_rejects_missing_or_unpinned_coverage(self) -> None:
        PERF.validate_benchmark_policy()
        self.assertEqual(
            set(PERF.REGRESSION_BENCHMARKS),
            set(PERF._benchmark_timed_bodies(PERF.BENCHMARK_SOURCES, "candidate")),
        )

        missing = dict(PERF.BASELINE_TIMED_BODY_SHA256)
        missing.pop(PERF.REGRESSION_BENCHMARKS[0])
        with mock.patch.object(PERF, "BASELINE_TIMED_BODY_SHA256", missing):
            with self.assertRaisesRegex(PERF.GateError, "coverage is incomplete"):
                PERF.validate_benchmark_policy()

    def test_trigger_fixture_seeds_authority_before_registering_triggers(self) -> None:
        """Criterion constructs this fixture even when filtering for typed query pages."""
        source = PERF.BENCHMARK_SOURCES[2].read_text(encoding="utf-8")
        setup = source.split("fn build_state_with_triggers(", 1)[1].split("\nfn ", 1)[0]
        # An isolated benchmark has no authenticated genesis crypto policy for
        # account registration. Keep both trigger families on their normal path.
        self.assertNotIn("Register::account(", setup)
        self.assertIn("Account::new(authority_id.clone()).build(&authority_id)", setup)
        self.assertLess(setup.index("World::with("), setup.index("state.block("))
        self.assertEqual(setup.count("Register::trigger("), 2)

    def test_both_trigger_scans_keep_ten_thousand_rows_within_time_capacity(self) -> None:
        source = PERF.BENCHMARK_SOURCES[2].read_text(encoding="utf-8")
        setup = source.split("fn build_state_with_triggers()", 1)[1].split("\nfn ", 1)[0]
        counts = dict(re.findall(r"const (ROWS|TIME_ROWS): usize = ([0-9_]+);", setup))
        self.assertEqual(int(counts["ROWS"]), 10_000)
        self.assertGreater(int(counts["TIME_ROWS"]), 0)
        self.assertLessEqual(int(counts["TIME_ROWS"]), 4_096)
        self.assertIn("for i in 0..TIME_ROWS", setup)
        self.assertIn("for i in 0..(ROWS - TIME_ROWS)", setup)
        self.assertEqual(source.count("let state = build_state_with_triggers();"), 2)

    def test_typed_query_raw_entity_baseline_drift_is_not_comparable(
        self,
    ) -> None:
        query_source = PERF.BENCHMARK_SOURCES[2]
        original = query_source.read_text(encoding="utf-8")
        suffix = "    });\n    (state, authority, raw_query_response_bytes)"
        self.assertEqual(original.count(suffix), 1)
        mutated = self.root / "inflated-raw-query-baseline.rs"
        mutated.write_text(
            original.replace(
                suffix,
                "    }).map(|bytes| bytes.saturating_add(1_000_000));\n"
                "    (state, authority, raw_query_response_bytes)",
                1,
            ),
            encoding="utf-8",
        )
        candidate_sources = (
            PERF.BENCHMARK_SOURCES[0],
            PERF.BENCHMARK_SOURCES[1],
            mutated,
        )

        # The candidate still has every required benchmark and timed closure;
        # baseline comparison must independently bind the raw-entity size
        # baseline used by the projection assertion.
        PERF.validate_benchmark_policy(candidate_sources)
        with self.assertRaisesRegex(
            PERF.GateError, "raw-entity baseline drift"
        ):
            PERF.validate_typed_query_raw_entity_contract(
                (query_source,), (mutated,)
            )

    def test_dirty_reset_keeps_template_destruction_outside_the_timed_body(self) -> None:
        name = "kotodama_runtime_phase_dirty_reset"
        text = PERF.IVM_BENCHMARK_SOURCE.read_text(encoding="utf-8")
        invocation = PERF._criterion_invocation(text, f'c.bench_function("{name}",', "test", name)
        body = PERF._criterion_timed_closure(invocation, "test", name)
        canonical = PERF._canonicalize_comparable_timed_body(name, body, "candidate")
        self.assertEqual(hashlib.sha256(canonical.encode()).hexdigest(), PERF.BASELINE_TIMED_BODY_SHA256[name])
        self.assertTrue(canonical.startswith("|mut dirty|"))
        for mutation in (
            body.replace("; template }", "; }"),
            body.replace("&template", "&other_template"),
            body.replace("dirty.register(10)", "dirty.register(9)"),
        ):
            self.assertNotEqual(mutation, body)
            self.assertNotEqual(PERF._canonicalize_comparable_timed_body(name, mutation, "candidate"), canonical)

    def test_raw_query_mapping_preserves_the_original_request_and_entity(self) -> None:
        source = PERF.BENCHMARK_SOURCES[2]
        text = source.read_text(encoding="utf-8")
        checked = (
            'QueryRequest::Start(\n                QueryWithParams::new(&boxed, params.clone())\n'
            '                    .expect("benchmark query type has a canonical mapping"),\n            )'
        )
        self.assertEqual(text.count(checked), 1)
        original = text.replace(checked, "QueryRequest::Start(QueryWithParams::new(&boxed, params.clone()))")
        original = original.replace("request_for!(AssetDefinition, FindAssetDefinitions)",
                                    "request_for!(AssetDefinition, FindAssetsDefinitions)")
        path = self.root / "original_queries.rs"
        path.write_text(original, encoding="utf-8")
        PERF.validate_typed_query_raw_entity_contract((path,), (source,))
        malformed = self.root / "altered_queries.rs"
        for mutation in (
            text.replace(checked, checked.replace("params.clone()", "other.clone()")),
            text.replace("request_for!(AssetDefinition, FindAssetDefinitions)", "request_for!(AssetDefinition, FindAssets)"),
        ):
            malformed.write_text(mutation, encoding="utf-8")
            with self.assertRaisesRegex(PERF.GateError, "raw-entity baseline drift"):
                PERF.validate_typed_query_raw_entity_contract((path,), (malformed,))

    def test_candidate_lock_pin_matches_the_checkout(self) -> None:
        self.assertEqual(hashlib.sha256((ROOT / "Cargo.lock").read_bytes()).hexdigest(),
                         PERF.CANDIDATE_CARGO_LOCK_SHA256)

    def test_core_runtime_explicit_max_heap_preserves_baseline_identity(
        self,
    ) -> None:
        name = PERF.CORE_RUNTIME_WARM_BENCHMARK
        bodies = PERF._benchmark_timed_bodies(
            PERF.BENCHMARK_SOURCES, "candidate"
        )
        body = bodies[name]
        self.assertIn(PERF.CORE_RUNTIME_BASELINE_CHECKOUT, body)
        self.assertNotIn(PERF.CORE_RUNTIME_EXPLICIT_MAX_CHECKOUT, body)
        self.assertEqual(
            hashlib.sha256(body.encode("utf-8")).hexdigest(),
            PERF.BASELINE_TIMED_BODY_SHA256[name],
        )

        sources = list(PERF.BENCHMARK_SOURCES)
        original = sources[1].read_text(encoding="utf-8")
        anchor = original.index(f'"{name}"')
        checkout = original.index(
            PERF.CORE_RUNTIME_EXPLICIT_MAX_CHECKOUT, anchor
        )
        changed = PERF.CORE_RUNTIME_EXPLICIT_MAX_CHECKOUT.replace(
            "ivm::Memory::HEAP_MAX_SIZE",
            "ivm::Memory::HEAP_MAX_SIZE / 2",
        )
        mutated = self.root / "core-runtime-smaller-heap.rs"
        mutated.write_text(
            original[:checkout]
            + changed
            + original[
                checkout + len(PERF.CORE_RUNTIME_EXPLICIT_MAX_CHECKOUT) :
            ],
            encoding="utf-8",
        )
        sources[1] = mutated
        with self.assertRaisesRegex(
            PERF.GateError, "baseline-equivalent heap limit"
        ):
            PERF.validate_benchmark_policy(tuple(sources))

    def test_core_runtime_heap_canonicalization_is_strictly_scoped(
        self,
    ) -> None:
        name = PERF.CORE_RUNTIME_WARM_BENCHMARK
        original = PERF.BENCHMARK_SOURCES[1].read_text(encoding="utf-8")
        anchor = original.index(f'"{name}"')
        checkout = original.index(
            PERF.CORE_RUNTIME_EXPLICIT_MAX_CHECKOUT, anchor
        )
        prefix = original[:checkout]
        suffix = original[
            checkout + len(PERF.CORE_RUNTIME_EXPLICIT_MAX_CHECKOUT) :
        ]
        mutations = {
            "altered-gas": PERF.CORE_RUNTIME_EXPLICIT_MAX_CHECKOUT.replace(
                "GAS_LIMIT", "GAS_LIMIT - 1"
            ),
            "duplicate-checkout": (
                PERF.CORE_RUNTIME_EXPLICIT_MAX_CHECKOUT
                + "; summary"
                + PERF.CORE_RUNTIME_EXPLICIT_MAX_CHECKOUT
            ),
        }
        for label, replacement in mutations.items():
            with self.subTest(case=label):
                mutated = self.root / f"core-runtime-{label}.rs"
                mutated.write_text(
                    prefix + replacement + suffix,
                    encoding="utf-8",
                )
                sources = list(PERF.BENCHMARK_SOURCES)
                sources[1] = mutated
                with self.assertRaises(PERF.GateError):
                    PERF.validate_benchmark_policy(tuple(sources))

        other_original = PERF.BENCHMARK_SOURCES[0].read_text(encoding="utf-8")
        other_anchor = other_original.index('"kotodama_runtime_warm_add"')
        old = "std::hint::black_box(vm.register(10));"
        old_index = other_original.index(old, other_anchor)
        mutated = self.root / "other-runtime-explicit-max.rs"
        mutated.write_text(
            other_original[:old_index]
            + "let _ = summary"
            + PERF.CORE_RUNTIME_EXPLICIT_MAX_CHECKOUT
            + "; "
            + old
            + other_original[old_index + len(old) :],
            encoding="utf-8",
        )
        sources = list(PERF.BENCHMARK_SOURCES)
        sources[0] = mutated
        with self.assertRaisesRegex(
            PERF.GateError, "comparable timed-body drift"
        ):
            PERF.validate_benchmark_policy(tuple(sources))

    def test_revision_inventory_rejects_missing_duplicate_and_misclassified_ids(self) -> None:
        timed_body_policy = mock.patch.object(
            PERF,
            "validate_comparable_timed_bodies",
            return_value={name: name for name in PERF.REGRESSION_BENCHMARKS},
        )
        timed_body_policy.start()
        self.addCleanup(timed_body_policy.stop)
        raw_entity_policy = mock.patch.object(
            PERF, "_typed_query_raw_entity_contract", return_value="raw"
        )
        raw_entity_policy.start()
        self.addCleanup(raw_entity_policy.stop)
        base = self.root / "base.rs"
        candidate = self.root / "candidate.rs"

        typed_body = """
        c.bench_function(family.benchmark_name, |b| {
            b.iter_batched(
                || (),
                |mut vm| {
                    let gas = host
                        .syscall(ivm::syscalls::SYSCALL_CORE_QUERY_PAGE, &mut vm);
                    let items =
                        ivm::list::read_words(&vm, vm.register(10), page_layout);
                    assert_eq!(items.len(), QUERY_PAGE_CAPACITY_V1);
                    let metrics = host.core_query_page_metrics();
                    assert_eq!(metrics.host_queries, 1);
                    assert_eq!(metrics.projection_decodes, 1);
                    assert!(metrics.leaf_tlv_bytes > 0);
                    assert!(metrics.projection_payload_bytes < raw_query_response_bytes);
                    std::hint::black_box((gas, items, vm.register(11), metrics));
                },
                BatchSize::SmallInput,
            )
        });
        """

        def write_inventory(
            path: Path, names: list[str], body: str = typed_body
        ) -> None:
            path.write_text(
                "\n".join(f'const _: &str = "{name}";' for name in names)
                + body,
                encoding="utf-8",
            )

        regression = list(PERF.REGRESSION_BENCHMARKS)
        representative = list(PERF.REPRESENTATIVE_BENCHMARKS)
        write_inventory(base, regression)
        write_inventory(candidate, representative)
        PERF.validate_revision_inventories((base,), (candidate,))

        for revision, path, names, removed, duplicated in (
            ("base", base, regression, regression[0], regression[0]),
            (
                "candidate",
                candidate,
                representative,
                representative[-1],
                representative[-1],
            ),
        ):
            with self.subTest(revision=revision, failure="missing"):
                write_inventory(path, [name for name in names if name != removed])
                with self.assertRaisesRegex(PERF.GateError, f"missing: {removed}"):
                    PERF.validate_revision_inventories((base,), (candidate,))
                write_inventory(path, names)

            with self.subTest(revision=revision, failure="duplicate"):
                write_inventory(path, [*names, duplicated])
                with self.assertRaisesRegex(
                    PERF.GateError, f"duplicated: {duplicated}"
                ):
                    PERF.validate_revision_inventories((base,), (candidate,))
                write_inventory(path, names)

        write_inventory(base, regression)
        drifted_body = typed_body.replace(
            "let metrics = host.core_query_page_metrics();",
            "std::hint::black_box(0);\n"
            "let metrics = host.core_query_page_metrics();",
            1,
        )
        write_inventory(candidate, representative, drifted_body)
        with self.assertRaisesRegex(
            PERF.GateError, "typed-query timed body drift"
        ):
            PERF.validate_revision_inventories((base,), (candidate,))

        missing_contract_body = typed_body.replace(
            "assert_eq!(metrics.host_queries, 1);", "", 1
        )
        write_inventory(candidate, representative, missing_contract_body)
        with self.assertRaisesRegex(
            PERF.GateError, "timed contract is missing or reordered"
        ):
            PERF.validate_revision_inventories((base,), (candidate,))

    def test_every_required_benchmark_requires_base_evidence(self) -> None:
        populate(self.root, "base")
        populate(self.root, "new")
        self.assertEqual(
            set(PERF.REGRESSION_BENCHMARKS),
            set(PERF.REPRESENTATIVE_BENCHMARKS),
        )
        for name in PERF.REGRESSION_BENCHMARKS:
            with self.subTest(name=name):
                sample = self.root / name / "base" / "estimates.json"
                baseline_median = PERF.read_criterion_median(sample)
                sample.unlink()
                self.assertEqual(self.run_gate(), 1)
                write_estimate(sample, baseline_median)

    def test_baseline_root_is_required(self) -> None:
        with (
            contextlib.redirect_stderr(io.StringIO()),
            self.assertRaises(SystemExit),
        ):
            PERF.parse_args([])

    def test_create_only_evidence_report_binds_candidate_and_estimates(
        self,
    ) -> None:
        populate(self.root, "base")
        populate(self.root, "new")
        baseline = self.root / "baseline"
        candidate = self.root / "candidate"
        evidence = self.root / "evidence"
        evidence.mkdir()
        report_path = evidence / "report.json"
        candidate_revision = "c" * 40
        candidate_lock = "d" * 64

        with (
            mock.patch.object(PERF, "validate_baseline_provenance"),
            mock.patch.object(
                PERF,
                "validate_candidate_provenance",
                return_value=(candidate_revision, candidate_lock),
            ) as validate_candidate,
            contextlib.redirect_stdout(io.StringIO()),
        ):
            result = PERF.main(
                [
                    "--criterion-dir",
                    str(self.root),
                    "--baseline-root",
                    str(baseline),
                    "--candidate-root",
                    str(candidate),
                    "--expected-candidate-commit",
                    candidate_revision,
                    "--json-output",
                    str(report_path),
                ]
            )
        self.assertEqual(result, 0)
        validate_candidate.assert_called_once_with(candidate, candidate_revision)
        report = json.loads(report_path.read_text(encoding="utf-8"))
        self.assertEqual(report["schema"], PERF.EVIDENCE_SCHEMA)
        self.assertEqual(report["threshold"], PERF.MAX_REGRESSION)
        self.assertEqual(
            report["benchmark_count"], len(PERF.REGRESSION_BENCHMARKS)
        )
        self.assertEqual(
            report["criterion_estimates_sha256"],
            PERF.criterion_estimates_sha256(self.root),
        )
        self.assertEqual(report["baseline"]["revision"], PERF.BASELINE_SHA)
        self.assertEqual(
            report["baseline"]["cargo_lock_sha256"],
            PERF.BASELINE_CARGO_LOCK_SHA256,
        )
        self.assertEqual(report["candidate"]["revision"], candidate_revision)
        self.assertEqual(
            report["candidate"]["cargo_lock_sha256"], candidate_lock
        )
        self.assertEqual(
            [row["name"] for row in report["comparisons"]],
            sorted(PERF.REGRESSION_BENCHMARKS),
        )

        original = report_path.read_bytes()
        with (
            mock.patch.object(PERF, "validate_baseline_provenance"),
            mock.patch.object(
                PERF,
                "validate_candidate_provenance",
                return_value=(candidate_revision, candidate_lock),
            ),
            contextlib.redirect_stdout(io.StringIO()),
            contextlib.redirect_stderr(io.StringIO()),
        ):
            self.assertEqual(
                PERF.main(
                    [
                        "--criterion-dir",
                        str(self.root),
                        "--baseline-root",
                        str(baseline),
                        "--candidate-root",
                        str(candidate),
                        "--expected-candidate-commit",
                        candidate_revision,
                        "--json-output",
                        str(report_path),
                    ]
                ),
                1,
            )
        self.assertEqual(report_path.read_bytes(), original)

    def test_evidence_arguments_are_all_or_nothing(self) -> None:
        populate(self.root, "base")
        populate(self.root, "new")
        with (
            mock.patch.object(PERF, "validate_baseline_provenance"),
            contextlib.redirect_stdout(io.StringIO()),
            contextlib.redirect_stderr(io.StringIO()) as stderr,
        ):
            result = PERF.main(
                [
                    "--criterion-dir",
                    str(self.root),
                    "--baseline-root",
                    str(self.root / "baseline"),
                    "--json-output",
                    str(self.root / "report.json"),
                ]
            )
        self.assertEqual(result, 1)
        self.assertIn("must be supplied together", stderr.getvalue())

    def test_failed_budget_never_writes_or_authenticates_evidence(self) -> None:
        populate(self.root, "base")
        populate(self.root, "new", 1.051)
        evidence = self.root / "evidence"
        evidence.mkdir()
        report = evidence / "report.json"
        with (
            mock.patch.object(PERF, "validate_baseline_provenance"),
            mock.patch.object(
                PERF, "validate_candidate_provenance"
            ) as validate_candidate,
            contextlib.redirect_stdout(io.StringIO()),
            contextlib.redirect_stderr(io.StringIO()),
        ):
            result = PERF.main(
                [
                    "--criterion-dir",
                    str(self.root),
                    "--baseline-root",
                    str(self.root / "baseline"),
                    "--candidate-root",
                    str(self.root / "candidate"),
                    "--expected-candidate-commit",
                    "c" * 40,
                    "--json-output",
                    str(report),
                ]
            )
        self.assertEqual(result, 1)
        self.assertFalse(report.exists())
        validate_candidate.assert_not_called()

    def test_evidence_digest_rejects_intermediate_directory_symlink(
        self,
    ) -> None:
        populate(self.root, "base")
        populate(self.root, "new")
        name = PERF.REGRESSION_BENCHMARKS[0]
        sample = self.root / name / "base"
        outside = self.root / "outside-base"
        sample.rename(outside)
        sample.symlink_to(outside, target_is_directory=True)
        with self.assertRaisesRegex(
            PERF.GateError, "parent must be a regular, non-symlink directory"
        ):
            PERF.criterion_estimates_sha256(self.root)

    def test_candidate_provenance_requires_exact_clean_revision(self) -> None:
        candidate = self.root / "candidate"
        candidate.mkdir()
        subprocess.run(["git", "init", "-q"], cwd=candidate, check=True)
        subprocess.run(
            ["git", "config", "user.name", "Kotodama test"],
            cwd=candidate,
            check=True,
        )
        subprocess.run(
            ["git", "config", "user.email", "kotodama@example.invalid"],
            cwd=candidate,
            check=True,
        )
        lock = candidate / "Cargo.lock"
        lock.write_bytes(b"exact candidate lock\n")
        subprocess.run(["git", "add", "Cargo.lock"], cwd=candidate, check=True)
        subprocess.run(
            ["git", "commit", "-qm", "candidate fixture"],
            cwd=candidate,
            check=True,
        )
        revision = subprocess.run(
            ["git", "rev-parse", "HEAD"],
            cwd=candidate,
            check=True,
            stdout=subprocess.PIPE,
            text=True,
        ).stdout.strip()
        lock_digest = hashlib.sha256(lock.read_bytes()).hexdigest()
        with self.assertRaisesRegex(PERF.GateError, "Cargo.lock digest mismatch"):
            PERF.validate_candidate_provenance(candidate, revision)
        with mock.patch.object(
            PERF, "CANDIDATE_CARGO_LOCK_SHA256", lock_digest
        ):
            self.assertEqual(
                PERF.validate_candidate_provenance(candidate, revision),
                (revision, lock_digest),
            )

        with self.assertRaisesRegex(PERF.GateError, "revision mismatch"):
            PERF.validate_candidate_provenance(candidate, "f" * 40)
        (candidate / "untracked").write_text("drift\n", encoding="utf-8")
        with (
            mock.patch.object(
                PERF, "CANDIDATE_CARGO_LOCK_SHA256", lock_digest
            ),
            self.assertRaisesRegex(PERF.GateError, "source drift"),
        ):
            PERF.validate_candidate_provenance(candidate, revision)

    def test_baseline_version_derive_semicolon_warning_is_scoped(self) -> None:
        self.check_baseline_semicolon_warning("iroha_version_derive", "proc-macro")

    def test_query_fixture_adapts_only_untimed_setup_and_rejects_substitution(self) -> None:
        """A harness=false Cargo invocation gets only the authenticated query input."""
        wrapper = runpy.run_path(str(ROOT / "scripts/kotodama_baseline_rustc.py"))
        prepare = wrapper["prepare_query_fixture"]
        compiler_args = wrapper["compiler_args"]
        root = self.root / "baseline"
        source = root / wrapper["QUERY_SOURCE"]
        fixture = self.root / "effective-queries.rs"
        for path in PERF.BENCHMARK_SOURCE_PATHS:
            (root / path).parent.mkdir(parents=True, exist_ok=True)
            (root / path).write_bytes((ROOT / path).read_bytes())
        authorized = wrapper["AUTHORIZED_SETUP"]
        candidate_setup = authorized.replace(b"State::try_new(", b"State::new(")
        self.assertEqual(source.read_bytes().count(candidate_setup), 1)
        original = source.read_bytes().replace(candidate_setup, wrapper["ORIGINAL_SETUP"])
        source.write_bytes(original)
        effective = original.replace(wrapper["ORIGINAL_SETUP"], authorized)
        package = root / "crates/iroha_core"
        args = ["--crate-name", "queries", "--cfg", "test", str(source)]
        with (
            mock.patch.dict(prepare.__globals__, ORIGINAL_QUERY_SHA256=hashlib.sha256(original).hexdigest(),
                            EFFECTIVE_QUERY_SHA256=hashlib.sha256(effective).hexdigest()),
            mock.patch.object(PERF, "_git_head", return_value=PERF.BASELINE_SHA),
            mock.patch.object(PERF, "_require_git_paths_clean"),
            mock.patch.dict(os.environ, KOTODAMA_BASELINE_ROOT=str(root), CARGO_MANIFEST_DIR=str(package),
                            KOTODAMA_BASELINE_QUERY_FIXTURE=str(fixture)),
        ):
            prepare(root, fixture)
            self.assertEqual(fixture.read_bytes(), effective)
            self.assertEqual(source.read_bytes(), original)
            with mock.patch("subprocess.check_output", return_value="rustc 1.99.1"):
                self.assertEqual(compiler_args("rustc", args), [*args[:-1], str(fixture)])
                unrelated = ["--crate-name", "queries", str(source)]
                self.assertEqual(compiler_args("rustc", unrelated), unrelated)
                fixture.write_bytes(effective + b"// drift")
                with self.assertRaisesRegex(SystemExit, "effective query fixture mismatch"):
                    compiler_args("rustc", args)
            with self.assertRaisesRegex(SystemExit, "outside the checkout"):
                prepare(root, source)
            source.write_bytes(original + b"// drift")
            with self.assertRaisesRegex(SystemExit, "original query fixture mismatch"):
                prepare(root, self.root / "new.rs")

    def test_query_library_adjustment_is_scoped_and_authenticated(self) -> None:
        wrapper = runpy.run_path(str(ROOT / "scripts/kotodama_baseline_rustc.py"))
        compiler_args = wrapper["compiler_args"]
        root = self.root.resolve() / "base"
        package = root / "crates/iroha_core"
        source = root / wrapper["CORE_SOURCE"] / "lib.rs"
        decoder = source.parent / wrapper["DECODER"]
        decoder.parent.mkdir(parents=True)
        source.write_text("// lib")
        decoder.write_bytes(wrapper["ORIGINAL_GUARD"])
        fixture = self.root.resolve() / "queries.rs"
        mirror = fixture.with_suffix(".core")
        args = ["--crate-name", "iroha_core", "--crate-type", "lib", str(source)]
        features = ["--cfg", 'feature="bench"', "--cfg", 'feature="iroha-core-tests"']
        warning = wrapper["WARNINGS"][("iroha_core", "lib")]
        original = hashlib.sha256(decoder.read_bytes()).hexdigest()
        effective = hashlib.sha256(wrapper["MEASURED_GUARD"]).hexdigest()
        subprocess.run(["git", "init", "-q", root], check=True)
        subprocess.run(["git", "-C", root, "add", "crates"], check=True)
        read = subprocess.check_output

        def command(cmd, **kwargs):
            return "rustc 1.99.1" if cmd[0] == "rustc" else read(cmd, **kwargs)

        with (
            mock.patch.object(PERF, "_git_head", return_value=PERF.BASELINE_SHA),
            mock.patch.object(PERF, "_require_git_paths_clean"),
            mock.patch("subprocess.check_output", side_effect=command),
            mock.patch.dict(os.environ, KOTODAMA_BASELINE_ROOT=str(root),
                            CARGO_MANIFEST_DIR=str(package), KOTODAMA_BASELINE_QUERY_FIXTURE=str(fixture)),
            mock.patch.dict(compiler_args.__globals__, ORIGINAL_DECODER_SHA256=original,
                            EFFECTIVE_DECODER_SHA256=effective),
        ):
            for flags in ([], features[:2], features[2:]):
                self.assertEqual(compiler_args("rustc", args + flags), [*args, *flags, warning])
            self.assertFalse(mirror.exists())
            result = compiler_args("rustc", args + features)
            self.assertEqual(result, [*args[:-1], str(mirror / "lib.rs"), *features, warning])
            self.assertEqual(compiler_args("rustc", args + features), result)
            self.assertEqual(decoder.read_bytes(), wrapper["ORIGINAL_GUARD"])
            self.assertEqual((mirror / wrapper["DECODER"]).read_bytes(), wrapper["MEASURED_GUARD"])
            verify = wrapper["query_core_source"]
            verify(root, fixture, create=False)
            (mirror / "extra.rs").write_text("// extra")
            with self.assertRaisesRegex(SystemExit, "unexpected frozen"):
                verify(root, fixture, create=False)
            (mirror / "extra.rs").unlink()
            (mirror / "lib.rs").unlink()
            (mirror / "lib.rs").symlink_to(source)
            with self.assertRaisesRegex(SystemExit, "input drift"):
                verify(root, fixture, create=False)
            (mirror / "lib.rs").unlink()
            (mirror / "lib.rs").write_bytes(source.read_bytes())
            decoder.write_bytes(decoder.read_bytes() + b"// drift")
            with self.assertRaisesRegex(SystemExit, "original query decoder mismatch"):
                verify(root, fixture, create=False)

    def test_measured_query_artifact_uses_its_cargo_executable_and_exact_compiler_input(self) -> None:
        """An actual harness-free Cargo binary must match its pre-measurement identity."""
        wrapper = runpy.run_path(str(ROOT / "scripts/kotodama_baseline_rustc.py"))
        measure = wrapper["measure_query_benchmark"]
        base = (self.root / "frozen").resolve()
        package = base / "crates/iroha_core"
        original = base / wrapper["QUERY_SOURCE"]
        original.parent.mkdir(parents=True)
        (package / "Cargo.toml").write_text(
            '[package]\nname = "iroha_core"\nversion = "0.1.0"\nedition = "2024"\n'
            '[features]\nbench = []\niroha-core-tests = []\n'
            '[[bench]]\nname = "queries"\nharness = false\n'
        )
        original.write_text('fn main() { panic!("original bench must not run"); }\n')
        fixture = self.root.resolve() / "effective queries.rs"
        fixture.write_text(
            'fn main() { assert!(iroha_core::compact()); '
            'assert_eq!(std::env::args().skip(1).collect::<Vec<_>>(), '
            '["typed_core_query_", "--save-baseline", "base", "--bench"]); '
            'assert!(std::path::Path::new("benches/queries.rs").is_file()); '
            'std::fs::write("measured", "effective query fixture").unwrap(); }\n'
        )
        decoder = base / wrapper["CORE_SOURCE"] / wrapper["DECODER"]
        decoder.parent.mkdir(parents=True)
        (package / "src/lib.rs").write_text(
            '#[path = "smartcontracts/isi/query/fast_iter_decode.rs"] mod decoder;\n'
            'pub use decoder::compact;\n'
        )
        decoder.write_bytes(b"pub fn compact() -> bool { false }")
        adjusted = b"pub fn compact() -> bool { true }"
        subprocess.run(["git", "init", "-q", base], check=True)
        subprocess.run(["git", "-C", base, "add", "crates"], check=True)
        expected = hashlib.sha256(fixture.read_bytes()).hexdigest()
        # Fixture authentication is covered independently. Here real Cargo and rustc
        # supply the artifact messages, dep-info and the executable to measure.
        adapter = self.root / "rustc-fixture.py"
        adapter.write_text(
            "#!/usr/bin/env python3\nimport os, sys\n"
            "compiler, *args = sys.argv[1:]\n"
            "args = [os.environ['KOTODAMA_BASELINE_QUERY_FIXTURE'] "
            "if arg.endswith('benches/queries.rs') else arg for arg in args]\n"
            "args = [os.environ['CORE_FIXTURE'] if arg.endswith('src/lib.rs') else arg for arg in args]\n"
            "os.execvp(compiler, [compiler, *args])\n"
        )
        adapter.chmod(0o700)
        target = self.root.resolve() / "target"
        log = self.root / "cargo.jsonl"
        receipt = self.root / "identity.json"
        command = ["cargo", "bench", "--offline", "--features", "bench,iroha-core-tests",
                   "--bench", "queries", "--message-format=json-render-diagnostics"]
        with (
            mock.patch.dict(measure.__globals__, EFFECTIVE_QUERY_SHA256=expected,
                            ORIGINAL_GUARD=decoder.read_bytes(), MEASURED_GUARD=adjusted,
                            ORIGINAL_DECODER_SHA256=hashlib.sha256(decoder.read_bytes()).hexdigest(),
                            EFFECTIVE_DECODER_SHA256=hashlib.sha256(adjusted).hexdigest()),
            mock.patch.dict(os.environ, {
                "KOTODAMA_BASELINE_ROOT": str(base), "CARGO_TARGET_DIR": str(target),
                "KOTODAMA_BASELINE_QUERY_FIXTURE": str(fixture), "RUSTC_WRAPPER": str(adapter),
            }),
        ):
            core = wrapper["query_core_source"](base, fixture, create=True)
            os.environ["CORE_FIXTURE"] = str(core)
            built = subprocess.run([*command, "--no-run"], cwd=package, check=True,
                                   capture_output=True, text=True).stdout
            log.write_text(built)
            measure(log, receipt)
            self.assertEqual((package / "measured").read_text(), "effective query fixture")
            identity = json.loads(receipt.read_text())
            binary = Path(identity["executable"])
            dep_info = binary.with_suffix(".d")
            self.assertEqual(identity["executable_sha256"], hashlib.sha256(binary.read_bytes()).hexdigest())
            self.assertEqual(identity["compiled_input_sha256"], expected)
            self.assertEqual(identity["compiled_decoder_sha256"], hashlib.sha256(adjusted).hexdigest())
            reused = subprocess.run([*command, "--no-run"], cwd=package, check=True,
                                    capture_output=True, text=True).stdout
            log.write_text(reused)
            with self.assertRaisesRegex(SystemExit, "stale or mismatched"):
                measure(log, self.root / "stale.json")
            log.write_text(built)
            compiled = core.parent / wrapper["DECODER"]
            compiled.write_bytes(decoder.read_bytes())
            with self.assertRaisesRegex(SystemExit, "input drift"):
                measure(log, receipt)
            compiled.write_bytes(adjusted)
            library_dep = next(binary.parent.glob("iroha_core-*.d"))
            saved = library_dep.read_text()
            library_dep.write_text(saved.replace("fast_iter_decode.rs", "unrelated.rs"))
            with self.assertRaisesRegex(SystemExit, "dep-info missing"):
                measure(log, receipt)
            library_dep.write_text(saved)
            failed_receipt = self.root / "failed.json"
            run = subprocess.run

            def substitute_after_run(args, **kwargs):
                result = run(args, **kwargs)
                if args[0] == str(binary):
                    with binary.open("ab") as changed:
                        changed.write(b"substituted binary bytes")
                return result

            with mock.patch.object(subprocess, "run", side_effect=substitute_after_run):
                with self.assertRaisesRegex(SystemExit, "changed during measurement"):
                    measure(log, failed_receipt)
            self.assertFalse(failed_receipt.exists())
            with dep_info.open("a") as changed:
                changed.write(f"{binary}: {original}\n")
            with self.assertRaisesRegex(SystemExit, "dep-info"):
                measure(log, receipt)

    def test_baseline_telemetry_derive_semicolon_warning_is_scoped(self) -> None:
        self.check_baseline_semicolon_warning("iroha_telemetry_derive", "proc-macro")

    def test_baseline_core_semicolon_warning_is_scoped(self) -> None:
        self.check_baseline_semicolon_warning("iroha_core", "lib")

    def check_baseline_semicolon_warning(self, crate_name: str, crate_type: str) -> None:
        wrapper = ROOT / "scripts/kotodama_baseline_rustc.py"
        compiler_args = runpy.run_path(str(wrapper))["compiler_args"]
        package = self.root / "crates" / crate_name
        source = package / "src/lib.rs"
        source.parent.mkdir(parents=True)
        source.write_text(
            'fn _probe(x: bool) -> u32 { match x { true => 1, false => dep::bail!(), } }'
        )
        manifest = package / "Cargo.toml"
        manifest.write_text(f'[lib]\ncrate-type = ["{crate_type}"]\n')
        git = ["git", "-C", str(self.root)]
        subprocess.run([*git, "init", "-q"], check=True)
        subprocess.run([*git, "add", "crates"], check=True)
        subprocess.run(
            [*git, "-c", "user.name=Kotodama test", "-c", "user.email=kotodama@example.invalid",
             "commit", "-qm", "frozen crate fixture"], check=True,
        )
        revision = subprocess.check_output([*git, "rev-parse", "HEAD"], text=True).strip()
        rustc = subprocess.check_output(
            ["rustup", "which", "--toolchain", "1.99.1", "rustc"], text=True
        ).strip()
        dep = self.root / "dep.rs"
        dep.write_text('#[macro_export] macro_rules! bail { () => { return 42; }; }')
        dep_lib = self.root / "libdep.rlib"
        subprocess.run([rustc, "--crate-type", "rlib", str(dep), "-o", str(dep_lib)], check=True)
        args = [
            "--crate-name", crate_name, "--crate-type", crate_type,
            "--extern", f"dep={dep_lib}", "-Dfuture-incompatible", "--emit", "metadata",
            "--out-dir", str(self.root), str(source),
        ]
        strict = subprocess.run([rustc, *args], capture_output=True, text=True)
        self.assertNotEqual(strict.returncode, 0)
        self.assertIn("error: trailing semicolon", strict.stderr)
        warning = "-Wsemicolon-in-expressions-from-non-local-macros"
        with (
            mock.patch.dict(os.environ, KOTODAMA_BASELINE_ROOT=str(self.root),
                            CARGO_MANIFEST_DIR=str(package)),
            mock.patch.object(PERF, "BASELINE_SHA", revision),
        ):
            normalized = compiler_args(rustc, args)
            self.assertEqual(normalized, [*args, warning])
            result = subprocess.run([rustc, *normalized], capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn("warning: trailing semicolon", result.stderr)
            for original, replacement in (
                (crate_name, "another_crate"),
                (crate_type, "rlib"),
                (str(source), str(self.root / "candidate/src/lib.rs")),
            ):
                changed = [replacement if arg == original else arg for arg in args]
                self.assertEqual(compiler_args(rustc, changed), changed)
            with mock.patch.dict(os.environ, CARGO_MANIFEST_DIR=str(self.root / "candidate")):
                self.assertEqual(compiler_args(rustc, args), args)
            with mock.patch.object(PERF, "BASELINE_SHA", "f" * 40):
                with self.assertRaisesRegex(SystemExit, "revision mismatch"):
                    compiler_args(rustc, args)
            with mock.patch("subprocess.check_output", return_value="rustc 1.100.0"):
                with self.assertRaisesRegex(SystemExit, "compiler mismatch"):
                    compiler_args(rustc, args)
            for path in (source, manifest):
                original = path.read_bytes()
                path.write_bytes(original + b"\n")
                with self.assertRaisesRegex(PERF.GateError, "source drift"):
                    compiler_args(rustc, args)
                path.write_bytes(original)

    def test_baseline_import_visibility_warning_requires_original_model_modules(self) -> None:
        compiler_args = runpy.run_path(str(ROOT / "scripts/kotodama_baseline_rustc.py"))["compiler_args"]
        package = self.root / "crates/iroha_data_model"
        source = package / "src/lib.rs"
        source.parent.mkdir(parents=True)
        source.write_text("pub mod domain;\npub mod prelude { pub use crate::domain::prelude::*; }\n")
        module = source.with_name("domain.rs")
        module.write_text(
            "pub use self::model::*;\nuse crate::prelude::*;\n"
            "mod model { pub struct Domain; }\npub mod prelude { pub use super::Domain; }\n"
        )
        (package / "Cargo.toml").write_text('[package]\nname = "iroha_data_model"\n')
        git = ["git", "-C", str(self.root)]
        subprocess.run([*git, "init", "-q"], check=True)
        subprocess.run([*git, "add", "crates"], check=True)
        subprocess.run(
            [*git, "-c", "user.name=Kotodama test", "-c", "user.email=kotodama@example.invalid",
             "commit", "-qm", "model fixture"], check=True,
        )
        revision = subprocess.check_output([*git, "rev-parse", "HEAD"], text=True).strip()
        rustc = subprocess.check_output(
            ["rustup", "which", "--toolchain", "1.99.1", "rustc"], text=True
        ).strip()
        args = [
            "--crate-name", "iroha_data_model", "--crate-type", "lib", "--edition", "2024",
            "-Dfuture-incompatible", "--emit", "metadata", "--out-dir", str(self.root), str(source),
        ]
        strict = subprocess.run([rustc, *args], capture_output=True, text=True)
        self.assertNotEqual(strict.returncode, 0)
        self.assertIn("error: ambiguous import visibility", strict.stderr)
        with (
            mock.patch.dict(os.environ, KOTODAMA_BASELINE_ROOT=str(self.root),
                            CARGO_MANIFEST_DIR=str(package)),
            mock.patch.object(PERF, "BASELINE_SHA", revision),
        ):
            normalized = compiler_args(rustc, args)
            self.assertEqual(normalized, [*args, "-Wambiguous-import-visibilities"])
            result = subprocess.run([rustc, *normalized], capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn("warning: ambiguous import visibility", result.stderr)
            test_binary = ["bin" if arg == "lib" else arg for arg in args]
            self.assertEqual(compiler_args(rustc, test_binary), test_binary)
            with mock.patch.dict(os.environ, CARGO_MANIFEST_DIR=str(self.root / "candidate")):
                self.assertEqual(compiler_args(rustc, args), args)
            module.write_text(module.read_text() + "\n")
            with self.assertRaisesRegex(PERF.GateError, "source drift"):
                compiler_args(rustc, args)

    def test_cargo_executes_both_revisions_under_workflow_target_layout(self) -> None:
        """An older candidate source must never inherit the fresh base executable."""
        workflow = (ROOT / ".github/workflows/kotodama_perf.yml").read_text()
        job = workflow.split("  representative-regression:\n", 1)[1]
        job_env = job.split("    steps:", 1)[0]
        target = re.compile(r"^ +CARGO_TARGET_DIR: \$\{\{ github\.workspace \}\}/([^\s]+)$", re.M)
        default_target = target.search(job_env)
        self.assertIsNotNone(default_target)
        for revision in ("candidate", "baseline"):
            source = self.root / revision / "src/main.rs"
            source.parent.mkdir(parents=True)
            source.write_text(f'fn main() {{ println!("{revision}"); }}\n')
            (source.parent.parent / "Cargo.toml").write_text(
                '[package]\nname = "paired_fixture"\nversion = "0.1.0"\nedition = "2021"\n'
            )
            # Both checkouts precede compilation. Identical crate metadata
            # and older inputs let Cargo incorrectly hit a shared build unit.
            os.utime(source, (1_700_000_000, 1_700_000_000))

        for revision, step_name in (("baseline", "Measure base revision"),
                                     ("candidate", "Measure candidate revision")):
            step = job.split(f"      - name: {step_name}\n", 1)[1].split("      - name:", 1)[0]
            target_dir = self.root / (target.search(step) or default_target).group(1)
            result = subprocess.run(
                ["cargo", "run", "--quiet", "--offline", "--target-dir", str(target_dir)],
                cwd=self.root / revision,
                check=True,
                capture_output=True,
                text=True,
            )
            self.assertEqual(result.stdout.strip(), revision)

    def test_workflow_exercises_both_raw_measurement_readers(self) -> None:
        workflow = (ROOT / ".github/workflows/kotodama_perf.yml").read_text()
        paths, jobs = workflow.split("\njobs:\n", 1)
        block = jobs.split("      - name: Test regression checker\n", 1)[1].split(
            "      - name:", 1
        )[0]
        self.assertIn('      - "scripts/criterion_evidence.py"', paths)
        for gate in ("check_kotodama_perf", "check_numeric_v1_calibration"):
            self.assertIn(f'      - "scripts/{gate}.py"', paths)
            self.assertIn(f'      - "pytests/scripts/{gate}_test.py"', paths)
            self.assertIn(f"          python3 pytests/scripts/{gate}_test.py\n", block)
        self.assertNotIn("continue-on-error:", block)

    def test_lock_and_fixture_checks_cover_unfiltered_prs_and_main_pushes(self) -> None:
        lock_check = (
            "python3 -m unittest pytests.scripts.check_kotodama_perf_test."
            "KotodamaPerfGateTests.test_candidate_lock_pin_matches_the_checkout"
        )
        command = "python3 -m unittest pytests.scripts.current_rust_contract_source_test"
        for workflow, job in (("pr.yml", "ivm_only"), ("kotodama_perf.yml", "sdk-and-codec-guards")):
            with self.subTest(workflow=workflow):
                events, jobs = (ROOT / ".github/workflows" / workflow).read_text().split("\njobs:\n", 1)
                if workflow == "pr.yml":
                    self.assertIn("  pull_request:", events)
                    self.assertNotIn("    paths", events)
                else:
                    self.assertIn("  push:\n    branches: [main]\n  pull_request:", events)
                block = jobs.split(f"  {job}:\n", 1)[1].split("\n\n", 1)[0]
                self.assertIn(f"        run: {lock_check}\n", block)
                self.assertIn(f"        run: {command}\n", block)
                self.assertLess(block.index(lock_check), block.index(command))
                self.assertNotIn("continue-on-error:", block)
                self.assertNotIn("if:", block)

    def test_rust_sdk_fixture_uses_the_staged_candidate_compiler(self) -> None:
        workflow = (ROOT / ".github/workflows/kotodama_perf.yml").read_text()
        producer = "scripts/regenerate_current_rust_contract_artifact.py"
        paths, jobs = workflow.split("\njobs:\n", 1)
        for source in (
            producer,
            "crates/kotodama_verify/**",
            "crates/iroha_data_model_derive/**",
            "fixtures/oracle/*.json",
            "scripts/tests/regenerate_current_rust_contract_artifact_test.py",
        ):
            self.assertIn(f'      - "{source}"', paths)
        job = jobs.split("  representative-regression:\n", 1)[1]
        steps = job.split("      - name: ")
        checks = [step for step in steps if producer in step]
        self.assertEqual(len(checks), 1)
        step = checks[0]
        self.assertLess(job.index("Stage single-link release tools"), job.index(step))
        self.assertIn("working-directory: candidate", step)
        self.assertNotIn("continue-on-error", step)
        self.assertNotIn("if:", step)
        self.assertEqual(
            " ".join(step.split("run: >-", 1)[1].split()),
            f'python3 {producer} --check --koto "$KOTODAMA_RELEASE_TOOLS/koto" '
            '--cache-root "$KOTODAMA_RELEASE_TOOLS"',
        )

    def test_release_workflow_runs_the_complete_artifact_gate(self) -> None:
        workflow = (
            ROOT / ".github" / "workflows" / "kotodama_perf.yml"
        ).read_text(encoding="utf-8")
        representative_job = workflow.split(
            "  representative-regression:\n", 1
        )[1]
        self.assertIn("      CRITERION_HOME: ${{ github.workspace }}/target-kotodama-perf/criterion", representative_job)
        self.assertIn("      CARGO_TARGET_DIR: ${{ github.workspace }}/target-kotodama-perf\n", representative_job)
        self.assertIn("            baseline -> ../target-kotodama-baseline", representative_job)
        self.assertIn('          cache-workspace-crates: "false"', representative_job)
        self.assertIn("    runs-on: ubuntu-24.04", representative_job)
        self.assertNotIn("self-hosted", representative_job)
        self.assertIn("candidate/ci/provision_hosted_build_swap.py", representative_job)
        self.assertIn('install -m 700 -- "$original" "$tool_dir/$tool"', representative_job)
        self.assertIn('cmp -- "$original" "$tool_dir/$tool"', representative_job)
        self.assertIn('      CARGO_BUILD_JOBS: "1"', representative_job)
        self.assertIn('      RUSTUP_TOOLCHAIN: "1.99.1"', representative_job)

        comparison_marker = "      - name: Check out comparison base\n"
        self.assertEqual(representative_job.count(comparison_marker), 1)
        comparison_step = representative_job.split(
            comparison_marker, 1
        )[1].split("\n      - name:", 1)[0]
        self.assertIn(
            f"          ref: {PERF.BASELINE_SHA}", comparison_step
        )
        self.assertNotIn("github.event.pull_request.base.sha", comparison_step)
        self.assertNotIn(
            "github.event.repository.default_branch", comparison_step
        )

        lock_marker = "      - name: Require regular revision lockfiles\n"
        self.assertEqual(representative_job.count(lock_marker), 1)
        lock_step = representative_job.split(lock_marker, 1)[1].split(
            "\n      - name:", 1
        )[0]
        self.assertIn(
            "for lock in candidate/Cargo.lock baseline/Cargo.lock; do",
            lock_step,
        )
        self.assertIn(
            'if [[ ! -f "$lock" || -L "$lock" ]]; then', lock_step
        )
        self.assertIn("exit 1", lock_step)
        self.assertNotIn("|| true", lock_step)
        self.assertNotIn("continue", lock_step)
        self.assertNotRegex(
            lock_step,
            r"(?m)^\s*(?:cargo|cp|curl|install|ln|mv|python|rsync|touch|wget)\b",
        )

        python_marker = "      - name: Install Python 3.12\n"
        self.assertEqual(representative_job.count(python_marker), 1)
        python_step = representative_job.split(python_marker, 1)[1].split(
            "\n      - name:", 1
        )[0]
        self.assertIn(
            "uses: actions/setup-python@"
            "6d4fd22b20465ccc0f7354476588e8df7c9ca0e0",
            python_step,
        )
        self.assertIn('          python-version: "3.12"', python_step)
        regression_test_marker = "      - name: Test regression checker\n"
        self.assertLess(
            representative_job.index(python_marker),
            representative_job.index(regression_test_marker),
        )

        toolchain_marker = "      - name: Install Rust toolchain\n"
        self.assertEqual(representative_job.count(toolchain_marker), 1)
        toolchain_step = representative_job.split(toolchain_marker, 1)[1].split(
            "\n      - name:", 1
        )[0]
        self.assertIn("          toolchain: 1.99.1", toolchain_step)
        self.assertNotIn("Install the candidate benchmark harness", workflow)
        self.assertNotIn(
            "cp candidate/crates/ivm/benches/bench_kotodama.rs", workflow
        )
        self.assertNotRegex(
            workflow,
            r"(?m)^\s*(?:cp|mv|rsync|install)\b[^\n]*"
            r"candidate/crates/ivm/benches/bench_kotodama\.rs",
        )
        provenance_marker = (
            "      - name: Require authenticated baseline provenance\n"
        )
        self.assertEqual(workflow.count(provenance_marker), 1)
        provenance_step = workflow.split(provenance_marker, 1)[1].split(
            "\n      - name:", 1
        )[0]
        self.assertIn(
            'policy["validate_baseline_provenance"]', provenance_step
        )
        self.assertIn(
            'policy["validate_revision_inventories"]', provenance_step
        )
        self.assertIn(
            'baseline_root=Path("baseline")', provenance_step
        )
        self.assertIn(
            "baseline/crates/ivm/benches/bench_kotodama.rs",
            provenance_step,
        )
        self.assertIn(
            "candidate/crates/ivm/benches/bench_kotodama.rs",
            provenance_step,
        )

        base_marker = "      - name: Measure base revision\n"
        self.assertEqual(workflow.count(base_marker), 1)
        self.assertLess(
            workflow.index(provenance_marker), workflow.index(base_marker)
        )
        self.assertLess(workflow.index(lock_marker), workflow.index(base_marker))
        base_step = workflow.split(base_marker, 1)[1].split(
            "\n      - name:", 1
        )[0]
        self.assertIn(
            "cargo bench --locked --jobs 1 -p ivm --bench bench_kotodama",
            base_step,
        )
        self.assertTrue(
            all(
                line.strip().startswith("cargo bench --locked --jobs 1 ")
                for line in base_step.splitlines()
                if line.strip().startswith("cargo bench ")
            )
        )
        self.assertEqual(base_step.count("--bench queries"), 1)
        self.assertIn("--bench queries --no-run --message-format=json-render-diagnostics", base_step)
        self.assertEqual(base_step.count("--measure-query-artifact"), 1)
        self.assertLess(base_step.index("--no-run"), base_step.index("--measure-query-artifact"))
        self.assertEqual(base_step.count('"$RUNNER_TEMP/frozen-query-build.jsonl"'), 2)

        self.assertIn(
            "-p iroha_core --features bench,iroha-core-tests --bench queries",
            base_step,
        )

        candidate_marker = "      - name: Measure candidate revision\n"
        self.assertIn("          CARGO_TARGET_DIR: ${{ github.workspace }}/target-kotodama-baseline", base_step)
        self.assertEqual(workflow.count("RUSTC_WRAPPER:"), 1)
        self.assertIn(
            "RUSTC_WRAPPER: ${{ github.workspace }}/candidate/scripts/kotodama_baseline_rustc.py",
            base_step,
        )
        self.assertIn("KOTODAMA_BASELINE_ROOT: ${{ github.workspace }}/baseline", base_step)
        self.assertIn('      - "scripts/kotodama_baseline_rustc.py"', workflow)
        for (crate, _), warning in runpy.run_path(
            str(ROOT / "scripts/kotodama_baseline_rustc.py")
        )["WARNINGS"].items():
            self.assertIn(f'"{crate}": "{warning}"', workflow)
        self.assertEqual(workflow.count(candidate_marker), 1)
        self.assertLess(
            workflow.index(lock_marker), workflow.index(candidate_marker)
        )
        candidate_step = workflow.split(candidate_marker, 1)[1].split(
            "\n      - name:", 1
        )[0]
        self.assertTrue(
            all(
                line.strip().startswith("cargo bench --locked --jobs 1 ")
                for line in candidate_step.splitlines()
                if line.strip().startswith("cargo bench ")
            )
        )
        self.assertIn("--bench queries -- typed_core_query_", candidate_step)
        self.assertIn(
            "-p iroha_core --features bench,iroha-core-tests --bench queries",
            candidate_step,
        )
        self.assertNotIn("KOTODAMA_BASE_FILTER", workflow)

        enforcement_marker = "      - name: Enforce five-percent ceiling\n"
        self.assertEqual(workflow.count(enforcement_marker), 1)
        enforcement_step = workflow.split(enforcement_marker, 1)[1].split(
            "\n      - name:", 1
        )[0]
        self.assertIn("--baseline-root ../baseline", enforcement_step)
        self.assertIn("--candidate-root .", enforcement_step)
        self.assertIn(
            '--expected-candidate-commit "${{ github.sha }}"',
            enforcement_step,
        )
        self.assertIn(
            '--json-output "$evidence/report.json"', enforcement_step
        )
        self.assertIn('tee "$evidence/checker.log"', enforcement_step)
        self.assertIn("set -euo pipefail", enforcement_step)
        self.assertNotRegex(enforcement_step, r"(^|\s)--baseline(?:\s|$)")
        self.assertNotIn("--write-baseline", enforcement_step)

        seal_marker = "      - name: Seal complete performance evidence\n"
        upload_marker = "      - name: Upload complete performance evidence\n"
        self.assertEqual(workflow.count(seal_marker), 1)
        self.assertEqual(workflow.count(upload_marker), 1)
        seal_step = workflow.split(seal_marker, 1)[1].split(
            "\n      - name:", 1
        )[0]
        self.assertIn(
            '"schema": "iroha.kotodama.performance.workflow.v1"', seal_step
        )
        self.assertIn('manifest = evidence / "SHA256SUMS"', seal_step)
        self.assertIn('("criterion", criterion)', seal_step)
        self.assertIn('("evidence", evidence)', seal_step)
        self.assertIn("non-regular evidence path", seal_step)
        self.assertLess(
            seal_step.index("if path.is_symlink():"),
            seal_step.index("if path.is_dir():"),
        )
        self.assertNotIn("|| true", seal_step)

        upload_step = workflow.split(upload_marker, 1)[1].split(
            "\n      - name:", 1
        )[0]
        self.assertIn(
            "uses: actions/upload-artifact@"
            "cf430e030ddbb5b0abf93d22962f4752f3646cd9",
            upload_step,
        )
        self.assertIn("target-kotodama-perf/criterion", upload_step)
        self.assertIn(
            "target-kotodama-perf/kotodama-perf-evidence", upload_step
        )
        self.assertIn("if-no-files-found: error", upload_step)
        self.assertIn("include-hidden-files: true", upload_step)
        self.assertIn("retention-days: 90", upload_step)

        marker = "      - name: Enforce complete artifact release gate\n"
        self.assertEqual(workflow.count(marker), 1)
        release_gate = workflow.split(marker, 1)[1]
        next_step = release_gate.find("\n      - name:")
        if next_step >= 0:
            release_gate = release_gate[:next_step]

        self.assertIn("scripts/regenerate_kotodama_goldens.py", release_gate)
        self.assertIn("--check", release_gate)
        self.assertIn(
            '--koto "$KOTODAMA_RELEASE_TOOLS/koto"', release_gate
        )
        self.assertIn(
            '--admission-tool "$KOTODAMA_RELEASE_TOOLS/ivm_artifact_admit"', release_gate
        )
        self.assertNotIn("--skip-runtime-manifest-check", release_gate)
        self.assertNotIn("--skip-contract-tests", release_gate)

        build_marker = "      - name: Build canonical Kotodama release tools\n"
        self.assertEqual(workflow.count(build_marker), 1)
        self.assertLess(
            workflow.index(enforcement_marker), workflow.index(seal_marker)
        )
        self.assertLess(
            workflow.index(seal_marker), workflow.index(upload_marker)
        )
        self.assertLess(
            workflow.index(upload_marker), workflow.index(build_marker)
        )
        build_step = workflow.split(build_marker, 1)[1].split(marker, 1)[0]
        self.assertIn(
            "cargo build --locked -p kotodama_toolchain --bin koto -p ivm_artifact_admission "
            "--features ivm_artifact_admission/dev-tools --bin ivm_artifact_admit",
            build_step,
        )
        self.assertIn("python3 scripts/check_kotodama_docs.py", build_step)
        self.assertIn(
            '--koto "$KOTODAMA_RELEASE_TOOLS/koto"', build_step
        )
        self.assertIn("bash scripts/check_no_legacy_codec.sh", workflow)
        self.assertIn("npm test --prefix javascript/iroha_js", workflow)


if __name__ == "__main__":
    unittest.main()
