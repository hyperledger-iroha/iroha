"""Check that the G3 source lowering follows production control flow and rejects unknown effects."""

import importlib
from pathlib import Path

import pytest


def test_g3_translation_tracks_transaction_order_and_failure_recovery(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    g3 = importlib.import_module("parliament_g3_refinement")
    source = g3.source_items(g3.ROOT)
    checked = g3.lower(source)
    assert checked == g3.OUTPUT.read_text()

    # Move the public mutation before a fallible call. A refused receipt now leaves
    # the newly applied world visible in the generated failure branch.
    admit = "results.admit(receipt).map_err(Error::Results)?;"
    apply = "self.apply_prepared();"
    reordered = source["physical"].replace(apply, "").replace(admit, f"{apply}\n    {admit}")
    changes = g3.lower({**source, "physical": reordered})
    assert changes != checked
    assert changes.index("let world := rustStateApplyPrepared h world tx") < changes.index("if !c.admitReceipt receipt")

    # Keeping the original effect child after rejection exposes arbitrary partial writes.
    fresh = "tx = state.try_transaction().map_err(PassError::Storage)?;"
    dirty = source["prepare"].replace("drop(tx);", "").replace("\n                " + fresh, "")
    changes = g3.lower({**source, "prepare": dirty})
    assert "guard h.failureChild" not in changes
    assert "let tx := { tx with record := dirty }" in changes
    assert "let tx := before\n        guard h.markingAllowed" not in changes

    missing = source["world"].replace("self.parliament_anonymous_attempts.apply();", "")
    changes = g3.lower({**source, "world": missing})
    assert "let world := { world with terminal := tx.terminal }" not in changes

    # Neither a nonempty transfer nor a second commit hidden in a scratch branch
    # is a permitted, unprojected effect after table publication.
    for mutation in ("self.event_scratch.internal = self.external_event_buf;",
                     "self.parliament_anonymous_runtime_enactments.apply();"):
        recycling = "self.event_scratch.internal = self.internal_event_buf;"
        assert source["world"].count(recycling) == 1
        with pytest.raises(ValueError, match="outside the checked lowering grammar"):
            g3.lower({**source, "world": source["world"].replace(recycling, mutation)})

    missing_catalog = source["world"].replace("self.dataspace_catalog.apply();", "")
    with pytest.raises(ValueError, match="outside the checked lowering grammar"):
        g3.lower({**source, "world": missing_catalog})

    extra = source["physical"].replace(apply, f"unchecked_publish(); {apply}")
    with pytest.raises(ValueError, match="outside the checked lowering grammar"):
        g3.lower({**source, "physical": extra})

    # Only the transaction's pre-reserved observations may move into the block before apply.
    handoff = ".append(pending_public_lane_slash_observability);"
    assert source["prepared"].count(handoff) == 1
    substituted = source["prepared"].replace(handoff, ".append(other_observations);")
    with pytest.raises(ValueError, match="outside the checked lowering grammar"):
        g3.lower({**source, "prepared": substituted})


@pytest.mark.parametrize(("before", "after"), [
    ("axt_next_handle_counters,", "other_counters: axt_next_handle_counters,"),
    ("world.axt_handle_counters.touched_entries()", "world.other_counters.touched_entries()"),
    ("(change.before, change.after)", "(change.after, change.before)"),
    ("before.authorization_generation() == after.authorization_generation()", "true"),
    ("after.next() > before.next()", "after.next() >= before.next()"),
    ("axt_next_handle_counters.get_mut(change.key)", "axt_next_handle_counters.get_mut(other_key)"),
    ("*next = after.next();", "*next = before.next();"),
    ("*next = after.next();", "*next = after.next(); world.apply();"),
])
def test_prepared_requires_exact_block_counter_projection(monkeypatch, before, after):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    g3 = importlib.import_module("parliament_g3_refinement")
    source = g3.source_items(g3.ROOT)
    assert source["prepared"].count(before) == 1
    with pytest.raises(ValueError, match="outside the checked lowering grammar"):
        g3.lower({**source, "prepared": source["prepared"].replace(before, after)})


@pytest.mark.parametrize(("item", "before", "after"), [
    ("recognized", "TAIRA_2536_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1",
     "TAIRA_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1"),
    ("recognized", "self.plan != [0; 32]", "true"),
    ("prepare", "!= Some(*bootstrap)", ".map(|b| b.plan) != Some(bootstrap.plan)"),
    ("prepare", "tx.network_id,", "other_network,"),
])
def test_bootstrap_requires_both_recognition_and_the_deployments_exact_authority(
        monkeypatch, item, before, after):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    g3 = importlib.import_module("parliament_g3_refinement")
    source = g3.source_items(g3.ROOT)
    assert source[item].count(before) == 1
    with pytest.raises(ValueError, match="outside the checked lowering grammar"):
        g3.lower({**source, item: source[item].replace(before, after)})


@pytest.mark.parametrize(("item", "before", "after"), [
    ("prepare", "sccp::authenticate(&mut tx, &attempt, id, at)?", "untrusted()"),
    ("prepare", "approved.enact(&mut tx)?", "approved.enact(&mut other)?"),
    ("store_pass", "put_governance_proposal", "put_other_proposal"),
    ("sccp_proposal", "ParliamentBallotPurposeV1::Qualified(_)", "ParliamentBallotPurposeV1::CandidateTesting(_)"),
    ("authenticate", "policy_opening(tx, attempt, certificate)?", "at"),
    ("sccp_enact", "governance::require_parliament_attempt(tx)", "Ok(())"),
    ("sccp_enact", "tx.ensure_execution_ready().map_err(PassError::Execution)?;", ""),
])
def test_sccp_branch_requires_exact_original_authority(monkeypatch, item, before, after):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    g3 = importlib.import_module("parliament_g3_refinement")
    source = g3.source_items(g3.ROOT)
    assert source[item].count(before) == 1
    with pytest.raises(ValueError, match="outside the checked lowering grammar"):
        g3.lower({**source, item: source[item].replace(before, after)})


def test_compiled_publisher_replays_in_lean(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    importlib.import_module("parliament_g3_publication_replay").replay()


@pytest.mark.parametrize(("original", "changed"), [
    ("results.admit(receipt).map_err(Error::Results)?;",
     "let _ = results.admit(receipt).map_err(Error::Results);"),
    ("self.ensure_execution_ready().map_err(Error::Execution)?;",
     "self.ensure_execution_ready().map_err(|_| Error::Execution(ivm::ExecutionDeferral::LocalInvariantViolation.into()))?;"),
])
def test_compiled_publisher_detects_changed_refusal(monkeypatch, original, changed):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    probe = importlib.import_module("parliament_g3_publication_replay")
    read = probe.read_body

    def mutated(*args):
        method = read(*args)
        assert method.count(original) == 1
        return method.replace(original, changed)

    monkeypatch.setattr(probe, "read_body", mutated)
    with pytest.raises(ValueError, match="unexpected call order or error"):
        probe.replay()
