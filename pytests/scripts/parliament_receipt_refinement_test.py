"""The receipt correspondence gate checks mutation order, limits and refusal paths."""

import importlib
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture(scope="module")
def gate():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(ROOT / "scripts/formal"))
        yield importlib.import_module("parliament_receipt_refinement")


@pytest.fixture(scope="module")
def rules(gate):
    return gate.lean_rules()


def test_installed_custody_program(gate, rules):
    gate.match_rust_tokens(gate.sources(), rules, ROOT)


@pytest.mark.parametrize(("method", "before", "after"), [
    ("status", "ExecutionFailed,", "ExecutionFailed, Another,"),
    ("new", "receipts: Vec::new()", "receipts: vec![receipt]"),
    ("validate", " | GovernanceAttemptStatusV1::Superseded", " | GovernanceAttemptStatusV1::Active"),
    ("fits", "self.receipts.len()", "0"),
    ("count_fits", "< u64::from", "<= u64::from"),
    ("check_next", "receipt.anchor.position <=", "receipt.anchor.position <"),
    ("check_next", "held.borrow().governance_attempt_id == receipt.governance_attempt_id", "false"),
    ("check_next", "receipt.validate().map_err(Error::Receipt)?;", ""),
    ("check_next", "receipt.anchor.timestamp_ms != timestamp_ms", "false"),
    ("check_next", "canonical_frame_len(receipt)", "canonical_frame_len(&height)"),
    ("check_next", "Self::count_fits(previous.len())", "true"),
    ("validate_ordered", "receipts.first()", "receipts.last()"),
    ("validate_ordered", "first.anchor.height", "receipt.anchor.height"),
    ("validate_ordered", "first.anchor.timestamp_ms", "receipt.anchor.timestamp_ms"),
    ("validate_ordered", "receipts.iter().enumerate()", "receipts.iter().enumerate().skip(1)"),
    ("validate_ordered", "&receipts[..index]", "&receipts[..0]"),
    ("validate_ordered", ")?;", ");"),
    ("admit", "self.height, self.timestamp_ms", "receipt.anchor.height, receipt.anchor.timestamp_ms"),
    ("admit", "&self.receipts, &receipt", "&[], &receipt"),
    ("admit", "&receipt)?;", "&receipt);"),
    ("admit", "try_reserve(1)", "try_reserve(0)"),
    ("admit", "self.receipts.push(receipt);", ""),
    ("count", "= 16;", "= 17;"),
    ("frame", "= 1024;", "= 1023;"),
    ("finish", "self.receipts", "Vec::new()"),
])
def test_changed_receipt_rules_are_rejected(gate, rules, method, before, after):
    actual = gate.sources()[method]
    assert actual.count(before) == 1
    with pytest.raises(ValueError, match="Rust items differ"):
        gate.match_rust_tokens({method: actual.replace(before, after)}, {method: rules[method]}, ROOT)


def test_publishing_before_reservation_is_detected(gate, rules):
    actual = gate.sources()["admit"]
    push = "self.receipts.push(receipt);"
    check = "Self::check_next("
    assert actual.count(push) == actual.count(check) == 1
    body = actual.replace(push, "").replace(check, push + check)
    with pytest.raises(ValueError, match="Rust items differ"):
        gate.match_rust_tokens({"admit": body}, {"admit": rules["admit"]}, ROOT)
