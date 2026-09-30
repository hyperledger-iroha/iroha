#!/usr/bin/env python3
"""Pure exact-census controls for the early Taira native regression partition."""

import importlib.util
from pathlib import Path
import unittest


SOURCE = Path(__file__).resolve().parents[1] / "taira_release_check.py"
SPEC = importlib.util.spec_from_file_location("taira_release_check", SOURCE)
GATE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(GATE)


def names(stages):
    return tuple(name for _, tests in stages for name in tests)


class PriorityPartitionTests(unittest.TestCase):
    def test_current_availability_lane_and_payload_custody_are_selected_once_in_both_scopes(self):
        required = (
            "sumeragi::executor::publication_tests::availability_encoding_refusal_retains_original_header_qc_and_execution",
            "sumeragi::certified_chain::tests::certified_reader_rejects_missing_foreign_and_corrupt_signed_availability",
            "sumeragi::lanes::merge::tests::leader_proposal_preserves_local_storage_error_instead_of_omitting_lane_work",
            "sumeragi::driver::tests::kernel::core_discard_routes_the_same_authorized_keep_set_to_payload_lifetime",
        )
        for scope in ("basic", "full"):
            selected = GATE.qualification_stages(scope)
            for test in required:
                with self.subTest(scope=scope, test=test):
                    self.assertEqual(names(selected["core"]).count(test), 1)
                    self.assertEqual(sum(names(stages).count(test)
                                         for stages in selected.values()), 1)

    def test_current_definition_and_consensus_guards_are_selected_once_in_both_scopes(self):
        replacements = {
            "daemon": {
                "tests::manifest_crypto_checks::consensus_config_caps_use_canonical_v2_fields":
                    "tests::manifest_crypto_checks::consensus_config_caps_use_canonical_fields",
            },
            "cli": {
                "taira_dataspace_deploy::tests::init_rejects_policy_drift_and_parses_explicit_caps":
                    "taira_dataspace_deploy::tests::definition_command_rejects_retired_inputs_and_policy_drift",
                "taira_dataspace_deploy::tests::saved_zero_budget_stops_before_journal_or_client_access":
                    "taira_dataspace_deploy::definition::tests::zero_budget_stops_before_journal_or_client_access",
            },
        }
        for scope in ("basic", "full"):
            selected = GATE.qualification_stages(scope)
            for harness, mappings in replacements.items():
                selected_names = names(selected[harness])
                for retired, current in mappings.items():
                    with self.subTest(scope=scope, harness=harness, test=current):
                        self.assertEqual(selected_names.count(current), 1)
                        self.assertNotIn(retired, selected_names)

    def test_first_boot_custody_and_readiness_are_mandatory_in_both_scopes(self):
        required = {
            "cli": GATE.RECORD_INITIALIZATION_CLI_STAGES + GATE.DOCTOR_READINESS_STAGES,
            "daemon": GATE.RECORD_INITIALIZATION_DAEMON_STAGES,
            "core": GATE.RECORD_INITIALIZATION_CORE_STAGES,
        }
        self.assertEqual(names(required["cli"]).count(
            "taira_public_reset::host::record_initialization::tests::retained_initialization_completion_requires_file_and_namespace_durability"
        ), 1)
        for scope in ("basic", "full"):
            with self.subTest(scope=scope):
                selected = GATE.qualification_stages(scope)
                for harness, stages in required.items():
                    selected_names = names(selected[harness])
                    for test in names(stages):
                        self.assertEqual(selected_names.count(test), 1, (harness, test))
                self.assertEqual(GATE.HARNESS_TARGETS["daemon"][3],
                                 ["-p", "irohad", "--lib"])
                self.assertTrue(set(names(required["daemon"]))
                                <= set(names(GATE.DAEMON_STARTUP_STAGES)))
                self.assertTrue(set(names(required["core"]))
                                <= set(names(GATE.CORE_STARTUP_STAGES)))

    def test_both_scopes_preserve_the_complete_native_census(self):
        for scope in ("basic", "full"):
            with self.subTest(scope=scope):
                scoped = GATE.qualification_stages(scope)
                cli_first, cli_later = GATE.partition_priority_stages(
                    scoped["cli"], test_names=GATE.PRIORITY_CLI_TESTS)
                torii_first, torii_later = GATE.partition_priority_stages(
                    scoped["torii-unit"], stage_labels=GATE.PRIORITY_TORII_STAGE_LABELS)
                self.assertEqual(names(cli_first), GATE.PRIORITY_CLI_TESTS)
                self.assertEqual(tuple(label for label, _ in torii_first),
                                 GATE.PRIORITY_TORII_STAGE_LABELS)
                for original, first, later in (
                    (scoped["cli"], cli_first, cli_later),
                    (scoped["torii-unit"], torii_first, torii_later),
                ):
                    full = names(original)
                    self.assertEqual(len(full), len(set(full)))
                    self.assertEqual(set(names(first)) & set(names(later)), set())
                    self.assertCountEqual(names(first) + names(later), full)
                    self.assertTrue(all(tests for _, tests in first + later))
                original_total = sum(len(names(stages)) for stages in scoped.values())
                replacement_total = (original_total - len(names(scoped["cli"]))
                                     - len(names(scoped["torii-unit"]))
                                     + len(names(cli_first)) + len(names(cli_later))
                                     + len(names(torii_first)) + len(names(torii_later)))
                self.assertEqual(replacement_total, GATE.selected_regression_count(scope))

    def test_missing_or_duplicate_selectors_fail_closed(self):
        stages = (("one", ("test.one", "test.two")), ("two", ("test.three",)))
        with self.assertRaises(GATE.CheckError):
            GATE.partition_priority_stages(stages, test_names=("test.missing",))
        with self.assertRaises(GATE.CheckError):
            GATE.partition_priority_stages(stages, stage_labels=("missing",))
        with self.assertRaises(GATE.CheckError):
            GATE.partition_priority_stages(stages, test_names=("test.one", "test.one"))
        with self.assertRaises(GATE.CheckError):
            GATE.partition_priority_stages(stages, stage_labels=("one", "one"))
        with self.assertRaises(GATE.CheckError):
            GATE.partition_priority_stages((("one", ("test.one",)),
                                            ("two", ("test.one",))), test_names=("test.one",))
        with self.assertRaises(GATE.CheckError):
            GATE.partition_priority_stages((("one", ("test.one",)),
                                            ("one", ("test.two",))), stage_labels=("one",))

    def test_reduced_census_runs_every_selected_case_early_when_selector_is_absent(self):
        stages = (("synthetic", ("test.one", "test.two")),)
        for selectors in ({"test_names": ("test.missing",)},
                          {"stage_labels": ("missing",)}):
            with self.subTest(selectors=selectors):
                early, deferred = GATE.partition_priority_stages(
                    stages, whole_census_if_absent=True, **selectors)
                self.assertEqual(early, stages)
                self.assertEqual(deferred, ())


if __name__ == "__main__":
    unittest.main()
