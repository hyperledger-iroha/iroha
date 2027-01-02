"""Check gas model mutation rosters and require failures in the intended proof."""

import json
import runpy
import subprocess
from pathlib import Path

import pytest


@pytest.fixture(
    params=[
        "query", "argument", "subscription", "subscription_entry", "subscription_return",
        "trace", "oracle_trace", "native_queue", "core_return", "return_budget",
    ]
)
def checker(monkeypatch, request):
    scripts = Path(__file__).resolve().parents[1] / "formal"
    monkeypatch.syspath_prepend(str(scripts))
    script = {
        "subscription_return": "subscription",
        "native_queue": "oracle_trace",
        "core_return": "return",
        "return_budget": "return",
    }.get(request.param, request.param)
    result = runpy.run_path(str(scripts / f"kotodama_{script}_mutations.py"))
    if request.param == "native_queue":
        result["MODEL"] = result["QUEUE_MODEL"]
        result["MUTATIONS"] = result["QUEUE_MUTATIONS"]
    if request.param == "subscription_return":
        result["MODEL"] = result["RETURN_MODEL"]
        result["MUTATIONS"] = result["RETURN_MUTATIONS"]
    if request.param == "return_budget":
        result["MODEL"] = result["BUDGET_MODEL"]
        result["MUTATIONS"] = result["BUDGET_MUTATIONS"]
    result["expected"], result["control"] = {
        "query": (12, "FreeQuantity"),
        "argument": (15, "FreeTable"),
        "subscription": (21, "SuppressBudgetTrap"),
        "subscription_entry": (9, "ReplaceFault"),
        "subscription_return": (10, "UnmeteredRefund"),
        "trace": (16, "Controller"),
        "oracle_trace": (39, "IgnorePeak"),
        "native_queue": (7, "WrongRegister"),
        "core_return": (16, "FreeProof"),
        "return_budget": (11, "CutReserve"),
    }[request.param]
    return result


def test_oracle_subscription_mutations_target_the_expected_proofs(monkeypatch):
    scripts = Path(__file__).resolve().parents[1] / "formal"
    monkeypatch.syspath_prepend(str(scripts))
    checker = runpy.run_path(str(scripts / "kotodama_oracle_trace_mutations.py"))
    targets = {name: theorem for name, theorem, _, _ in checker["MUTATIONS"]}
    for name in (
        "SkipSubscriptionFloor",
        "KeepSubscriptionReserve",
        "WaiveSubscriptionPreflight",
        "RejectExactSubscription",
        "SettleLocalSubscription",
    ):
        assert targets[name] == "subscription_boundaries"
    assert targets["BillStickySuffix"] == "subscription_sticky"


def test_mutations_match_unique_fragments_and_proofs(checker):
    model = checker["MODEL"].read_text(encoding="utf-8")
    changes = checker["MUTATIONS"]
    flow = checker["flow"]
    variants = set()
    for _, theorem, old, new in changes:
        source = flow.mutate(model, old, new)
        assert source != model
        assert flow.theorem_lines(source, theorem)
        variants.add(source)
    assert len(variants) == len(changes) == len({row[0] for row in changes}) == checker["expected"]


