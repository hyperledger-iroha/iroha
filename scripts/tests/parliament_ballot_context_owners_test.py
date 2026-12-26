"""Check serial decode lifetimes against all raw sequence count pairs.

Run with Python 3.11+ and pytest against the checkout. No worker or network.
"""

from copy import deepcopy
import json
from pathlib import Path

import pytest

import parliament_ballot_context_owners as model


@pytest.fixture(scope="module")
def phases():
    workspace = model.workspace
    return workspace.canonical_phases(workspace.typed_retained(model.ROOT), workspace.wire.report(model.ROOT))


def test_count_domain_and_lifetime_order_follow_the_ordinary_decoder():
    ballot = model.ROOT / "crates/iroha_data_model/src/governance"
    context = (ballot / "anonymous_ballot/context.rs").read_text()
    fields = context.split("pub struct AuthenticatedBallotContextV1 {", 1)[1].split("}", 1)[0]
    assert fields.index("pub commitments: Vec<") < fields.index("pub policy: FrozenBallotPolicyV1")
    assert "MAX_SEALED_SEATS_V1: u16 = 1_000" in (ballot / "anonymous_ballot.rs").read_text()
    assert "PARLIAMENT_BODIES_V1: [ParliamentBody; 10]" in (ballot / "types.rs").read_text()
    assert "MAX_SEALED_SEATS_V1 as usize + crate::governance::types::PARLIAMENT_BODIES_V1.len()" in context
    policy = (ballot / "anonymous_ballot/policy.rs").read_text()
    fields = policy.split("pub struct FrozenBallotPolicyV1 {", 1)[1].split("}", 1)[0]
    assert fields.index("pub required_bodies: Vec<") < fields.index("pub sortition_policy: FrozenSortitionPolicyV1")
    assert "pub minimum_citizenship_bond: Quantity" in policy
    core = (model.ROOT / "crates/norito/src/core.rs").read_text()
    prefix = core.split("pub fn read_seq_len_slice", 1)[1].split("\n}", 1)[0]
    assert "enforce_decode_sequence_length(count)?" in prefix
    source = core.split("fn read_sequence_source(", 1)[1].split("\n}", 1)[0]
    assert source.index("read_seq_len_slice(bytes)?") < source.index("header.plan()")
    values = core.split("fn decode_sequence_values<T>", 1)[1].split("\n}", 1)[0]
    assert (values.index("read_sequence_source(") < values.index("try_decode_vec_with_capacity(plan.spans.len())")
            < values.index("visit_sequence_plan(") < values.index("out.push(value)") < values.index("Ok((out, used))"))


def test_zero_minimum_and_exact_magnitude_owners():
    assert model.count_layouts(0, 0, 0) == {
        "commitments": (0, 0), "required_bodies": (0, 0, 0), "bond": (0, 0, 0)}
    assert model._totals((0, 0, 0)) == {
        "requested_upper_bytes": 0, "buddy_upper_bytes": 0, "simultaneous_owner_count_upper": 0}
    for small in range(1, 5):
        assert model.count_layouts(small, small, 1) == {
            "commitments": (512, 128), "required_bodies": (512, 256, 128), "bond": (512, 256, 0)}
    for limbs in range(65):
        windows = model.count_layouts(10, 1_000, limbs)
        assert windows["commitments"] == (1280, 320)
        assert windows["required_bodies"] == (1280, 64000, 32000)
        assert windows["bond"] == (1280, 64000, 0 if limbs < 2 else limbs * 8)
        assert model._totals(windows["bond"])["simultaneous_owner_count_upper"] == 2 + (limbs >= 2)


@pytest.mark.parametrize("counts", [
    (-1, 0, 0), (0, -1, 0), (0, 0, -1), (1001, 0, 0), (0, 1001, 0), (0, 0, 65),
    (1000, 11, 1), (505, 506, 0), (True, 2, 0), (1, 1.5, 0), (0, 0, False),
])
def test_invalid_counts_are_outside_the_domain(counts):
    with pytest.raises(ValueError, match="raw context count"):
        model.count_layouts(*counts)


