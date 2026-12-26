"""Tie the field product replay to the Rust constants and to independent counts."""

from pathlib import Path
import random
import re

import pytest

import parliament_ballot_field_products as products

ROOT = Path(__file__).resolve().parents[2]
RELATION = "crates/iroha_parliament_ballot_proof/src/keccak_relation.rs"


def constant(path: str, name: str) -> int:
    """Read one integer constant of the implementation."""
    found = re.findall(rf"const {name}: usize = (\d+);", (ROOT / path).read_text())
    assert len(found) == 1, (path, name)
    return int(found[0])


def array(name: str) -> list[int]:
    """Read one integer table of the relation."""
    text = re.search(rf"pub const {name}: .*? = \[(.*?)\n\];", (ROOT / RELATION).read_text(), re.S)[1]
    return [int(value.replace("_", ""), 0) for value in re.findall(r"\b(?:0x[0-9a-f_]+|\d+)\b", text)]


def test_replay_uses_the_constants_of_the_implementation():
    layout = "crates/iroha_parliament_ballot_proof/src/layout.rs"
    assert constant("crates/iroha_zkp_vole/src/universal_hash.rs", "BLOCK") == products.BLOCK
    assert constant("crates/iroha_parliament_ballot_proof/src/selector.rs", "GROUP") == products.GROUP
    assert constant("crates/iroha_zkp_vole/src/params.rs", "D_ZK") == products.DEGREE
    assert constant(RELATION, "ROUNDS") == products.ROUNDS
    assert constant(layout, "STATE_BITS") == products.STATE and constant(layout, "GROUPS") == products.GROUPS
    offset = constant(layout, "SECRET_STATE_OFFSET")
    assert products.SECRET == range(offset, offset + constant(layout, "SECRET_BITS"))
    assert array("RHO_OFFSETS") == [offset for row in products.RHO for offset in row]
    assert [value.bit_count() for value in array("ROUND_CONSTANTS")] == list(products.CONSTANT_BITS)


def test_linear_source_is_the_permutation_that_the_relation_tests_pin():
    source = products.source_of()
    assert sorted(source) == list(range(1600))
    assert source[:4] == [0, 1, 2, 3] and source[64] == 404 and source[1599] == 1405


@pytest.mark.parametrize("role,outputs,aligned,public,nonlinear", [
    # Aligned additions, public bits and products of the formula that the earlier verifier was reviewed with.
    ("registration", (1024, 512), 40_064, 76_844, 75_136),
    ("vote", (1024, 1024, 512), 62_147, 114_757, 112_960),
])
def test_counts_agree_with_the_formula_of_the_previous_review(role, outputs, aligned, public, nonlinear):
    assert nonlinear == sum(1600 * 23 + out for out in outputs)
    # The previous evaluator reduced a product, its addend and a public bit one by one.
    assert aligned + nonlinear + public == {"registration": 192_044, "vote": 289_864}[role]
    counts = products.relation(role, 1000 if role == "vote" else 3)
    selectors = 1000 if role == "vote" else 0
    assert counts.constraints == products.WITNESS_BITS[role] + sum(1600 * 11 + out for out in outputs) + (
        67 if selectors else 0)
    # Every constraint is folded into both hash points and lifted once with the block or alone.
    assert counts.waiting == 0
    fused = counts.count["dot2"] - 2 * counts.count["dot7"]
    assert 0 < fused <= nonlinear


def test_every_added_seat_costs_one_product_and_one_reduction():
    base = products.word_products(products.verification("candidate", "vote", 3))
    for seats in (4, 8, 9, 63, 64, 500, 999, 1000):
        assert products.word_products(products.verification("candidate", "vote", seats)) == base + 21 * (seats - 3)
    assert products.maximum("candidate", "vote") == base + 21 * 997


def test_only_unused_list_columns_lower_the_count():
    everything = b"\xff" * 128 * 9
    full = products.word_products(products.verification("candidate", "vote", 9))
    assert products.word_products(products.verification("candidate", "vote", 9, everything)) == full
    # Two seats share a column, so removing one bit leaves the column in use.
    shared = b"\xfe" + everything[1:]
    assert products.word_products(products.verification("candidate", "vote", 9, shared)) == full
    empty = b"".join(b"\xfe" + b"\xff" * 127 for _ in range(9))
    assert products.word_products(products.verification("candidate", "vote", 9, empty)) < full


