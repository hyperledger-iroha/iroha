"""Structural shapes and evidence replay, with no proof generation or timing."""

import pytest

from check_parliament_ballot_canonical_resources_test import observed
import parliament_ballot_worker_shapes as shapes

probe = shapes.probe


def structure():
    """Match the structural widths only. These are deliberately unauthenticated bytes."""
    sortition = shapes.join([bytes(n) for n in (8, 4, 4, 4, 12, 8, 4)])
    fields = (bytes(8), b"", sortition, *(bytes(n) for n in (81, 126, 4, 4, 2, 2, 2, 2, 4, 2)))
    return shapes.Context(bytes(118), bytes(64), bytes(64), (), bytes(64), fields)


def test_sweep_covers_every_size_and_policy_axis():
    scheduled = shapes.shapes()
    assert len(scheduled) == len(set(scheduled)) == 1320
    assert {n for n, *rest in scheduled if rest == [10, 17, 2]} == set(range(3, 1001))
    for n in (3, 1000):
        assert len([k for k in scheduled if k[0] == n]) == 9 * 18
    for k in ((2, 2, 1, 1), (1001, 2, 1, 1), (3, 11, 1, 1), (3, 2, 17, 1)):
        with pytest.raises(ValueError):
            shapes.synthesize(structure(), k)


@pytest.mark.parametrize("key", [(3, 2, 1, 1), (4, 3, 9, 1), (500, 9, 9, 2), (1000, 10, 17, 2)])
def test_synthesis_checks_cell_boundaries_and_recomputes_derived_fields(key):
    value = shapes.synthesize(structure(), key)
    raw = value.write()
    assert shapes.Context.read(raw) == value and value.shape == key
    assert len(raw) == shapes.allocations.wire.context_bytes(*key[:3])
    assert value.commitments == tuple(sorted(set(value.commitments)))
    assert all(len(item) == 128 for item in value.commitments)
    bodies = [shapes.split(row) for row in shapes.sequence(value.policy[1])]
    assert [(int.from_bytes(row[0], "little"), int.from_bytes(row[1], "little")) for row in bodies[-2:]] == [
        (8, 1), (9, 1)]
    for index in (7, 31, -1):
        other = bytearray(raw)
        other[index] ^= 1
        with pytest.raises(ValueError, match="canonical"):
            shapes.Context.read(bytes(other))


def test_minimal_lengths_and_bond_boundaries():
    for n in (0, 127, 128, 16383, 16384):
        assert shapes.split(shapes.join([bytes(n)])) == [bytes(n)]
    for item in (b"\x80\x00", b"\x80", b"\x03xx", b"\x80" * 10):
        with pytest.raises(ValueError):
            shapes.split(item)
    for item in (b"", bytes(8) + b"\x00"):
        with pytest.raises(ValueError):
            shapes.sequence(item)
    assert shapes.bond(9, 1) == 2**64 - 1
    assert shapes.bond(9, 2) == 2**71 - 1
    assert shapes.bond(17, 2) == 2**128 - 1


def trace(requests):
    """Emit a valid all-live placement, then release in reverse order."""
    arena = probe.Buddy(alignment=16384)
    allocations, frees = [], []
    for i, (_, size, align) in enumerate(requests):
        offset = arena.allocate(str(i), size, align)
        word = size << 8 | align.bit_length() - 1
        allocations.append(probe.EVENT.pack(word, offset))
        frees.append(probe.EVENT.pack(word, offset | 1))
    return b"".join(allocations + list(reversed(frees)))


