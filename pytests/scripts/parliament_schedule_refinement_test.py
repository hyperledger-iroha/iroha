"""Mutate timeline, staged lookups, transition ordering, local errors and the schedule write."""

import importlib
from pathlib import Path
import subprocess

import pytest


@pytest.fixture(scope="module")
def gate():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("parliament_schedule_refinement")


@pytest.fixture(scope="module")
def source(gate):
    return gate.sources()


@pytest.mark.parametrize(("name", "old", "new", "translated"), [
    ("admit", "record.change_set.effective_height < change.effective_height", "record.change_set.effective_height <= change.effective_height", True),
    ("admit", "record.status == ChangeSetStatusV1::Scheduled", "record.status != ChangeSetStatusV1::Scheduled", True),
    ("admit", "(record.change_set.effective_height, **id)", "(**id, record.change_set.effective_height)", False),
    ("admit", "norito::core::reserve_decode_allocation(bytes)?;", "", False),
    ("admit", "staged.extend(applied.published);", "", False),
    ("admit", "meets = applied.selection;", "", False),
    ("admit", "apply_checked(change, &meets, &lookup)?", "apply_checked(change, current, &lookup)?", False),
    ("admit", "enabled_with_definitions(&meets, &lookup)", "enabled_with_definitions(current, &lookup)", False),
    ("transition", "previous,\n        &applied.selection,", "current,\n        &applied.selection,", False),
    ("staged", "self.added.get(id).or_else(|| self.published.definition(id))", "self.published.definition(id)", False),
    ("error_class", "ExecutionAttemptError::Deferred(original)", "ExecutionAttemptError::Rejected(rejected(error))", False),
    ("decode_deferral", "error, crypto_public_key_decode_deferred", "error, |_| None", False),
    ("classify", ".local_refusal()", ".ignored_refusal()", False),
    ("classify", ".or_else(|| key_parser_unavailable(error.error()))", "", False),
    ("missing_parser", "CryptoImplementationUnavailable(original)", "UnsupportedAlgorithm(original)", False),
    ("parser_error", "algorithm.as_static_str() == *name", "algorithm.as_static_str() != *name", False),
    ("parser_error", "CryptoOperation::ParsePublicKey", "CryptoOperation::Verify", False),
    ("window_check", ".checked_add(width.get())", ".saturating_add(width.get())", False),
    ("cutover", "owner(previous) == Some(next)", "owner(previous) != Some(next)", False),
    ("policy_owner", "notice.validate().map_err(invalid)?;", "", False),
    ("enact", "upgrade_policy(state)?.support_window_blocks", "NonZeroU64::MIN", False),
    ("enact", "if spartan {", "if !spartan {", False),
    ("enact", "blocks: 1,", "blocks: 2,", True),
    ("enact", "notice: proposal.notice,", "notice: RuntimeNoticeV1::default(),", False),
    ("enact", "record_review(&mut state.world, id, change, height)", "record_review(&mut state.world, id, change, 0)", False),
])
def test_schedule_source_contract(gate, source, name, old, new, translated):
    assert source[name].count(old) == 1
    mutated = {**source, name: source[name].replace(old, new)}
    if translated:
        assert gate.generate(mutated) != gate.OUTPUT.read_text()
    else:
        with pytest.raises(subprocess.CalledProcessError):
            gate.generate(mutated)
