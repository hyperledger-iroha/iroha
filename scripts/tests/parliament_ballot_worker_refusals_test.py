"""Supplementary worker controls on structural bytes and a test-only supervisor."""
from dataclasses import replace
from pathlib import Path

import pytest

from check_parliament_ballot_canonical_resources_test import observed
from parliament_ballot_worker_shapes_test import structure, trace
import parliament_ballot_worker_obligations as ledger
import parliament_ballot_worker_refusals as controls

wire, probe = controls.wire, controls.probe


def original():
    fields = [bytes(n) for n in (64, 4, 128, 64, 64, 33, 233_012)]
    envelope = wire.frame("AnonymousBallotEnvelopeV1", wire.join([bytes(32), wire.join(fields)]))
    context = wire.synthesize(structure(), (3, 2, 1, 1)).write()
    source = probe.Case("original", envelope, context, (), 0, "accepted", "complete")
    journal = trace([("envelope", len(envelope), 1), ("context", len(context), 1), ("fixture", 1, 1)])
    return source, journal, probe.replay_journal(journal)[1]


def test_nonzero_limits_and_semantic_changes_preserve_framing():
    source, _, stats = original()
    peak = stats["arena_peak_block_bytes"]
    values = controls.cases(source, peak)
    assert controls.semantic_cases(source) == values[4:11]
    first, second = [controls.block_bytes(n, 1) for n in source.lengths]
    assert [int(c.options[1]) for c in values[:4]] == [first - 1, first + second - 1, peak - 1, peak]
    assert [c.code for c in values] == [73, 73, 73, 0, 1, 1, 4, 4, 4, 1, 1, 3, 3, 3, 3]
    assert all(c.lengths == source.lengths for c in values[:9])
    for child in values[4:9]:
        for field, kind in (("envelope", "AnonymousBallotEnvelopeV1"), ("context", "AuthenticatedBallotContextV1")):
            raw = getattr(child, field)
            assert wire.frame(kind, raw[wire.HEADER:]) == raw
            diff = sum(x != y for x, y in zip(raw[wire.HEADER:], getattr(source, field)[wire.HEADER:]))
            assert diff == int((field == "context") == (child.stage == "context_check"))
    fields = wire.split(source.context[wire.HEADER:])
    for child, index in zip(values[6:9], (2, 3, 8), strict=True):
        changed = wire.split(child.context[wire.HEADER:])
        assert [i for i, (a, b) in enumerate(zip(fields, changed, strict=True)) if a != b] == [index]
        short = fields.copy()
        short[index] = short[index][:-1]
        malformed = replace(source, context=wire.frame("AuthenticatedBallotContextV1", wire.join(short)))
        with pytest.raises(ValueError, match="canonical V1 framing"):
            controls.semantic_cases(malformed)
    for child, length in zip(values[9:11], (233_011, 233_013), strict=True):
        assert child.context == source.context and child.stage == "envelope_decode"
        payload = child.envelope[wire.HEADER:]
        assert wire.frame("AnonymousBallotEnvelopeV1", payload) == child.envelope
        fields = wire.split(wire.split(payload)[1])
        assert [len(field) for field in fields] == [64, 4, 128, 64, 64, 33, length]
        with pytest.raises(ValueError, match="canonical V1 framing"):
            controls.cases(replace(source, envelope=child.envelope), peak)
    assert {(c.staging_input, c.stage) for c in values[11:]} == {
        (part, stage) for part in ("envelope", "context") for stage in ("staging_open", "staging_not_regular")}
    for wrong in (True, 0, peak - 1, first + second, 33 << 20):
        with pytest.raises(ValueError, match="heap peak"):
            controls.cases(source, wrong)
    for invalid in (replace(source, code=1), replace(source, envelope=b"x" + source.envelope[1:])):
        with pytest.raises(ValueError):
            controls.cases(invalid, peak)


def test_supplement_replays_all_children_and_rejects_edited_budgets(tmp_path, monkeypatch):
    source, journal, stats = original()
    folder = tmp_path / "accel"
    folder.mkdir()
    worker = folder / "canonical_resource_probe"
    worker.write_bytes(b"test-only")
    mode = ledger.Mode(tmp_path, "accel")
    base = folder / "campaign/s3-valid"
    base.mkdir(parents=True)
    probe.save_json(base / "manifest.json", {"network_id": "one", "body_instance_id": "two"})
    (base / "journal.bin").write_bytes(journal)
    mode.campaign = [{"fixture": "s3-valid", "case": source, "report": stats, "journal": base / "journal.bin"}]
    monkeypatch.setattr(ledger, "FIXTURES", {"s3-valid": 3})
    monkeypatch.setattr(ledger, "Mode", lambda *args: mode)
    expected = controls.cases(source, stats["arena_peak_block_bytes"])

    def run(command, *, input_bytes, timeout):
        path = Path(command[-1])
        child, = (c for c in expected if c.name == path.parent.name)
        assert input_bytes == sum(child.lengths) and timeout == 120
        if child.code == 3:
            for kind, arg in zip(("envelope", "context"), command[1:3], strict=True):
                if child.staging_input != kind:
                    assert Path(arg).read_bytes() == getattr(source, kind)
                elif child.stage == "staging_open":
                    assert not Path(arg).exists()
                else:
                    assert Path(arg).is_dir()
            return observed(child)
        if child.code == 73:
            return observed(child)
        raw = trace([("envelope", len(child.envelope), 1), ("context", len(child.context), 1), ("fixture", 1, 1)])
        path.write_bytes(raw)
        _, counters = probe.replay_journal(raw)
        budget = (64 << 20) - probe.strict_json(observed(child).stdout)["workspace_reserved_bytes"]
        return observed(child, dict(counters, stack_observed_bytes=64, native_storage_enforced=False,
                                    native_allowance_bytes=budget, heap_limit_bytes=(
                                        stats["arena_peak_block_bytes"] if child.code == 0 else 32 << 20)))

    monkeypatch.setattr(probe.supervisor, "run", run)
    assert controls.main(["--worker", str(worker)]) == 0
    assert [r["case"] for r in mode.boundaries] == list(expected)
    for child in expected[11:]:
        root = folder / "refusals/s3-valid" / child.name
        input_path = root / f"{child.staging_input}.norito"
        if input_path.is_dir():
            input_path.rmdir()
        input_path.write_bytes(b"")
        with pytest.raises(ValueError, match="unexpected input|expected an empty directory"):
            ledger.replay_case(root, child, mode.json("campaign/s3-valid/manifest.json"), worker)
        input_path.unlink()
        if child.stage == "staging_not_regular":
            input_path.mkdir()
    with pytest.raises(FileExistsError):
        controls.collect(mode)
    case = expected[2]
    root = folder / "refusals/s3-valid" / case.name
    path = root / "invocation.json"
    path.write_text(path.read_text().replace(case.options[1], "0"))
    with pytest.raises(ValueError, match="invocation differs"):
        ledger.replay_case(root, case, mode.json("campaign/s3-valid/manifest.json"), worker)
    del mode.boundaries
    with pytest.raises(ValueError, match="changed file"):
        _ = mode.boundaries
