"""Rust frame parity and intent binding of the public-lane staking builders."""

from dataclasses import replace
from pathlib import Path

import pytest

from iroha_python import KotodamaQuantity
from iroha_python.crypto import public_key_multihash
from iroha_python.staking_instructions import (
    StakingDelegationTermsV1,
)
from iroha_python.staking_instructions import (
    build_bond_public_lane_stake_instruction as bond,
)
from iroha_python.staking_instructions import (
    build_claim_public_lane_rewards_instruction as claim,
)
from iroha_python.staking_instructions import (
    build_finalize_public_lane_unbond_instruction as finalize,
)
from iroha_python.staking_instructions import (
    build_register_public_lane_validator_instruction as register,
)
from iroha_python.validator_staking import (
    StakingPeerIdV1,
    StakingPreparationV1,
    decode_staking_preparation_frame_v1,
)

# RFC 8032 test 1 public key.
_ED25519_KEY = bytes.fromhex("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a")
_PATH = Path(__file__).resolve().parents[3] / "fixtures/validator_staking/preparation_v1.tsv"
_ROWS = dict(
    line.split("\t")
    for line in _PATH.read_text(encoding="utf-8").splitlines()
    if line and not line.startswith("#")
)


def _row(name):
    if name not in _ROWS:
        pytest.fail(
            f"missing Rust fixture {name}; "
            "regenerate fixtures/validator_staking/preparation_v1.tsv"
        )
    return bytes.fromhex(_ROWS[name])


def _prepared(kind):
    return decode_staking_preparation_frame_v1(
        StakingPreparationV1, _row(f"prepare_{kind}_response")
    )


def _case(kind, **changes):
    """Return a preparation and the terms that restate its exact request."""
    prepared = _prepared(kind)
    intent = prepared.request.operation
    terms = {
        "network_id": prepared.network_id,
        "xor_asset_definition_id": prepared.xor_asset_definition_id,
        "lane_id": prepared.request.lane_id,
    }
    fields = {
        "direct_registration": {
            "validator": "validator",
            "peer_id": "peer_id",
            "initial_stake": "amount",
        },
        "bond": {"validator": "validator", "staker": "staker", "amount": "amount"},
        "unbond": {"validator": "validator", "staker": "staker", "request_id": "request_id"},
        "claim": {"recipient": "recipient"},
    }[kind]
    terms.update({term: getattr(intent, field) for term, field in fields.items()})
    return prepared, {**terms, **changes}


def _custody():
    return _prepared("bond").plan.destination_asset.account


def _nomination(**changes):
    """A nomination differs from the Rust self-bond only in its validator account."""
    prepared, terms = _case("bond")
    request = prepared.request
    operation = replace(request.operation, validator=_custody())
    return (
        replace(prepared, request=replace(request, operation=operation)),
        {
            **terms,
            "validator": _custody(),
            "delegation": StakingDelegationTermsV1(commission_bps=0),
            **changes,
        },
    )


@pytest.mark.parametrize(
    "row,build,kind,extra",
    [
        (
            "register_validator_instruction",
            register,
            "direct_registration",
            {
                "delegation": StakingDelegationTermsV1(commission_bps=525),
                "metadata": {"purpose": "sdk-fixture"},
            },
        ),
        ("bond_stake_instruction", bond, "bond", {}),
        ("finalize_unbond_instruction", finalize, "unbond", {}),
        ("claim_rewards_instruction", claim, "claim", {}),
    ],
)
def test_builders_reproduce_every_rust_instruction_frame(row, build, kind, extra):
    prepared, terms = _case(kind, **extra)
    instruction = build(prepared, **terms)
    assert instruction.to_norito_bytes() == _row(row)
    native = instruction.to_instruction()
    assert native.wire_id() == instruction.wire_id()
    assert bytes(native.to_norito_bytes()) == _row(row)


@pytest.mark.parametrize(
    "field,value",
    [
        ("validator", lambda: _custody()),
        ("peer_id", lambda: StakingPeerIdV1(public_key_multihash("ed25519", _ED25519_KEY))),
        ("initial_stake", lambda: KotodamaQuantity("999")),
        ("lane_id", lambda: 1),
    ],
)
def test_registration_refuses_a_preparation_for_another_intent(field, value):
    prepared, terms = _case("direct_registration", **{field: value()})
    named = "amount" if field == "initial_stake" else field
    with pytest.raises(ValueError, match=f"requested for a different {named}"):
        register(prepared, **terms)


