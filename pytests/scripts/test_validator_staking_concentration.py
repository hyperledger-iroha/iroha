"""Exact staking cost and operator concentration regressions."""

from fractions import Fraction
from itertools import combinations
import json

import pytest

from scripts import validator_staking_concentration as model


def test_all_small_draws_match_independent_enumeration():
    for n in (4, 7):
        for pool in range(n, 11):
            draws = list(combinations(range(pool), n))
            for operator in range(pool + 1):
                above = sum(
                    sum(identity < operator for identity in draw) > (n - 1) // 3
                    for draw in draws
                )
                report = model.review(n, pool, operator, "1", "1")
                actual = report["probability_seats_above_fault_bound"]
                assert Fraction(**actual) == Fraction(above, len(draws))


@pytest.mark.parametrize("n", range(4, 32, 3))
def test_fault_bound_is_strict_for_every_size(n):
    f = (n - 1) // 3
    for operator, expected in ((f, 0), (f + 1, 1)):
        report = model.review(n, n, operator, "0.000000001", "1")
        assert report["fault_bound"] == f
        assert report["probability_seats_above_fault_bound"] == {
            "numerator": expected, "denominator": 1,
        }


@pytest.mark.parametrize("floors", [("1", "1.000000001"), ("1.000000001", "1")])
def test_cli_uses_higher_floor_and_exact_reduced_fraction(floors, capsys):
    model.main([
        "--committee-size", "4", "--eligible-identities", "8",
        "--operator-identities", "2", "--registration-floor", floors[0],
        "--self-bond-floor", floors[1],
    ])
    report = json.loads(capsys.readouterr().out)
    assert report["minimum_per_identity_xor"] == "1.000000001"
    assert report["minimum_fresh_capital_xor"] == "2.000000002"
    assert report["probability_seats_above_fault_bound"] == {"numerator": 3, "denominator": 14}


@pytest.mark.parametrize("floor", ["0", "-1", "1.0000000001", "1e9", "nan", ""])
def test_bad_floor_is_never_rounded_or_hidden_by_larger_floor(floor):
    with pytest.raises(ValueError):
        model.review(4, 8, 2, floor, "100")


@pytest.mark.parametrize("counts", [(1, 8, 1), (5, 8, 1), (34, 40, 1),
                                    (7, 6, 2), (4, 8, -1), (4, 8, 9)])
def test_invalid_draw_is_rejected(counts):
    with pytest.raises(ValueError):
        model.review(*counts, "1", "1")
