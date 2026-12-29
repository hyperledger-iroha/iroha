"""Mutate the authenticated child administrator verifier and its actual instruction dispatch."""

import importlib
import subprocess
from pathlib import Path

import pytest


@pytest.fixture(scope="module")
def verifier():
    import sys

    sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    module = importlib.import_module("parliament_child_admin_refinement")
    return module, module.source_items()


def test_child_schedule_projects_with_the_committed_engine(verifier):
    module, items = verifier
    program = module.generate(items)
    assert "c.projects .committed s.selection (rustDue s index cs.effective) cs" in program
    assert program == module.OUTPUT.read_text()


@pytest.mark.parametrize(("item", "original", "alternate", "lean"), [
    ("verify", "self.plan.root != state.root", "self.plan.root == state.root", "cert.plan.root ≠ m.root"),
    ("verify", "self.signatures.len() <", "self.signatures.len() <=", "cert.sigs.length > m.policy.threshold"),
    ("verify", "height >= self.plan.valid_until", "height > self.plan.valid_until", "height ≤ cert.plan.validUntil"),
    ("verify", "state.next_nonce == u64::MAX", "state.next_nonce != u64::MAX", "m.nextNonce = u64Max"),
    ("sig", "pair[0].signer < pair[1].signer", "pair[0].signer <= pair[1].signer", "decide (a ≤ b)"),
    ("prepare", ".checked_add(1)", ".checked_add(2)", "m.nextNonce + 2"),
    ("prepare", "distance < notice.blocks", "distance <= notice.blocks", "cs.effective - s.height > notice.blocks"),
    ("notice_for", "policy.disable", "policy.activation", "if cs.disables then p.activation"),
    ("endorsements", "endorsed.len() >= threshold", "endorsed.len() > threshold", "keys.eraseDups.length > need"),
    ("capture_token", "items.len() != 1", "items.len() == 1", "s.count ≠ 1"),
    ("consume", "source.digest != digest", "source.digest == digest", "digest ≠ k.fingerprint cert"),
])
def test_comparison_and_nonce_are_source_derived(verifier, item, original, alternate, lean):
    module, items = verifier
    assert items[item].count(original) == 1
    changed = module.generate({**items, item: items[item].replace(original, alternate)})
    assert lean in changed
    assert changed != module.OUTPUT.read_text()


@pytest.mark.parametrize(("item", "original", "alternate"), [
    ("dispatch", "direct::consume(state, Self::WIRE_ID, &self)?;", ""),
    ("dispatch", "*state.world.runtime_child_admin_state.get_mut() = Some(committed);", ""),
    ("prepare", "if projection.spartan_cutover {", "if !projection.spartan_cutover {"),
    ("prepare", "committed.policy.notice.support_window_blocks", "NonZeroU64::MIN"),
    ("prepare", "record.status = ChangeSetStatusV1::Cancelled(height);", ""),
    ("identity", "return Err(rejected(\"the Universal root uses SORA Parliament\"));", "unreachable!()"),
    ("sig", ".verify(&signed.signer, &bytes)", ".verify(&signed.signer, &[])"),
])
def test_unchecked_effect_or_authority_is_rejected(verifier, item, original, alternate):
    module, items = verifier
    assert items[item].count(original) == 1
    with pytest.raises(subprocess.CalledProcessError):
        module.generate({**items, item: items[item].replace(original, alternate)})