def test_registration_refuses_a_candidate_preparation():
    prepared = _prepared("registration")
    intent = prepared.request.operation
    assert intent.candidate is True
    with pytest.raises(ValueError, match="requested for a different candidate"):
        register(
            prepared,
            network_id=prepared.network_id,
            xor_asset_definition_id=prepared.xor_asset_definition_id,
            lane_id=prepared.request.lane_id,
            validator=intent.validator,
            peer_id=intent.peer_id,
            initial_stake=intent.amount,
        )


@pytest.mark.parametrize(
    "build,kind,field,value",
    [
        (bond, "bond", "amount", lambda: KotodamaQuantity("1000.000000001")),
        (bond, "bond", "lane_id", lambda: 1),
        (finalize, "unbond", "validator", _custody),
        (finalize, "unbond", "staker", _custody),
        (finalize, "unbond", "request_id", lambda: bytes([0x75]) * 32),
        (finalize, "unbond", "lane_id", lambda: 1),
        (claim, "claim", "recipient", _custody),
        (claim, "claim", "lane_id", lambda: 1),
    ],
)
def test_bond_withdrawal_and_claim_refuse_another_intent(build, kind, field, value):
    prepared, terms = _case(kind, **{field: value()})
    with pytest.raises(ValueError, match=f"requested for a different {field}"):
        build(prepared, **terms)


def test_bond_refuses_another_validator_or_staker():
    other = _custody()
    prepared, terms = _case("bond", validator=other, staker=other)
    with pytest.raises(ValueError, match="requested for a different validator"):
        bond(prepared, **terms)
    prepared, terms = _nomination(staker=other, delegation=None)
    with pytest.raises(ValueError, match="requested for a different staker"):
        bond(prepared, **terms)


def test_builders_refuse_another_operation_or_operator_pin():
    prepared, _ = _case("unbond")
    _, terms = _case("bond")
    with pytest.raises(ValueError, match="expected a StakingPrepareBondV1 preparation"):
        bond(prepared, **terms)
    prepared, terms = _case("claim")
    with pytest.raises(ValueError, match="response binding: xor_asset_definition_id"):
        claim(
            replace(prepared, xor_asset_definition_id="6TEAJqbb8oEPmLncoNiMRbLEK6tw"),
            **{**terms, "xor_asset_definition_id": _other_definition()},
        )
    with pytest.raises(TypeError, match="typed staking preparation"):
        claim(prepared.request, **terms)
    other_network = type(terms["network_id"]).from_bytes(bytes([0x75]) * 32)
    with pytest.raises(ValueError, match="response binding: network_id"):
        claim(prepared, **{**terms, "network_id": other_network})


def _other_definition():
    from iroha_python.address import asset_definition_id_from_bytes, asset_definition_id_to_bytes

    raw = bytearray(asset_definition_id_to_bytes("6TEAJqbb8oEPmLncoNiMRbLEK6tw"))
    raw[0] ^= 1
    return asset_definition_id_from_bytes(bytes(raw))


def test_nominations_restate_commission_and_self_bonds_never_change_it():
    prepared, terms = _nomination()
    assert bond(prepared, **terms).name == "BondPublicLaneStake"
    with pytest.raises(ValueError, match="requires the validator's exact delegation terms"):
        bond(prepared, **{**terms, "delegation": None})
    prepared, terms = _case("bond", delegation=StakingDelegationTermsV1(0))
    with pytest.raises(ValueError, match="self-bond cannot change"):
        bond(prepared, **terms)


def test_nomination_can_exceed_u64_minor_units():
    prepared, terms = _nomination()
    amount = KotodamaQuantity("18446744073.709551616")
    operation = replace(prepared.request.operation, amount=amount)
    prepared = replace(
        prepared,
        request=replace(prepared.request, operation=operation),
        plan=replace(prepared.plan, amount=amount),
    )
    instruction = bond(prepared, **{**terms, "amount": amount})
    assert bytes(instruction.to_instruction().to_norito_bytes()) == instruction.to_norito_bytes()


def test_delegation_metadata_distinguishes_zero_commission_from_self_stake_only():
    from iroha_python.staking_instructions import _signed_metadata

    metadata = {"purpose": "nomination"}
    for rate in (0, 9999, 10_000):
        assert _signed_metadata(metadata, StakingDelegationTermsV1(rate)) == {
            "purpose": "nomination",
            "operator_commission_bps": rate,
        }
    assert _signed_metadata(metadata, None) == {"purpose": "nomination"}
    assert metadata == {"purpose": "nomination"}