def test_every_raw_count_pair_has_the_reported_separate_maxima(phases):
    # Independent full enumeration, including empty, noncanonical and
    # subsequently rejected sequence sizes. Avoid the model's row shortcut.
    def storage(count, width):
        if count == 0:
            return 0, 0
        size = (4 if count < 4 else count) * width
        return size, 1 << (size - 1).bit_length()

    result = model.refine(phases)
    bodies = [(m, *storage(m, 64), *storage(m, 32)) for m in range(1001)]
    pairs = 0
    rows = {key: [0, 0, 0] for key in ("commitments", "required_bodies", "bond")}
    for n in range(1001):
        c, cb = storage(n, 128)
        s, sb = storage(n, 32)
        for m, b, bb, t, tb in bodies:
            if n + m > 1010:
                continue
            pairs += 1
            for key, requested, rounded, live in (
                ("commitments", c + s, cb + sb, 2 * bool(n)),
                ("required_bodies", c + b + t, cb + bb + tb, bool(n) + 2 * bool(m)),
                ("bond", c + b + 512, cb + bb + 512, bool(n) + bool(m) + 1),
            ):
                peak = rows[key]
                peak[0] = max(peak[0], requested)
                peak[1] = max(peak[1], rounded)
                peak[2] = max(peak[2], live)
    assert result["count_pairs"] == pairs == 511_456
    assert rows == {"commitments": [160000, 163840, 2], "required_bodies": [128960, 180224, 3],
                    "bond": [129152, 164352, 3]}
    assert result["windows"] == {
        key: {"requested_upper_bytes": req, "buddy_upper_bytes": buddy, "simultaneous_owner_count_upper": live}
        for key, (req, buddy, live) in rows.items()
    }


def test_refinement_keeps_inputs_hooks_counters_and_original_wide_bound(phases):
    original = deepcopy(phases)
    result = model.refine(phases)
    assert phases == original
    assert result["sequence_and_bond"] == {
        "requested_upper_bytes": 160000, "buddy_upper_bytes": 180224, "simultaneous_owner_count_upper": 3}
    assert result["fixed_owners"] == {
        "requested_upper_bytes": 426224, "buddy_upper_bytes": 524736, "simultaneous_owner_count_upper": 7}
    assert result["including_prevalidation"] == {
        "requested_upper_bytes": 586224, "buddy_upper_bytes": 704960, "simultaneous_owner_count_upper": 10}
    assert phases["phases"]["context_decode"]["including_prevalidation"] == {
        "requested_upper_bytes": 682736, "buddy_upper_bytes": 787392, "simultaneous_owner_count_upper": 12,
        "owner_count_upper": 12}


@pytest.mark.parametrize("path", [
    ("phase_order", 0), ("phases", "input_copies", "new_owners", 0),
    ("phases", "context_decode", "new_owners", 1), ("hook_requested_upper_bytes", "original_hook_arc"),
    ("phases", "context_decode", "scratch_requests_upper_bytes", 0),
    ("phases", "context_decode", "including_prevalidation", "requested_upper_bytes"),
    ("alternative_bin_bound", "bin_bytes"), ("alternative_bin_bound", "raw_owner_widths", "owned_context"),
    ("alternative_bin_bound", "raw_sequence_span_bytes_each"), ("bond_storage", "native_digit_bytes"),
    ("bond_storage", "raw_backing_bytes"), ("bond_storage", "decode_chunks_upper"),
])
def test_refinement_rejects_changed_workspace_premises(phases, path):
    changed = deepcopy(phases)
    field = changed
    for key in path[:-1]:
        field = field[key]
    field[path[-1]] = 0
    with pytest.raises(ValueError, match="context phase owners"):
        model.refine(changed)


@pytest.mark.parametrize("source", [
    *model.SOURCES, "crates/norito/src/core.rs", "crates/norito/src/core/collection.rs",
    "crates/iroha_primitives/src/bigint.rs", "scripts/parliament_ballot_arena_model.py",
])
def test_all_input_inventories_fail_closed_on_drift(monkeypatch, source):
    read = Path.read_bytes
    monkeypatch.setattr(Path, "read_bytes", lambda path: read(path) + (b" " if path == model.ROOT / source else b""))
    with pytest.raises(ValueError, match="context owner source changed"):
        model.source_inventory()


def test_vendor_dependency_drift_fails_closed(monkeypatch):
    read = model.tomllib.load

    def changed(stream):
        lock = read(stream)
        for package in lock["package"]:
            if package["name"] == "num-bigint" and package["version"] == "0.5.1":
                package["source"] = "nonlocal"
        return lock

    monkeypatch.setattr(model.tomllib, "load", changed)
    with pytest.raises(ValueError, match="native digit dependency"):
        model.source_inventory()


def test_report_is_conditional_and_cannot_qualify(capsys):
    assert model.main(["--require-complete"]) != 0
    summary = json.loads(capsys.readouterr().out)
    assert summary["sources"] == model.source_inventory()
    assert summary["assumptions"] and summary["exclusions"]
    for flag in ("all_inputs_proved", "complete_allocation_coverage", "complete_workspace_certificate",
                 "worker_executed", "independent_review", "profile_qualified", "production_qualified"):
        assert summary[flag] is False
    assert model.main([]) == 0
    assert json.loads(capsys.readouterr().out) == summary
