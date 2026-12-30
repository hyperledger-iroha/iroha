"""Check shared Norito charge limits through each SDK fixture checker with pytest."""

from __future__ import annotations

from collections.abc import Callable
from functools import partial

import pytest

import check_android_fixtures
import check_python_fixtures
import check_swift_fixtures
from norito_fixture_builders import charge_limit

ValidateLimits = Callable[[object], None]


@pytest.fixture(
    params=[
        pytest.param(check_android_fixtures.validate_fee_payment, id="android"),
        pytest.param(check_python_fixtures.validate_fee_payment, id="python"),
        pytest.param(
            partial(check_swift_fixtures.validate_fee_payment, shared=True),
            id="swift-shared",
        ),
    ]
)
def validate_limits(request: pytest.FixtureRequest) -> ValidateLimits:
    def validate(limits: object) -> None:
        request.param(
            {
                "payer": "authority",
                "value": {"charge_limits": limits, "gas_limit": None},
            },
            "fee payment",
        )

    return validate


def test_fee_payment_accepts_positive_canonical_quantity_limits_in_kind_order(
    validate_limits: ValidateLimits,
) -> None:
    validate_limits(
        [
            charge_limit("nexus", "0." + "0" * 27 + "1"),
            charge_limit("pipeline_gas", str((1 << 511) - 1)),
        ]
    )


def test_scaled_quantity_obeys_the_same_mantissa_limit(
    validate_limits: ValidateLimits,
) -> None:
    maximum = str((1 << 511) - 1)
    overflow = str(1 << 511)
    validate_limits([charge_limit(max_amount=f"{maximum[:-28]}.{maximum[-28:]}")])
    with pytest.raises(ValueError, match="max_amount"):
        validate_limits([charge_limit(max_amount=f"{overflow[:-28]}.{overflow[-28:]}")])


@pytest.mark.parametrize(
    "max_amount",
    [
        None,
        1,
        "",
        "0",
        "-1",
        "+1",
        "01",
        ".1",
        "1.",
        "1.0",
        "0.10",
        "1e1",
        "９",
        "1" * 156,
        "0." + "0" * 28 + "1",
        str(1 << 511),
    ],
)
def test_fee_payment_rejects_noncanonical_or_nonpositive_quantity_limits(
    validate_limits: ValidateLimits, max_amount: object
) -> None:
    with pytest.raises(ValueError, match="max_amount"):
        validate_limits([charge_limit(max_amount=max_amount)])


@pytest.mark.parametrize(
    "kind",
    [
        {},
        {"kind": "nexus"},
        {"kind": "nexus", "value": None, "legacy": True},
        {"kind": "Nexus", "value": None},
        {"kind": "unknown", "value": None},
        {"kind": {}, "value": None},
        {"kind": "nexus", "value": {}},
    ],
)
def test_fee_payment_rejects_noncanonical_charge_kind(
    validate_limits: ValidateLimits, kind: object
) -> None:
    limit = charge_limit()
    limit["kind"] = kind
    with pytest.raises(ValueError, match="kind"):
        validate_limits([limit])


def test_fee_payment_requires_distinct_canonically_ordered_charge_kinds(
    validate_limits: ValidateLimits,
) -> None:
    with pytest.raises(ValueError, match="duplicate kind"):
        validate_limits([charge_limit("nexus"), charge_limit("nexus")])
    with pytest.raises(ValueError, match="canonical fee-component order"):
        validate_limits([charge_limit("pipeline_gas"), charge_limit("nexus")])


def test_fee_payment_requires_exact_charge_limit_fields_and_nonempty_asset(
    validate_limits: ValidateLimits,
) -> None:
    limit = charge_limit()
    limit["legacy"] = True
    with pytest.raises(ValueError, match="unexpected=.*legacy"):
        validate_limits([limit])

    limit = charge_limit()
    limit.pop("max_amount")
    with pytest.raises(ValueError, match="missing=.*max_amount"):
        validate_limits([limit])

    for asset_definition_id in (None, "", "   "):
        with pytest.raises(ValueError, match="asset_definition_id"):
            validate_limits([charge_limit(asset_definition_id=asset_definition_id)])
