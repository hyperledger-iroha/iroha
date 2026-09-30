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
    def test_private_observer_custody_is_selected_once_and_runs_in_priority_partition(self):
        groups = {
            "taira_public_reset::runtime_clients::tests": (
                "rendered_clients_bind_exact_identity_and_hide_input_secret_on_error",
            ),
            "taira_public_reset::executor_model::tests": (
                "validator_client_origins_require_exact_private_candidate_sockets",
                "historical_validator_origins_are_inert_signed_custody_metadata",
            ),
            "taira_public_reset::host::tests": (
                "validator_guest_public_host_identity_is_bounded_and_preserves_exact_key_hash",
            ),
            "taira_public_reset::host::dispatcher_transition::prepare::topology::tests": (
                "topology_candidate_uses_native_private_origin_without_operationalizing_retained_alias",
                "topology_candidate_rejects_substituted_probe_and_client_sockets",
            ),
            "taira_public_reset::deployment_profile::tests": (
                "deployment_profile_binds_private_observer_to_all_five_ssh_host_pins",
            ),
            "taira_dataspace_deploy::profile::tests": (
                "retained_profile_export_requires_explicit_observer_routing_cli",
                "retained_profile_export_observes_private_guest_and_skips_remote_observation",
                "retained_profile_export_rejects_unobserved_or_malformed_private_host_and_mixed_routes",
            ),
            "taira_dataspace_deploy::finality::tests": (
                "deployment_observer_routing_requires_explicit_mode_and_canonical_host_pin",
                "deployment_observer_routing_rejects_missing_duplicate_and_mixed_origins",
                "deployment_peer_clients_require_exact_guest_host_before_requests",
                "deployment_remote_peer_clients_never_observe_local_guest_host",
            ),
        }
        required = tuple(f"{module}::{leaf}"
                         for module, leaves in groups.items() for leaf in leaves)
        for scope in ("basic", "full"):
            selected = GATE.qualification_stages(scope)
            early, later = GATE.partition_priority_stages(
                selected["cli"], test_names=GATE.PRIORITY_CLI_TESTS)
            for test in required:
                with self.subTest(scope=scope, test=test):
                    self.assertEqual(names(selected["cli"]).count(test), 1)
                    self.assertEqual(sum(names(stages).count(test)
                                         for stages in selected.values()), 1)
                    self.assertEqual(names(early).count(test), 1)
                    self.assertNotIn(test, names(later))
            self.assertNotIn(
                "taira_public_reset::executor_model::tests::validator_public_origins_require_distinct_canonical_https_roots",
                names(selected["cli"]))

    def test_native_proof_flow_features_are_explicit_and_excluded_from_shipping(self):
        def features(harnesses):
            arguments = GATE.native_harness_selection(harnesses)
            self.assertLessEqual(arguments.count("--features"), 1)
            return (arguments[arguments.index("--features") + 1].split(",")
                    if "--features" in arguments else [])

        both = ["iroha_data_model/transparent_api", "fastpq_prover/dev-tools"]
        for harnesses, expected in (
            (("data-model",), both[:1]),
            (("proof-flows",), both[1:]),
            (("data-model", "proof-flows"), both),
            (("proof-flows", "data-model"), both),
            (("cli",), []),
        ):
            with self.subTest(harnesses=harnesses):
                self.assertEqual(features(harnesses), expected)
        shipping = GATE.shipping_harnesses(SOURCE.parent.parent)
        self.assertEqual(features(shipping), [])
        plans = []
        for scope in ("basic", "full"):
            _, selections, _ = GATE.native_harness_plan(
                GATE.qualification_stages(scope), shipping)
            plans.append(selections)
            self.assertIn("proof-flows", selections)
            self.assertEqual(features(selections), both)
        self.assertEqual(plans[0], plans[1])
        self.assertEqual(GATE.HARNESS_TARGETS["proof-flows"][3],
                         ["-p", "fastpq_prover", "--test", "fastpq_integration"])
        for invalid in ((), ("unknown",), ("proof-flows", "proof-flows")):
            with self.subTest(invalid=invalid), self.assertRaises(GATE.CheckError):
                GATE.native_harness_selection(invalid)

    def test_current_refactored_test_modules_are_selected_once_in_both_scopes(self):
        groups = (
            ("core", "state::carrier_preparation::tests::state_acquisition_drop_tests",
             "state::acquisition_fixture_tests::state_acquisition_drop_tests", (
                 "pristine_stage_refusal_releases_membership_before_world_notification",
                 "complete_state_block_drop_releases_membership_before_world_notification",
                 "pristine_stage_panic_releases_healthy_membership_before_world_notification",
                 "acquired_runtime_result_drop_releases_membership_before_world_notification",
             )),
            ("core-zk", "debug_backend_tests", "preverify_tests", (
                "preverify_rejects_retired_ivm_stark_relation_before_dedup",
            )),
            ("cli", "tests", "tests::canonical_reads", (
                "account_permission_list_reads_complete_effective_fanout_before_global_pagination",
                "account_permission_list_rejects_partial_or_non_effective_pages_without_output",
                "account_permission_list_rejects_zero_pagination_before_http",
                "account_permission_list_propagates_server_page_cap_rejection",
                "transaction_get_uses_exact_authenticated_details_and_preserves_rejection",
                "ledger_asset_get_uses_exact_singular_query_and_preserves_missing_asset_diagnostic",
            )),
        )
        for scope in ("basic", "full"):
            selected = GATE.qualification_stages(scope)
            for harness, retired_module, current_module, leaves in groups:
                selected_names = names(selected[harness])
                for leaf in leaves:
                    current = f"{current_module}::{leaf}"
                    with self.subTest(scope=scope, harness=harness, test=current):
                        self.assertEqual(selected_names.count(current), 1)
                        self.assertEqual(sum(names(stages).count(current)
                                             for stages in selected.values()), 1)
                        self.assertNotIn(f"{retired_module}::{leaf}", selected_names)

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