@pytest.mark.parametrize("failure", ["accepted", "unrelated", "timeout", "wrong_claim"])
def test_checker_rejects_spurious_mutation_results(checker, monkeypatch, failure):
    flow = checker["flow"]
    (mutation,) = [row for row in checker["MUTATIONS"] if row[0] == checker["control"]]
    original = checker["MODEL"].read_text(encoding="utf-8")

    def simulate(cmd, **kwargs):
        if "--json" not in cmd:
            assert kwargs["check"] and cmd[-1] == str(checker["MODEL"])
            return subprocess.CompletedProcess(cmd, 0)
        path = Path(cmd[-1])
        assert path != checker["MODEL"]
        source = path.read_text(encoding="utf-8")
        assert source == flow.mutate(original, *mutation[2:])
        if failure == "accepted":
            return subprocess.CompletedProcess(cmd, 0, "", "")
        body = flow.theorem_lines(source, mutation[1])
        text = "Tactic `decide` proved that the proposition False is false"
        message = {
            "fileName": str(path),
            "pos": {"line": 1 if failure == "unrelated" else body.start},
            "severity": "error",
            "data": {"timeout": "timeout", "wrong_claim": "unsolved goals"}.get(failure, text),
        }
        return subprocess.CompletedProcess(cmd, 1, json.dumps(message), "")

    monkeypatch.setattr(subprocess, "run", simulate)
    with pytest.raises(RuntimeError, match=checker["control"]):
        flow.check_model(checker["MODEL"], (mutation,))
    assert checker["MODEL"].read_text(encoding="utf-8") == original


def test_formal_ci_checks_measured_core_paths():
    root = Path(__file__).resolve().parents[2]
    workflow = (root / ".github/workflows/formal_lean.yml").read_text(encoding="utf-8")
    for path in (
        "crates/iroha_core/src/**",
        "crates/iroha_primitives/src/json.rs",
        "crates/ivm/src/ivm.rs",
        "crates/ivm/src/ivm/register_logging.rs",
    ):
        assert f'      - "{path}"' in workflow
    for name, module in (
        ("query", "QueryBudget"),
        ("argument", "ArgumentInstall"),
        ("observer", "ObserverBudget"),
        ("subscription", "SubscriptionBudget"),
        ("subscription", "SubscriptionReturn"),
        ("loop", "LoopProgress"),
        ("loop", "ReductionBudget"),
        ("subscription_entry", "SubscriptionEntry"),
        ("dispatch", "Dispatch"),
        ("trace", "TraceBudget"),
        ("payment_window", "PaymentWindow"),
        ("payment_window", "PaymentWindowCases"),
        ("oracle_trace", "OracleTrace"),
        ("oracle_trace", "NativeQueue"),
        ("counted", "CountedBudget"),
        ("return", "CoreReturn"),
        ("return", "ReturnBudget"),
        ("state", "StateRead.Budget"),
        ("state", "StateRead.AccessLog"),
        ("state", "StateRead"),
    ):
        script = f"scripts/formal/kotodama_{name}_mutations.py"
        assert f'      - "{script}"' in workflow
        assert workflow.index("lake build --wfail Kotodama") < workflow.index(
            f"lake env leanchecker Kotodama.{module}\n"
        ) < workflow.index(f"lake env python3 -B ../../{script}")
    assert '      - "scripts/tests/kotodama_dispatch_mutations_test.py"' in workflow
    assert "python3 -B -m pytest -q scripts/tests/kotodama_dispatch_mutations_test.py" in workflow
    _assert_named_results(workflow, "Oracle gas and queue fixtures", 'iroha_core --lib -- --exact "${cases[@]}"', (
        "smartcontracts::ivm::host::tests::fixed_context_preflight_matches_canonical_publication",
        "smartcontracts::ivm::host::tests::oracle_balance_query_matches_the_measured_budget_and_refund",
        "smartcontracts::ivm::host::tests::oracle_gas_tests::oracle_native_reservations_cover_metered_queues_and_refund_the_difference",
        "smartcontracts::ivm::host::tests::oracle_gas_tests::oracle_ordered_queue_matches_the_lean_threshold_and_net_charge",
        "smartcontracts::ivm::host::tests::oracle_gas_tests::oracle_mixed_queue_matches_lean_at_both_funding_boundaries",
        "smartcontracts::ivm::host::tests::oracle_gas_tests::oracle_bounded_quotes_match_core_preparation",
        "smartcontracts::ivm::host::tests::oracle_gas_tests::oracle_sysvar_payload_uses_the_schedule_and_saturates",
        "smartcontracts::ivm::host::tests::oracle_gas_tests::oracle_batch_preflights_the_aggregate_price_before_queueing",
        "smartcontracts::ivm::host::tests::oracle_gas_tests::oracle_lock_open_charges_the_instruction_and_the_full_custody_tlv",
        "smartcontracts::ivm::host::tests::oracle_gas_tests::oracle_reserve_minimum_agrees_with_production_preparation",
        "smartcontracts::ivm::host::tests::subscription_bill_fixed_plan_transfers_and_reschedules",
        "smartcontracts::ivm::host::tests::subscription_bill_short_reserve_rolls_back_all_five_priced_instructions",
        "smartcontracts::ivm::host::tests::subscription_plan_metadata_rejects_negative_usage_unit_price",
        "smartcontracts::ivm::host::tests::subscription_usage_recording_and_billing_use_nominal_quantities",
        "smartcontracts::ivm::host::tests::subscription_bill_failed_reschedules_and_records_invoice",
        "smartcontracts::ivm::host::tests::subscription_bill_suspends_after_max_failures",
        "smartcontracts::ivm::host::tests::subscription_json_failure_discards_only_the_staged_queue",
        "smartcontracts::ivm::host::output_measurement_tests::staged_effects_restore_the_prefix_and_accounting_before_a_successful_retry",
        "smartcontracts::ivm::host::output_measurement_tests::refused_staged_suffix_retains_the_budget_fault_and_no_partial_effects",
        "smartcontracts::ivm::host::output_measurement_tests::interrupted_staged_syscall_keeps_the_prior_effect_and_prevents_export",
        "smartcontracts::ivm::host::tests::subscription_json_distinguishes_document_limit_from_local_refusal",
        "smartcontracts::ivm::host::tests::local_refusal_subscription_usage_arguments_defer",
        "smartcontracts::ivm::host::tests::local_refusal_subscription_metadata_readings_defer",
    ))