def test_input_owners_are_live_until_the_last_two_releases():
    child = probe.Case("original", b"a", b"bc", (), 0, "accepted", "complete")
    raw = trace([("envelope", 1, 1), ("context", 2, 1), ("work", 3, 1)])
    shapes.input_lifetimes(raw, child)
    width = probe.EVENT.size
    first, second, work, done, context, envelope = [raw[i:i + width] for i in range(0, len(raw), width)]
    for wrong in (first + second + work + done + envelope + context,
                  first + second + context + second + work + done + context + envelope,
                  trace([("envelope", 1, 2), ("context", 2, 1)]),
                  trace([("envelope", 1, 1), ("context", 3, 1)])):
        probe.read_journal(wrong)  # Balanced buddy transitions alone cannot establish input lifetime.
        with pytest.raises(ValueError, match="input"):
            shapes.input_lifetimes(wrong, child)
    for wrong in (b"", raw[:-1], bytes(probe.JOURNAL_BYTES + width)):
        with pytest.raises(ValueError, match="input"):
            shapes.input_lifetimes(wrong, child)
    empty = probe.Case("empty", b"", b"bc", (), 1, "rejected", "envelope_decode")
    shapes.input_lifetimes(trace([("context", 2, 1)]), empty)
    refused = probe.Case("no_work_budget", b"a", b"bc", ("--units", "0"), 2, "admission_rejected", "work_budget")
    shapes.input_lifetimes(b"", refused)
    with pytest.raises(ValueError, match="before reservation"):
        shapes.input_lifetimes(raw, refused)


def test_sweep_replays_raw_evidence_and_detects_changed_context_or_journal(monkeypatch):
    key = (3, 9, 2, 1)
    monkeypatch.setattr(shapes, "shapes", lambda: [key])
    envelope = bytes(shapes.allocations.ENVELOPE)
    original = shapes.synthesize(structure(), (3, 2, 1, 1)).write()
    context = shapes.synthesize(structure(), key).write()
    journal = trace(shapes.allocations.requests(*key, "stamp"))
    _, counters = probe.replay_journal(journal)
    child = probe.Case("shape", envelope, context, (), 1, "rejected", "stamp")
    budget = (64 << 20) - probe.strict_json(observed(child).stdout)["workspace_reserved_bytes"]
    raw = observed(child, dict(counters, stack_observed_bytes=64, native_storage_enforced=False,
                               native_allowance_bytes=budget)).supervisor_evidence
    row = {"shape": list(key), "context_sha256": probe.digest(context), "journal_sha256": probe.digest(journal),
           "journal_hex": journal.hex(), "supervisor": raw, "difference": None}
    data = {"schema": "parliament-ballot-worker-shapes-v1", "worker_sha256": "binary",
            "base_context_sha256": probe.digest(original), "envelope_sha256": probe.digest(envelope), "rows": [row]}
    assert shapes.check(data, "binary", original, envelope) == {
        "shapes": 1, "largest_stamp_prefix_bytes": counters["arena_max_block_end"],
        "largest_stamp_total_block_bytes": counters["arena_total_block_bytes"],
        "largest_stamp_stack_sample_bytes": 64, "stamp_native_observations": 0,
        "largest_stamp_native_bytes": None,
        "all_shape_combinations_observed": False}
    for heap, mapping in ((0, 0), (1, 16384)):
        counted = observed(child, dict(counters, stack_observed_bytes=64, native_storage_enforced=False,
                                      native_allowance_bytes=budget, native_malloc_bytes=heap,
                                      native_mapping_bytes=mapping)).supervisor_evidence
        facts = shapes.check({**data, "rows": [{**row, "supervisor": counted}]}, "binary", original, envelope)
        assert facts["stamp_native_observations"] == 1 and facts["largest_stamp_native_bytes"] == heap + mapping
    for field, changed in (("context_sha256", "wrong"), ("journal_hex", ""), ("difference", "hidden"),
                           ("shape", [3, 9, 2, True]), ("supervisor", {**raw, "timeout": True})):
        with pytest.raises(ValueError):
            shapes.check({**data, "rows": [{**row, field: changed}]}, "binary", original, envelope)
    for rows in ([], [row, row]):
        with pytest.raises(ValueError, match="every scheduled"):
            shapes.check({**data, "rows": rows}, "binary", original, envelope)
    with pytest.raises(ValueError, match="another worker"):
        shapes.check(data, "wrong", original, envelope)
