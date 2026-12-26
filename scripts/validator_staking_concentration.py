#!/usr/bin/env python3
"""Review one operator's exposure in a uniform draw without replacement.

This model applies to a uniform tie such as equal self-bonds without nominations.
Weighted elections require the actual approval graph.
The pool includes the operator's identities after eligibility checks and deferrals.
Ownership is an input assumption. The capital estimate covers new self bonds only,
excluding fees and any previously locked stake. This tool reads no network state.
"""

import argparse
from fractions import Fraction
import json
from math import comb
import re


XOR_SCALE = 10**9


def xor_units(value: str) -> int:
    """Parse a positive XOR floor into integer units without rounding."""
    if not re.fullmatch(r"[0-9]+(?:\.[0-9]{1,9})?", value):
        raise ValueError("expected a decimal XOR floor with at most nine fractional places")
    whole, _, fraction = value.partition(".")
    units = int(whole) * XOR_SCALE + int(fraction.ljust(9, "0"))
    if units == 0:
        raise ValueError("the XOR floor must be positive")
    return units


def format_xor(units: int) -> str:
    """Keep every decimal place even when capital exceeds machine word size."""
    whole, fraction = divmod(units, XOR_SCALE)
    return f"{whole}.{fraction:09d}"


def review(n: int, pool: int, operator: int, registration: str, self_bond: str) -> dict:
    """Compute the hypergeometric tail for seats strictly above the fault bound."""
    if n not in range(4, 32, 3):
        raise ValueError("committee size must be 3f + 1 with 1 <= f <= 10")
    if pool < n or not 0 <= operator <= pool:
        raise ValueError("the eligible pool must cover the committee and operator identities")
    floor = max(xor_units(registration), xor_units(self_bond))
    f = (n - 1) // 3
    above_bound = sum(
        comb(operator, seats) * comb(pool - operator, n - seats)
        for seats in range(f + 1, n + 1)
    )
    probability = Fraction(above_bound, comb(pool, n))
    return {
        "committee_size": n,
        "fault_bound": f,
        "eligible_identities": pool,
        "operator_identities": operator,
        "minimum_per_identity_xor": format_xor(floor),
        "minimum_fresh_capital_xor": format_xor(operator * floor),
        "probability_seats_above_fault_bound": {
            "numerator": probability.numerator,
            "denominator": probability.denominator,
        },
    }


def main(argv=None) -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--committee-size", required=True, type=int)
    parser.add_argument("--eligible-identities", required=True, type=int)
    parser.add_argument("--operator-identities", required=True, type=int)
    parser.add_argument("--registration-floor", required=True, metavar="XOR")
    parser.add_argument("--self-bond-floor", required=True, metavar="XOR")
    args = parser.parse_args(argv)
    try:
        result = review(
            args.committee_size, args.eligible_identities, args.operator_identities,
            args.registration_floor, args.self_bond_floor,
        )
    except ValueError as error:
        parser.error(str(error))
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