def test_formal_ci_requires_prepared_gas_regressions():
    root = Path(__file__).resolve().parents[2]
    workflow = (root / ".github/workflows/formal_lean.yml").read_text(encoding="utf-8")
    for path in (
        "crates/ivm/src/numeric_v1.rs",
        "crates/iroha_primitives/src/numeric_abi.rs",
        "crates/kotodama_lang/src/samples/subscription_*.to",
    ):
        assert f'      - "{path}"' in workflow
    _assert_named_results(workflow, "prepared Kotodama prices",
                          "kotodama_toolchain --bin koto -- gas:: verify::tests::lean_", (
        "gas::counted::tests::transfer_and_break_preserve_the_saved_index_and_common_exit",
        "gas::execution_tests::gas_bound_covers_numeric_calls_sums_and_counted_loops",
        "verify::tests::lean_report_checks_directory_and_filename_aliases_on_the_output_volume",
        "verify::tests::lean_report_cannot_replace_an_export",
        "verify::tests::lean_requires_a_term_for_every_proved_goal",
        "verify::tests::lean_exports_only_certified_goals_of_partial_reports",
        "verify::tests::lean_source_and_bytecode_with_the_same_stem_both_survive",
        "verify::tests::lean_names_are_unique_after_sanitization_and_case_folding",
        "gas::page::tests::integer_reduction_uses_fresh_bytes_instead_of_the_guest_count",
        "gas::execution_tests::fixed_context_replies_bound_the_preflight_and_the_return",
        "gas::execution_tests::prepared_inputs_name_each_subscription_charge",
        "gas::tests::returned_core_quotes_keep_peak_unknown_and_charge_each_scall",
        "gas::execution_tests::subscription_documents_and_optional_effects_are_bounded_only_on_return",
    ))


