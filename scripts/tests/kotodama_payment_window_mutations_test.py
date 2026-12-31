"""Exercise payment proof registration and the order of its negative controls."""

import runpy
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = Path("scripts/formal/kotodama_payment_window_mutations.py")
MODEL = ROOT / "formal/lean/Kotodama/PaymentWindow.lean"
EXPECTED = (
    ("SignedWithoutController", "charge_bound"),
    ("DropController", "rejected_exact"),
    ("BillUnspentGas", "rejected_exact"),
    ("DiscardRetryBurn", "pending_prefix"),
    ("IgnoreSenderPrincipal", "payment_window"),
    ("IgnoreSenderFee", "payment_window"),
    ("IgnoreReceiverFee", "payment_window"),
    ("EntryFour", "run_path"),
    ("SkipRefund", "run_path"),
    ("IgnoreLastLimit", "prefix_bound"),
    ("IgnoreArtifactBurn", "rejected_exact"),
    ("LoseArtifactRefund", "artifact_rejection"),
    ("ServeRejectedApplication", "reaches_driver"),
)
APPLICATION_MODEL = ROOT / "formal/lean/Kotodama/DirectBudget.lean"
APPLICATION_EXPECTED = (
    ("FreeArtifactWork", "checked"),
    ("FreeArtifactController", "checked"),
    ("KeepAbandonedArtifact", "checked"),
    ("ForceArtifactCharge", "checked"),
    ("PublishRejectedArtifact", "checked"),
    ("PublishOverflow", "checked"),
)
RESERVATION_EXPECTED = (
    ("IgnoreSignedRecordCap", "reservation_bound"),
    ("IgnoreBlockRecordCap", "reservation_bound"),
    ("ForgetEarlierWrite", "reservation_bound"),
    ("DropAdmittedWrite", "reservation_prefix"),
    ("KeepDeniedWrite", "reservation_denied"),
    ("SkipRecordDenial", "reservation_denied"),
    ("FreeRecordPrefix", "reservation_refund"),
    ("RefundAdmittedWrite", "reservation_refund"),
    ("ChargeDeniedWrite", "denied_prefix"),
    ("PublishDeniedWrite", "denied_prefix"),
    ("RecordsOnSkippedVM", "skipped_records"),
)
GROUPS = (
    ("", MODEL, EXPECTED),
    ("APPLICATION_", APPLICATION_MODEL, APPLICATION_EXPECTED),
    ("RESERVATION_", MODEL, RESERVATION_EXPECTED),
)


@pytest.mark.parametrize(("prefix", "model", "expected"), GROUPS)
def test_unique_edits_target_the_reviewed_payment_proofs(monkeypatch, prefix, model, expected):
    monkeypatch.syspath_prepend(str(ROOT / SCRIPT.parent))
    checker = runpy.run_path(str(ROOT / SCRIPT))
    assert checker[prefix + "MODEL"] == model
    changes = checker[prefix + "MUTATIONS"]
    assert tuple(mutation[:2] for mutation in changes) == expected
    original = model.read_text(encoding="utf-8")
    variants = set()
    for _, theorem, old, new in changes:
        source = checker["flow"].mutate(original, old, new)
        assert checker["flow"].theorem_lines(source, theorem)
        variants.add(source)
    assert len(variants) == len(expected)


@pytest.mark.parametrize("target", range(len(GROUPS)))
def test_entry_point_propagates_a_surviving_mutation(monkeypatch, target):
    monkeypatch.syspath_prepend(str(ROOT / SCRIPT.parent))
    checker = runpy.run_path(str(ROOT / SCRIPT))
    seen = []

    def fail(model, changes):
        index = len(seen)
        prefix, expected, _ = GROUPS[index]
        assert model == expected
        assert changes == checker[prefix + "MUTATIONS"]
        seen.append(model)
        if index == target:
            raise RuntimeError("payment mutation survived")

    monkeypatch.setattr(checker["flow"], "check_model", fail)
    monkeypatch.setattr(sys, "argv", [str(SCRIPT)])
    with pytest.raises(RuntimeError, match="payment mutation survived"):
        runpy.run_path(str(ROOT / SCRIPT), run_name="__main__")
    assert seen == [model for _, model, _ in GROUPS[: target + 1]]


def test_payment_proofs_belong_to_the_checked_project_and_workflow():
    project = (ROOT / "formal/lean/Kotodama.lean").read_text(encoding="utf-8").splitlines()
    workflow = (ROOT / ".github/workflows/formal_lean.yml").read_text(encoding="utf-8")
    tests = Path(__file__).resolve().relative_to(ROOT).as_posix()
    assert f'      - "{tests}"' in workflow
    assert f"python3 -B -m pytest -q {tests}\n" in workflow
    for module in ("PaymentWindow", "PaymentWindowCases"):
        assert project.count(f"import Kotodama.{module}") == 1
        assert workflow.count(f"lake env leanchecker Kotodama.{module}\n") == 1
    assert workflow.count(f"lake env python3 -B ../../{SCRIPT.as_posix()}\n") == 1
