"""Shape rules, sequence lengths and the largest sum of the typed request model."""

import pytest

import parliament_ballot_worker_allocations as allocations

wire = allocations.wire


def test_bond_limbs_match_every_minimal_encoding():
    seen = {}
    for bits in range(1, 129):
        for value in {1 << (bits - 1), (1 << bits) - 1}:
            # Two's complement needs one more bit for the sign of a positive value.
            width = (value.bit_length() + 8) // 8
            assert int.from_bytes(value.to_bytes(width, "little", signed=True), "little", signed=True) == value
            seen.setdefault(width, set()).add((value.bit_length() + 63) // 64)
    assert {width: tuple(sorted(limbs)) for width, limbs in seen.items()} == {
        width: allocations.bond_limbs(width) for width in allocations.BOND}
    for width in (0, 18):
        with pytest.raises(ValueError, match="1 to 17"):
            allocations.bond_limbs(width)


def test_each_stage_is_a_prefix_or_a_shortened_run():
    for shape, whole in (((3, 9, 2, 1), 125), ((500, 9, 2, 1), 125), ((1000, 10, 17, 2), 126)):
        complete = allocations.requests(*shape)
        assert len(complete) == whole
        assert allocations.requests(*shape, "proof") == complete[:-2]
        network = allocations.requests(*shape, "context_network")
        digest = allocations.requests(*shape, "list_digest")
        body = allocations.requests(*shape, "body_digest")
        policy = allocations.requests(*shape, "policy_hash")
        assert body == digest[:-3] and body[-1][0] == "body"
        assert policy == complete[:len(digest) + 1] and policy[-1][0] == "policy"
        assert complete[len(policy)][0] == "scope.input"
        assert network == complete[:len(network)] and network[-1] == ("bond.limit", 16, 8)
        assert digest == complete[:len(digest)] and digest[-1] == ("list.concat", 128 * shape[0], 1)
        assert complete[len(digest)][0] == "policy"
        for stage in ("envelope_network", "envelope_scope", "envelope_profile"):
            prefix = allocations.requests(*shape, stage)
            assert prefix == complete[:len(prefix)] and prefix[-1] == ("proof", wire.PROOF, 1)
            assert complete[len(prefix)][0] == "authorization.proof"
        stamp = allocations.requests(*shape, "stamp")
        assert stamp == complete[:len(stamp)] and len(stamp) == whole - 75
        assert [name for name, _, _ in complete[:2]] == ["envelope", "context"]
        assert [name for name, _, _ in complete[-2:]] == ["envelope.prefixes", "valid"]
    # A bond of two limbs has one native vector more.
    names = [name for name, _, _ in allocations.requests(3, 2, 17, 2)]
    assert names.count("bond") == 1
    assert "bond" not in [name for name, _, _ in allocations.requests(3, 2, 1, 1)]


@pytest.mark.parametrize("arguments", [(3, 2, 1, 2), (3, 2, 17, 1), (3, 2, 1, 1, "context")])
def test_impossible_shapes_and_stages_are_refused(arguments):
    with pytest.raises(ValueError, match="unknown stage or impossible bond"):
        allocations.requests(*arguments)


def test_policy_width_agrees_with_the_envelope_accounting():
    for bodies, bond in ((2, 1), (9, 2), (10, 17)):
        policy = allocations.policy_bytes(bodies, bond)
        # The context holds the policy without its own frame header.
        assert allocations.policy_bytes(bodies, bond + 0) == policy
        assert wire.context_bytes(3, bodies, bond) - wire.HEADER > policy - wire.HEADER
    assert allocations.policy_bytes(10, 17) - allocations.policy_bytes(10, 16) == 1


def test_largest_sum_covers_every_policy_and_grows_with_the_list():
    bound = allocations.maximum()
    assert bound["shape"] == {"seats": 1000, "bodies": 10, "bond_bytes": 17, "bond_limbs": 2}
    for seats in (3, 1000):
        for bodies in allocations.BODIES:
            for bond in allocations.BOND:
                for limbs in allocations.bond_limbs(bond):
                    assert allocations.occupied(allocations.requests(seats, bodies, bond, limbs)) <= bound["bytes"]
    layouts = [allocations.requests(seats, 10, 17, 2) for seats in range(3, 1001)]
    raw = [sum(size for _, size, _ in row) for row in layouts]
    assert all(before < after for before, after in zip(raw, raw[1:]))
    sums = [allocations.occupied(row) for row in layouts]
    assert sums == sorted(sums)
    assert sums[-2] == sums[-1] == bound["bytes"] == 9_276_096
    assert max(map(allocations.prefix_bound, layouts)) == bound["prefix_upper_bytes"] == 12_994_048
    assert bound["bytes"] < bound["prefix_upper_bytes"] < 32 << 20


@pytest.mark.parametrize("bodies", [2, 3, 4, 5])
def test_small_lists_reserve_four_elements_but_hash_only_present_items(bodies):
    sizes = {key: size for key, size, _ in allocations.requests(3, bodies, 1, 1)}
    assert sizes["commitments.spans"] == 4 * allocations.SPAN
    assert sizes["commitments"] == 4 * 128
    assert sizes["bodies.spans"] == max(4, bodies) * allocations.SPAN
    assert sizes["bodies"] == max(4, bodies) * allocations.BODY
    assert sizes["sealed_list"] == sizes["statement.list"] == 3 * 128


def test_prefix_includes_a_gap_between_different_buddy_orders():
    layouts = [("small", 64, 1), ("large", 128, 8)]
    assert allocations.occupied(layouts) == 192
    assert allocations.prefix_bound(layouts) == 256
    assert allocations.prefix_bound(list(reversed(layouts))) == 192


def test_padding_is_added_for_each_request():
    assert allocations.occupied([("a", 1, 1), ("b", 64, 64), ("c", 65, 8)]) == 64 + 64 + 128
    for request in (("a", 0, 1), ("a", 8, 128)):
        with pytest.raises(ValueError, match="padding"):
            allocations.occupied([request])


def test_growing_vectors_list_each_new_buffer():
    assert allocations.grown("frame", (2, 15, 2)) == [("frame", 8, 1), ("frame", 17, 1), ("frame", 34, 1)]


def test_report_refuses_another_envelope_or_source(monkeypatch):
    monkeypatch.setattr(allocations.wire, "report", lambda repo: {"envelope_bytes": 1, "authorization_bytes": 2})
    with pytest.raises(ValueError, match="envelope widths"):
        allocations.report()
    monkeypatch.setattr(allocations.wire, "report", lambda repo: {
        "envelope_bytes": allocations.ENVELOPE, "authorization_bytes": allocations.AUTHORIZATION})

    def drift(repo):
        raise ValueError("source drift")

    monkeypatch.setattr(allocations.backend, "source_inventory", drift)
    with pytest.raises(ValueError, match="source drift"):
        allocations.report()


def test_report_and_command_line_name_the_bound(monkeypatch, capsys):
    monkeypatch.setattr(allocations.wire, "report", lambda repo: {
        "envelope_bytes": allocations.ENVELOPE, "authorization_bytes": allocations.AUTHORIZATION})
    monkeypatch.setattr(allocations.backend, "source_inventory", lambda repo: {})
    result = allocations.report()
    assert result["requests_of_the_largest_input"] == 126 and result["profile_qualified"] is False
    assert allocations.main([]) == 0
    assert '"requests_of_the_largest_input": 126' in capsys.readouterr().out