@pytest.mark.parametrize("role,seats", [("registration", 3), ("vote", 3), ("vote", 20)])
def test_repeated_steps_equal_one_uninterrupted_evaluation(role, seats):
    """Emit the relation once on a single evaluator, one operation at a time."""
    entries = random.Random(5).randbytes(128 * seats) if role == "vote" else None
    if entries:
        entries = bytes(byte & (0xFF if index % 128 else 0xF0) for index, byte in enumerate(entries))
    cs, outputs = products.Evaluator(), products.OUTPUTS[role]
    products.booleanity(cs, products.WITNESS_BITS[role])
    if role == "vote":
        product = products.selectors(cs, seats)
    for index, amount in enumerate(outputs):
        state = products.transitions(cs, amount)
        chosen = None
        if role == "vote" and index == 0:
            chosen = [0] * 1024
            for first in range(0, seats, 8):
                rows = [entries[128 * i:128 * i + 128] for i in range(first, min(first + 8, seats))]
                # Every subset with two or more products is one addition to a smaller one.
                cs.count["add"] += sum(subset.bit_count() > 1 for subset in range(1 << len(rows)))
                for t in range(1024):
                    if any(row[t // 8] >> t % 8 & 1 for row in rows):
                        chosen[t] = cs.add(chosen[t], product)
        for t, output in enumerate(state):
            cs.constrain(cs.add_bit(output) if chosen is None else cs.add(output, chosen[t]))
    cs.flush()
    found = products.relation(role, seats, entries)
    assert +found.count == +cs.count
    assert (found.constraints, found.lift, found.waiting) == (cs.constraints, cs.lift, cs.waiting)


def test_a_changed_relation_changes_the_count(monkeypatch):
    before = products.verification("candidate", "registration")
    monkeypatch.setitem(products.OUTPUTS, "registration", (1024, 511))
    products.relation.cache_clear()
    try:
        assert products.verification("candidate", "registration") != before
    finally:
        products.relation.cache_clear()


def test_evaluator_follows_each_degree_rule():
    cs = products.Evaluator()
    assert cs.add(1, 1) == 1 and cs.count["dot1"] == 0
    assert cs.add(1, 2) == 2 and cs.count["dot1"] == 1
    assert cs.mul_add(1, 1, 2) == 2 and cs.count["dot1"] == 2
    assert cs.mul_add(1, 2, 1) == 3 and cs.count["dot2"] == 1
    assert cs.mul_add(1, 1, 3) == 3 and cs.count["dot1"] == 4  # A product and an aligned addition.
    for wrong in (lambda: cs.mul(4, 4), lambda: cs.mul_add(7, 1, 0)):
        with pytest.raises(ValueError, match="degree overflow"):
            wrong()
    # Eight waiting constraints of one degree reduce together. A ninth waits for the flush.
    cs = products.Evaluator()
    for _ in range(9):
        cs.constrain(2)
    assert cs.count["dot7"] == 1 and cs.waiting == 1
    cs.flush()
    assert (cs.count["word"], cs.count["dot2"], cs.count["dot1"]) == (9, 2, 2)


def test_word_products_price_each_kernel_and_refuse_unknown_inputs():
    phases = {"a": {"dot1": 1, "dot8": 2, "word": 3, "tripled": 4}}
    assert products.word_products(phases) == 21 + 2 * 133 + 3 * 5 + 4 * 48
    assert products.scalar_word_products(phases) == 16 + 2 * 128 + 3 * 4 + 4 * 48
    for role, seats, entries in (("other", 3, None), ("vote", 2, None), ("vote", 1001, None), ("vote", True, None),
                                 ("vote", 3, bytes(128)), ("registration", 3, bytes(384))):
        with pytest.raises(ValueError):
            products.relation(role, seats, entries)
    with pytest.raises(ValueError, match="row"):
        products.verification("other", "vote")


def test_command_line_reports_the_largest_list(capsys):
    assert products.main(["--role", "registration"]) == 0
    assert '"constraints": 72576' in capsys.readouterr().out
