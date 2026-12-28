"""Check gas model mutation rosters and require failures in the intended proof."""

import json
import runpy
import subprocess
from pathlib import Path

import pytest


@pytest.fixture(
    params=[
        "query", "argument", "subscription", "subscription_entry", "subscription_return",
        "trace", "core_return", "return_budget",
    ]
)
def checker(monkeypatch, request):
    scripts = Path(__file__).resolve().parents[1] / "formal"
    monkeypatch.syspath_prepend(str(scripts))
    script = {
        "subscription_return": "subscription",
        "core_return": "return",
        "return_budget": "return",
    }.get(request.param, request.param)
    result = runpy.run_path(str(scripts / f"kotodama_{script}_mutations.py"))
    if request.param == "subscription_return":
        result["MODEL"] = result["RETURN_MODEL"]
        result["MUTATIONS"] = result["RETURN_MUTATIONS"]
    if request.param == "return_budget":
        result["MODEL"] = result["BUDGET_MODEL"]
        result["MUTATIONS"] = result["BUDGET_MUTATIONS"]
    result["expected"], result["control"] = {
        "query": (12, "FreeQuantity"),
        "argument": (15, "FreeTable"),
        "subscription": (20, "SuppressBudgetTrap"),
        "subscription_entry": (9, "ReplaceFault"),
        "subscription_return": (10, "UnmeteredRefund"),
        "trace": (16, "Controller"),
        "core_return": (16, "FreeProof"),
        "return_budget": (11, "CutReserve"),
    }[request.param]
    return result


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
    step = workflow.split("- name: Replay Oracle gas and queue fixtures", 1)[1].split("- name:", 1)[0]
    assert "cargo test --locked -p iroha_core --lib" in step
    for case in (
        "fixed_context_preflight_matches_canonical_publication",
        "oracle_balance_query_matches_the_measured_budget_and_refund",
        "oracle_native_reservations_cover_metered_queues_and_refund_the_difference",
        "subscription_bill_fixed_plan_transfers_and_reschedules",
        "subscription_usage_recording_and_billing_use_nominal_quantities",
        "subscription_bill_failed_reschedules_and_records_invoice",
        "subscription_bill_suspends_after_max_failures",
        "subscription_json_failure_discards_only_the_staged_queue",
    ):
        assert case in step
    assert 'grep -F "::$case_name ... ok"' in step


def test_formal_ci_requires_prepared_gas_regressions():
    root = Path(__file__).resolve().parents[2]
    workflow = (root / ".github/workflows/formal_lean.yml").read_text(encoding="utf-8")
    for path in (
        "crates/ivm/src/numeric_v1.rs",
        "crates/iroha_primitives/src/numeric_abi.rs",
        "crates/kotodama_lang/src/samples/subscription_*.to",
    ):
        assert f'      - "{path}"' in workflow
    step = workflow.split("- name: Replay prepared Kotodama prices", 1)[1].split("- name:", 1)[0]
    assert "cargo test --locked -p kotodama_toolchain --bin koto -- gas::" in step
    for case in (
        "gas::tests::returned_core_quotes_keep_peak_unknown_and_charge_each_scall",
        "gas::counted::tests::transfer_and_break_preserve_the_saved_index_and_common_exit",
        "gas::page::tests::integer_reduction_uses_fresh_bytes_instead_of_the_guest_count",
        "gas::execution_tests::fixed_context_replies_bound_the_preflight_and_the_return",
        "gas::execution_tests::prepared_inputs_name_each_subscription_charge",
        "gas::execution_tests::subscription_documents_and_optional_effects_are_bounded_only_on_return",
    ):
        assert case in step
    assert 'grep -Fx "test $case_name ... ok" "$log"' in step
