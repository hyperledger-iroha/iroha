"""The three strict gates pass only when the ledger over finished workers has nothing open."""

import json
from pathlib import Path

import pytest

import check_parliament_ballot_resource_accounting as checker
import parliament_ballot_context_owners as context_owners
import parliament_ballot_diagnostic_accounting as diagnostic
import parliament_ballot_worker_obligations as ledger

GATES = {
    # Gate, its report, and the terms that it answers for.
    "checker": (checker, {"production_terms_remaining": list(checker.OPEN_TERMS), "complete_certificate": False},
                {ledger.SCHEDULE, ledger.WORKSPACE}),
    "context_owners": (context_owners, {"complete_workspace_certificate": False}, {ledger.WORKSPACE}),
    "diagnostic": (diagnostic, {"complete_workspace_certificate": False}, {ledger.WORKSPACE}),
}


@pytest.fixture
def decided(monkeypatch):
    """Replace the evidence with chosen decisions, and record which directory was asked for."""
    asked = []

    def install(remaining):
        def evaluate(workers, repo=ledger.ROOT):
            asked.append(workers)
            return {"terms_remaining": [term for term in checker.OPEN_TERMS if term in remaining],
                    "trusted_base": ["a premise"], "profile_qualified": False,
                    "obligations": [{"term": term, "obligation": "one", "closed": term not in remaining}
                                    for term in checker.OPEN_TERMS]}

        monkeypatch.setattr(ledger, "evaluate", evaluate)
        for module, report, _ in GATES.values():
            monkeypatch.setattr(module, "report", lambda report=report: dict(report))
        return asked

    return install


@pytest.mark.parametrize("gate", GATES)
@pytest.mark.parametrize("remaining", [(), (ledger.SCHEDULE,), (ledger.WORKSPACE,), checker.OPEN_TERMS])
def test_gate_follows_its_terms(decided, capsys, gate, remaining):
    asked = decided(remaining)
    module, _, terms = GATES[gate]
    complete = not terms & set(remaining)
    assert module.main(["--workers", "evidence", "--require-complete"]) == int(not complete)
    result = json.loads(capsys.readouterr().out)
    assert asked == [Path("evidence")]
    assert result.get("complete_certificate", result.get("complete_workspace_certificate")) is complete
    base = result["compiled_obligations"]["trusted_base"] if gate == "checker" else result["trusted_base"]
    assert base == ["a premise"]


@pytest.mark.parametrize("gate", GATES)
def test_gate_without_workers_stays_closed_to_qualification(monkeypatch, capsys, gate):
    module, report, _ = GATES[gate]
    # A report that claims completeness does not replace the ledger.
    monkeypatch.setattr(module, "report", lambda: {name: True for name in report})
    assert module.main(["--require-complete"]) == 1
    result = json.loads(capsys.readouterr().out)
    assert result.get("complete_certificate", result.get("complete_workspace_certificate")) is False


def test_checker_lists_exactly_the_terms_of_the_ledger(decided, capsys):
    decided((ledger.WORKSPACE,))
    assert checker.main([]) == 0
    result = json.loads(capsys.readouterr().out)
    assert result["production_terms_remaining"] == [ledger.WORKSPACE]
    assert {term for term, _ in ledger.OBLIGATIONS} == set(checker.OPEN_TERMS)