def test_delegation_terms_require_an_exact_commission():
    with pytest.raises(TypeError):
        StakingDelegationTermsV1()
    with pytest.raises(TypeError):
        StakingDelegationTermsV1(limit_xor_minor=1)
    for commission in (-1, 10_001, True, 1.0, "0", None):
        with pytest.raises(ValueError, match="operator commission"):
            StakingDelegationTermsV1(commission)


def test_bounded_terms_preserve_exact_signed_integers_and_validate_both_fields():
    from iroha_python.staking_instructions import _signed_metadata

    metadata = {"purpose": "nomination"}
    for limit in (1, (1 << 53) + 1, (1 << 64) - 1):
        for rate in (0, 9_999):
            terms = StakingDelegationTermsV1(commission_bps=rate, limit_xor_minor=limit)
            assert _signed_metadata(metadata, terms) == {
                "purpose": "nomination",
                "delegation_limit_xor_minor": limit,
                "operator_commission_bps": rate,
            }
    assert metadata == {"purpose": "nomination"}
    for limit in (-1, 0, 1 << 64, False, True, 1.0, "1"):
        with pytest.raises(ValueError, match="delegation limit"):
            StakingDelegationTermsV1(commission_bps=0, limit_xor_minor=limit)
    with pytest.raises(ValueError, match="operator commission"):
        StakingDelegationTermsV1(commission_bps=10_000, limit_xor_minor=1)


def test_nomination_capacity_compares_exact_xor_minor_units():
    bounded = StakingDelegationTermsV1(commission_bps=9_999, limit_xor_minor=(1 << 53) + 1)
    assert bounded.covers(KotodamaQuantity("9007199.254740993"))
    assert not bounded.covers(KotodamaQuantity("9007199.254740994"))
    assert bounded.covers(KotodamaQuantity("9007199"))
    assert StakingDelegationTermsV1(10_000).covers(KotodamaQuantity("18446744073.709551616"))


def test_bounded_registration_and_nomination_sign_capacity_and_reject_excess():
    limit = (1 << 64) - 1
    bounded = StakingDelegationTermsV1(commission_bps=9_999, limit_xor_minor=limit)
    for build, (prepared, terms) in (
        (register, _case("direct_registration", delegation=bounded)),
        (bond, _nomination(delegation=bounded)),
    ):
        instruction = build(prepared, **terms)
        frame = instruction.to_norito_bytes()
        assert b"delegation_limit_xor_minor" in frame
        assert str(limit).encode("ascii") in frame
        assert bytes(instruction.to_instruction().to_norito_bytes()) == frame

    prepared, terms = _nomination()
    amount = KotodamaQuantity("1.000000001")
    operation = replace(prepared.request.operation, amount=amount)
    prepared = replace(
        prepared,
        request=replace(prepared.request, operation=operation),
        plan=replace(prepared.plan, amount=amount),
    )
    small = StakingDelegationTermsV1(commission_bps=0, limit_xor_minor=1_000_000_000)
    with pytest.raises(ValueError, match="exceeds the signed delegation limit"):
        bond(prepared, **{**terms, "amount": amount, "delegation": small})
    prepared, terms = _case("bond", delegation=bounded)
    with pytest.raises(ValueError, match="self-bond cannot change"):
        bond(prepared, **terms)


def test_builders_refuse_reserved_delegation_fields():
    for build, (prepared, terms) in (
        (register, _case("direct_registration")),
        (bond, _nomination()),
    ):
        for key in ("delegation_limit_xor_minor", "operator_commission_bps"):
            for value in (1, 0, None):
                with pytest.raises(ValueError, match="reserved delegation fields"):
                    build(prepared, **terms, metadata={key: value})
    prepared, terms = _case("bond")
    with pytest.raises(TypeError, match="metadata must be a mapping"):
        bond(prepared, **terms, metadata=[("purpose", "x")])
    with pytest.raises(TypeError, match="delegation must be"):
        bond(prepared, **terms, delegation={"limit_xor_minor": 1})


def test_builders_are_exported_from_the_package_root():
    import iroha_python
    from iroha_python import staking_instructions

    for name in staking_instructions.__all__:
        assert name in iroha_python.__all__
        assert getattr(iroha_python, name) is getattr(staking_instructions, name)