def test_formal_ci_tracks_oracle_and_proof_inputs():
    root = Path(__file__).resolve().parents[2]
    workflow = (root / ".github/workflows/formal_lean.yml").read_text(encoding="utf-8")
    paths = workflow.split("  pull_request:\n    paths:\n", 1)[1].split("  workflow_dispatch:", 1)[0]
    for name in (
        "crates/iroha_data_model/src/block/consensus/root_fees.rs",
        "crates/ivm/src/core_host.rs", "crates/ivm/src/json.rs", "crates/ivm/src/oracle.rs",
        "crates/ivm/src/execution_summary.rs", "crates/ivm/src/value_record.rs",
        "crates/ivm/src/value_record/**",
        "crates/ivm/src/gas.rs", "crates/ivm/src/gas/**", "crates/ivm/src/value_utilities.rs",
        "crates/ivm/src/value_utilities/**", "crates/ivm_abi/src/json.rs",
        "crates/ivm/tests/gas_schedule_hash.rs", "crates/ivm/tests/grouped/group_03.rs",
        "crates/kotodama_toolchain/src/bin/koto/verify.rs", "crates/kotodama_verify/**",
        "crates/kotodama_toolchain/src/koto_test_driver.rs",
        "crates/kotodama_toolchain/src/koto_test_driver_tests.rs",
        "crates/kotodama_toolchain/src/koto_test_driver_source_set.rs",
        "crates/kotodama_lang/src/session.rs", "crates/kotodama_lang/src/linker.rs",
        "crates/kotodama_lang/src/driver.rs", "crates/kotodama_lang/src/linker/multifile_tests.rs",
        "scripts/qualify_kotodama.py", "scripts/tests/qualify_kotodama_test.py",
    ):
        assert f'      - "{name}"' in paths.splitlines()
    assert "          python3 -B -m pytest -q scripts/tests/qualify_kotodama_test.py" in workflow.splitlines()


@pytest.mark.parametrize("title, command, cases", [
    ("Oracle prices", 'ivm --lib -- oracle_schedule_ schedule_hash_binds_ "${cases[@]}"', (
        "gas::tests::schedule_hash_binds_domain_version_opcode_order_and_costs",
        "gas::tests::schedule_hash_binds_every_named_host_formula_parameter_and_order",
        "gas::tests::schedule_hash_binds_the_complete_live_ledger_query_formula",
        "gas::tests::schedule_hash_binds_the_complete_live_vrf_formula",
        "gas::tests::schedule_hash_binds_vrf_syscalls_to_the_vrf_formula_family",
        "gas::tests::schedule_hash_binds_every_ledger_query_syscall_to_its_formula_family",
        "gas::tests::schedule_hash_binds_every_staged_metering_phase_name_tag_and_order",
        "gas::tests::schedule_hash_binds_exhaustive_syscall_metering_records",
        "gas::prepared::tests::schedule_hash_binds_every_prepared_input_and_its_name",
        "gas::tests::oracle_schedule_binds_prepared_and_measured_inputs",
        "gas::tests::oracle_schedule_binds_each_extra_price_and_limit",
        "gas::tests::oracle_schedule_binds_all_native_rates_and_quote_fields",
        "gas::tests::oracle_schedule_rejects_registry_without_native_prices",
        "core_host::tests::oracle_schedule_json_reservation_and_debit_include_the_prepared_option_size",
        "value_utilities::tests::oracle_schedule_utility_bounds_match_the_prepared_inputs",
        "host::tests::oracle_schedule_abort_quote_enforces_the_prepared_descriptor_cap",
        "host::tests::execution_summary_and_merkle_quotes_match_actual_costs",
        "value_record::materialize_tests::funded_arguments_install_once_without_public_input_transport_or_record_decode",
        "value_record::materialize_tests::funded_return_transfer_uses_explicit_escrow_and_preserves_call_descriptors",
        "value_record::materialize_tests::empty_captured_root_is_metered_and_selection_invalidates_preparation",
        "value_record::materialize_tests::funded_return_copy_retries_original_record_after_pool_shrink_and_guest_capacity_failure",
    )),
    ("Oracle schedule golden", "ivm --test ivm_group_03 -- gas_schedule_hash:: --show-output", (
        "gas_schedule_hash::candidate_metering_cannot_replace_a_live_schedule",
        "gas_schedule_hash::candidate_classifies_the_read_and_every_changed_quote",
        "gas_schedule_hash::schedule_hash_matches_expected_digest",
        "gas_schedule_hash::schedule_opcode_set_has_no_duplicates",
    )),
    ("Kotodama test discovery", 'kotodama_toolchain --lib -- --exact "${cases[@]}"', (
        "koto_test_driver::tests::target_and_standalone_discovery_agree_on_nested_test_fragments",
        "koto_test_driver::tests::target_discovery_keeps_plain_modules_and_diagnoses_invalid_sources",
        "koto_test_driver::tests::target_discovery_separates_sibling_suites_and_rejects_unowned_fragments",
    )),
    ("Kotodama runtime projections", 'kotodama_lang --lib -- --exact "${cases[@]}"', (
        "driver::tests::output_name_check_uses_the_retained_parent",
        "linker::multifile_tests::linked_projection_keeps_standalone_test_helpers_in_the_harness",
        "linker::multifile_tests::linked_projection_excludes_test_includes_imports_and_error_metadata",
        "session::named_host_session_tests::test_frontends_check_the_production_projection_in_each_host_profile",
        "session::named_host_session_tests::test_runtime_uses_requested_coverage_and_compares_the_deployable_image",
    )),
    ("isolated Kotodama certificates", "kotodama_verify --test obligations -- --show-output", (
        "certificate_checks_have_private_lake_projects",
        "lean_accepts_the_exported_certificates",
    )),
])
def test_formal_ci_requires_each_named_rust_result(title, command, cases):
    root = Path(__file__).resolve().parents[2]
    workflow = (root / ".github/workflows/formal_lean.yml").read_text(encoding="utf-8")
    _assert_named_results(workflow, title, command, cases)


