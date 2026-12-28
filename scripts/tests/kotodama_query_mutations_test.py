"""Check the query, argument installation and subscription mutation rosters and theorem-local failure classification."""

import json
import runpy
import subprocess
from pathlib import Path

import pytest


@pytest.fixture(params=["query", "argument", "subscription", "subscription_entry"])
def checker(monkeypatch, request):
    scripts = Path(__file__).resolve().parents[1] / "formal"
    monkeypatch.syspath_prepend(str(scripts))
    result = runpy.run_path(str(scripts / f"kotodama_{request.param}_mutations.py"))
    result["expected"], result["control"] = {
        "query": (12, "FreeQuantity"),
        "argument": (15, "FreeTable"),
        "subscription": (20, "SuppressBudgetTrap"),
        "subscription_entry": (9, "ReplaceFault"),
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
        ("subscription_entry", "SubscriptionEntry"),
        ("dispatch", "Dispatch"),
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