def _assert_named_results(workflow, title, command, cases):
    marker = f"      - name: Replay {title}\n"
    assert workflow.count(marker) == 1
    step = workflow.split(marker, 1)[1].split("\n      - ", 1)[0]
    assert "shell: bash\n        run: |\n          set -euo pipefail\n" in step
    names = step.split("          cases=(\n", 1)[1].split("\n          )", 1)[0]
    assert tuple(names.split()) == cases
    invocation = f'cargo test --locked -p {command} --test-threads=1 --format=pretty --color=never | tee "$log"'
    assert f"          {invocation}" in step.splitlines()
    assert '          for case_name in "${cases[@]}"; do' in step.splitlines()
    assert '            test "$(grep -Fxc "test $case_name ... ok" "$log")" -eq 1' in step.splitlines()
    if title == "Oracle schedule golden":
        # The conformance runner has its own checkout and no Lean build from the proof job.
        conformance = workflow.split("\n  conformance:\n", 1)[1]
        build = "working-directory: formal/lean\n        run: lake build --wfail Kotodama.NativeQueue"
        assert conformance.index("*install_pinned_lean") < conformance.index(build) < conformance.index(marker)
        replay = """          expected="$RUNNER_TEMP/oracle-native.lean.txt"
          observed="$RUNNER_TEMP/oracle-native.rust.txt"
          (cd formal/lean && lake env lean --run tools/KotodamaNativeQueue.lean) > "$expected"
          grep '^oracle-native ' "$log" > "$observed"
          test "$(wc -l < "$observed")" -eq 51
          diff -u "$expected" "$observed"
"""
        assert step.rstrip().endswith(replay.rstrip())
    if title == "isolated Kotodama certificates":
        assert workflow.index("lake build --wfail Kotodama") < workflow.index(marker) < workflow.index("\n  conformance:")
        assert "          (cd formal/lean && lake --version)" in step.splitlines()
        assert '          if grep -Fq "the exported certificates were not checked" "$log"; then' in step.splitlines()
        assert "          grep -Ex '[1-9][0-9]* exported certificates' \"$log\"" in step.splitlines()
