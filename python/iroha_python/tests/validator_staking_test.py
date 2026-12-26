"""Exact Rust fixture parity and hostile staking inputs; native admission is mandatory."""

from dataclasses import FrozenInstanceError, replace
from pathlib import Path

import pytest
from norito.codec import NoritoDecoder, NoritoEncoder
from norito.errors import DecodeError
from norito.header import COMPACT_LEN

from iroha_python import KotodamaQuantity
from iroha_python.address import (
    AccountAddress,
    CurveId,
    MultisigMember,
    asset_definition_id_from_bytes,
    asset_definition_id_to_bytes,
)
from iroha_python.crypto import NetworkId
from iroha_torii_client.account_id_commitment import AccountIdBytes
from iroha_python.validator_staking import (
    StakingAssetIdV1,
    StakingAssetScopeV1,
    StakingEpochAuthorizationV1,
    StakingInstalledBeaconV1,
    StakingMonetaryBondV1,
    StakingMonetaryPlanV1,
    StakingMonetaryRegistrationV1,
    StakingMonetarySlashV1,
    StakingMonetaryUnbondV1,
    StakingPeerIdV1,
    StakingPqBeaconV1,
    StakingRewardClaimPlanV1,
    StakingValidatorGenerationV1,
)


def _rows():
    lines = (
        (Path(__file__).resolve().parents[3] / "fixtures/validator_staking/norito_v1.tsv")
        .read_text(encoding="utf-8")
        .splitlines()
    )
    return {
        name: bytes.fromhex(encoded)
        for name, encoded in (
            line.split("\t") for line in lines if line and not line.startswith("#")
        )
    }


_ROWS = _rows()
_TYPES = {
    "validator_generation": StakingValidatorGenerationV1,
    "epoch_authorization": StakingEpochAuthorizationV1,
    "monetary_plan": StakingMonetaryPlanV1,
    "monetary_bond_plan": StakingMonetaryPlanV1,
    "monetary_unbond_plan": StakingMonetaryPlanV1,
    "monetary_slash_plan": StakingMonetaryPlanV1,
    "fee_reward_claim_plan": StakingRewardClaimPlanV1,
    "pq_validator_generation": StakingValidatorGenerationV1,
    "pq_epoch_authorization": StakingEpochAuthorizationV1,
    "pq_retention_authorization": StakingEpochAuthorizationV1,
    "voting_upgrade_authorization": StakingEpochAuthorizationV1,
}
_VERSION = "invalid epoch authorization: version"
_BEACON = "invalid epoch authorization: beacon"
# Every row that Rust refuses, with this codec's text for the reason that the Rust generator
# pins. The native module ends its message about a short BLS key with text of a third-party
# library.
_REFUSED = {
    "validator_generation_mixed_suites": "validator generation requires one signing suite",
    "validator_generation_ed25519_suite": "validator generation requires BLS-normal or ML-DSA-65 keys",
    "validator_generation_short_bls_normal_key": "failed to parse public key: ",
    "validator_generation_short_ml_dsa_key": (
        "failed to parse public key: invalid ML-DSA public key length"
    ),
    "epoch_authorization_version_0": _VERSION,
    "epoch_authorization_version_3": _VERSION,
    "epoch_authorization_upgrade_before_epoch_3": _VERSION,
    "epoch_authorization_upgrade_by_retention": _VERSION,
    "epoch_authorization_upgrade_by_cancellation": _VERSION,
    "epoch_authorization_upgrade_by_genesis": _VERSION,
    "epoch_authorization_upgrade_with_pq_beacon": _VERSION,
    "epoch_authorization_upgrade_with_bootstrap_beacon": _BEACON,
    "epoch_authorization_retention_with_bootstrap_beacon": _BEACON,
    # Rust names the genesis field here; both SDK codecs name the beacon.
    "epoch_authorization_genesis_with_installed_beacon": _BEACON,
    "epoch_authorization_pq_beacon_with_body": "unknown or noncanonical beacon binding",
    "epoch_authorization_unknown_beacon": "unknown or noncanonical beacon binding",
    "epoch_authorization_unknown_decision": "unknown or noncanonical epoch decision",
}


def _row(name):
    if name not in _ROWS:
        pytest.fail(
            f"missing Rust fixture {name}; regenerate fixtures/validator_staking/norito_v1.tsv"
        )
    return _ROWS[name]


def _plan(name="monetary_plan"):
    return StakingMonetaryPlanV1.from_norito(_ROWS[name])


def _claim():
    return StakingRewardClaimPlanV1.from_norito(_ROWS["fee_reward_claim_plan"])


def _record(parts):
    out = NoritoEncoder(COMPACT_LEN)
    for part in parts:
        out.write_length(len(part), compact=True)
        out.write_bytes(part)
    return out.finish()


def _fields(payload):
    decoder = NoritoDecoder(payload, COMPACT_LEN)
    parts = []
    while decoder.remaining():
        parts.append(decoder.read_bytes(decoder.read_length(compact=True)))
    return parts


@pytest.mark.parametrize("name,model", _TYPES.items())
def test_staking_shared_rust_rows_are_exact(name, model):
    row = _row(name)
    value = model.from_norito(row)
    assert value.to_norito() == row
    with pytest.raises((ValueError, TypeError, DecodeError)):
        model.from_norito(row[:-1])
    with pytest.raises((ValueError, TypeError, DecodeError)):
        model.from_norito(row + b"\0")


@pytest.mark.parametrize("name,reason", _REFUSED.items())
def test_staking_codecs_refuse_every_row_that_rust_refuses_for_the_same_reason(name, reason):
    generation = name.startswith("validator_generation_")
    model = StakingValidatorGenerationV1 if generation else StakingEpochAuthorizationV1
    with pytest.raises(ValueError) as refusal:
        model.from_norito(_row("refused_" + name))
    assert type(refusal.value) is ValueError
    assert str(refusal.value).startswith(reason)


def test_every_row_that_rust_refuses_has_its_reason_here():
    assert {name for name in _ROWS if name.startswith("refused_")} == {
        "refused_" + name for name in _REFUSED
    }


def test_staking_preconditions_bind_real_xor_and_exact_tenure():
    types = (
        StakingMonetaryRegistrationV1,
        StakingMonetaryBondV1,
        StakingMonetaryUnbondV1,
        StakingMonetarySlashV1,
    )
    rows = ("monetary_plan", "monetary_bond_plan", "monetary_unbond_plan", "monetary_slash_plan")
    authority = StakingValidatorGenerationV1.from_norito(_ROWS["validator_generation"])
    for name, expected in zip(rows, types, strict=False):
        plan = _plan(name)
        assert type(plan.precondition) is expected
        assert plan.precondition.activation_height == 201
        assert plan.source_asset.definition == "6TEAJqbb8oEPmLncoNiMRbLEK6tw"
        assert plan.source_asset.scope.dataspace is None
        assert plan.destination_asset.definition == plan.source_asset.definition
        assert plan.network_scope.network_id.to_bytes() == authority.network_id.to_bytes()
        assert str(plan.amount) == "1000"
    assert _plan("monetary_bond_plan").precondition.peer_id == authority.validators[0]
    assert _plan("monetary_unbond_plan").precondition.request_hash == bytes([0x75]) * 32
    assert _plan("monetary_unbond_plan").source_asset == _plan().destination_asset
    assert str(_plan("monetary_slash_plan").precondition.slashable_exposure) == "1500"
    with pytest.raises(TypeError):
        replace(_plan(), precondition=b"opaque")
    for bad in (bytes(31), bytes(33), bytes(32)):
        with pytest.raises(ValueError):
            StakingMonetaryUnbondV1(201, bad)
    with pytest.raises((TypeError, ValueError, DecodeError)):
        StakingPeerIdV1("00")
    for bad in (-1, 1 << 64, True, 1.0):
        with pytest.raises(ValueError):
            replace(_plan(), valid_until_height=bad)


def test_monetary_plans_require_active_tenure_and_sufficient_slashable_exposure():
    for name in ("monetary_plan", "monetary_bond_plan", "monetary_unbond_plan", "monetary_slash_plan"):
        plan = _plan(name)
        with pytest.raises(ValueError, match="invalid staking monetary plan"):
            replace(plan, precondition=replace(plan.precondition, activation_height=0))
        fields = _fields(plan.to_norito())
        binding = _fields(_fields(fields[5][4:])[0])
        binding[0] = bytes(8)
        fields[5] = fields[5][:4] + _record([_record(binding)])
        with pytest.raises(ValueError, match="invalid staking monetary plan"):
            StakingMonetaryPlanV1.from_norito(_record(fields))

    slash = _plan("monetary_slash_plan")
    wide = "1" + "0" * 120
    for amount, exposure in (("1.01", "1.01"), ("1.01", "2"), ("1", "1.01"), (wide, wide)):
        valid = replace(
            slash,
            amount=KotodamaQuantity(amount),
            precondition=replace(slash.precondition, slashable_exposure=KotodamaQuantity(exposure)),
        )
        assert StakingMonetaryPlanV1.from_norito(valid.to_norito()) == valid
    for amount, exposure in (("1", "0"), ("1", "0.99"), ("1.01", "1"), (wide + ".000000001", wide)):
        with pytest.raises(ValueError, match="slash exceeds retained exposure"):
            replace(
                slash,
                amount=KotodamaQuantity(amount),
                precondition=replace(slash.precondition, slashable_exposure=KotodamaQuantity(exposure)),
            )


def test_staking_transfers_and_fee_claims_require_whole_xor_minor_units():
    minor = KotodamaQuantity("0.000000001")
    sub_minor = KotodamaQuantity("1.0000000001")
    assert sub_minor.scale == 10
    rows = ("monetary_plan", "monetary_bond_plan", "monetary_unbond_plan", "monetary_slash_plan")
    for name in rows:
        plan = _plan(name)
        valid = replace(plan, amount=minor)
        assert StakingMonetaryPlanV1.from_norito(valid.to_norito()) == valid
        with pytest.raises(ValueError, match="invalid staking monetary plan"):
            replace(plan, amount=sub_minor)
    reward = _claim()
    valid_reward = replace(reward, fee_claim=replace(reward.fee_claim, amount=minor))
    assert StakingRewardClaimPlanV1.from_norito(valid_reward.to_norito()) == valid_reward
    with pytest.raises(ValueError, match="invalid fee reward custody or amount"):
        replace(reward.fee_claim, amount=sub_minor)


def test_scoped_assets_require_the_rust_data_space_id_layout():
    # Rust asset_balance_scope_dataspace_encoding_shape.
    scope = StakingAssetScopeV1(42)
    assert scope.to_norito() == bytes.fromhex("0100000009082a00000000000000")
    plan = _plan()
    for identifier in (0, 42, (1 << 64) - 1):
        selected = StakingAssetScopeV1(identifier)
        source = replace(plan.source_asset, scope=selected)
        destination = replace(plan.destination_asset, scope=selected)
        assert StakingAssetIdV1.from_norito(source.to_norito()) == source
        with pytest.raises(ValueError, match="invalid staking monetary plan"):
            replace(plan, source_asset=source, destination_asset=destination)
        fields = _fields(plan.to_norito())
        fields[2:4] = [source.to_norito(), destination.to_norito()]
        with pytest.raises(ValueError, match="invalid staking monetary plan"):
            StakingMonetaryPlanV1.from_norito(_record(fields))
    tag = (1).to_bytes(4, "little")
    raw = (42).to_bytes(8, "little")
    for malformed in (raw, _record([raw[:-1]]), _record([raw + b"0"]), _record([raw, b""])):
        with pytest.raises((ValueError, DecodeError)):
            StakingAssetScopeV1.from_norito(tag + _record([malformed]))


def test_staking_fee_claim_is_required_and_has_independent_custody_sequence():
    plan = _claim()
    fee = plan.fee_claim
    assert fee.beneficiary_revision == 4 and fee.expected_claim_sequence == 5
    assert str(fee.amount) == "7"
    assert (
        fee.source_asset == _plan().destination_asset
        and fee.destination_asset == _plan().source_asset
    )
    args = dict(plan.__dict__)
    args.pop("fee_claim")
    with pytest.raises(TypeError):
        StakingRewardClaimPlanV1(**args)
    with pytest.raises(TypeError):
        replace(plan, fee_claim=None)
    for amount in (KotodamaQuantity("0"),):
        with pytest.raises(ValueError):
            replace(fee, amount=amount)
    with pytest.raises(ValueError):
        replace(fee, lifecycle_seal=bytes(32))
    with pytest.raises(ValueError):
        replace(fee, source_asset=replace(fee.source_asset, scope=StakingAssetScopeV1(1)))
    with pytest.raises(ValueError):
        replace(
            fee,
            source_asset=replace(fee.source_asset, scope=StakingAssetScopeV1(1)),
            destination_asset=replace(fee.destination_asset, scope=StakingAssetScopeV1(1)),
        )


def test_staking_reward_exact_layout_and_immutable_identity_are_preserved():
    plan = _claim()
    for field in ("sources", "records", "expected_state"):
        with pytest.raises(TypeError):
            replace(plan, **{field: ()})
    body = _fields(plan.to_norito())
    assert len(body) == 3
    for malformed in (body[:-1], body + [b"\0"], [*body[:2], b"\0"]):
        with pytest.raises((TypeError, ValueError, DecodeError)):
            StakingRewardClaimPlanV1.from_norito(_record(malformed))
    raw = bytearray(plan.fee_claim.lifecycle_seal)
    owned = replace(plan.fee_claim, lifecycle_seal=raw)
    raw[0] ^= 1
    assert owned.lifecycle_seal == plan.fee_claim.lifecycle_seal
    with pytest.raises(FrozenInstanceError):
        owned.expected_claim_sequence = 0
    maximum = replace(
        plan,
        fee_claim=replace(
            plan.fee_claim,
            beneficiary_revision=(1 << 64) - 1,
            expected_claim_sequence=(1 << 64) - 1,
        ),
    )
    assert (
        StakingRewardClaimPlanV1.from_norito(maximum.to_norito()).fee_claim.expected_claim_sequence
        == (1 << 64) - 1
    )


def _retained(epoch):
    return replace(
        epoch,
        epoch=42,
        first_height=4201,
        last_height=4300,
        beacon=StakingInstalledBeaconV1(bytes([1]) * 32, bytes([2]) * 32),
        previous_authorization_id=bytes([3]) * 32,
        transition_id=bytes(32),
        decision="retain",
    )


def test_pq_rows_carry_one_ml_dsa_suite_and_both_scheduled_authorizations():
    authority = StakingValidatorGenerationV1.from_norito(_row("pq_validator_generation"))
    assert len(authority.validators) == 4
    from iroha_python.crypto import parse_public_key_multihash

    for peer in authority.validators:
        algorithm, key = parse_public_key_multihash(peer.public_key)
        assert (algorithm, len(key)) == ("ml-dsa", 1952)
    bls = StakingValidatorGenerationV1.from_norito(_ROWS["validator_generation"])
    with pytest.raises(ValueError, match="one signing suite"):
        replace(authority, validators=bls.validators[:1] + authority.validators[1:])
    with pytest.raises(ValueError, match="ordered"):
        replace(authority, validators=tuple(reversed(authority.validators)))

    epoch = StakingEpochAuthorizationV1.from_norito(_row("pq_epoch_authorization"))
    assert (epoch.version, epoch.decision, epoch.beacon) == (1, "genesis", StakingPqBeaconV1())
    retention = StakingEpochAuthorizationV1.from_norito(_row("pq_retention_authorization"))
    assert (retention.version, retention.epoch, retention.decision) == (1, 1, "retain")
    assert retention.beacon == StakingPqBeaconV1()
    upgrade = StakingEpochAuthorizationV1.from_norito(_row("voting_upgrade_authorization"))
    assert (upgrade.version, upgrade.epoch, upgrade.decision) == (2, 3, "activate")
    assert type(upgrade.beacon) is StakingInstalledBeaconV1
    for change in (
        {"epoch": 2},
        {"beacon": StakingPqBeaconV1()},
        {"decision": "retain_and_cancel"},
        {"version": 3},
    ):
        with pytest.raises(ValueError, match="invalid epoch authorization: version"):
            replace(upgrade, **change)


def test_epoch_authorization_mirrors_every_rust_validation_rule():
    genesis = StakingEpochAuthorizationV1.from_norito(_ROWS["epoch_authorization"])
    retained = _retained(genesis)
    zero, one = bytes(32), bytes([1]) * 32
    installed = StakingInstalledBeaconV1(one, one)
    # The PQ beacon is a unit variant that either a genesis or a later epoch may carry.
    for epoch in (genesis, retained):
        pq = replace(epoch, beacon=StakingPqBeaconV1())
        assert StakingEpochAuthorizationV1.from_norito(pq.to_norito()) == pq
        assert _fields(pq.to_norito())[7] == b"\2\0\0\0"
        fields = _fields(pq.to_norito())
        for malformed in (b"\2\0\0\0\0", b"\3\0\0\0"):
            fields[7] = malformed
            with pytest.raises(ValueError, match="noncanonical beacon binding"):
                StakingEpochAuthorizationV1.from_norito(_record(fields))
    for epoch, change, field in (
        (genesis, {"version": 0}, "version"),
        (genesis, {"version": 2}, "version"),
        (genesis, {"authority_id": zero}, "authority_id"),
        (genesis, {"last_height": 0}, "height interval"),
        (genesis, {"beacon": installed}, "beacon"),
        (genesis, {"epoch": 1}, "genesis"),
        (genesis, {"authority_generation": 1}, "genesis"),
        (genesis, {"first_height": 2}, "genesis"),
        (genesis, {"previous_authorization_id": one}, "genesis"),
        (genesis, {"transition_id": one}, "genesis"),
        (retained, {"beacon": None}, "beacon"),
        (retained, {"beacon": StakingInstalledBeaconV1(zero, one)}, "beacon"),
        (retained, {"beacon": StakingInstalledBeaconV1(one, zero)}, "beacon"),
        (retained, {"epoch": 0}, "predecessor"),
        (retained, {"first_height": 1}, "predecessor"),
        (retained, {"previous_authorization_id": zero}, "predecessor"),
        (retained, {"transition_id": one}, "transition_id"),
        (retained, {"decision": "activate"}, "transition_id"),
        (retained, {"decision": "retain_and_cancel"}, "transition_id"),
    ):
        with pytest.raises(ValueError, match=f"invalid epoch authorization: {field}"):
            replace(epoch, **change)


def test_staking_generation_epoch_bindings_do_not_couple_signing_lifetime():
    authority = StakingValidatorGenerationV1.from_norito(_ROWS["validator_generation"])
    epoch = StakingEpochAuthorizationV1.from_norito(_ROWS["epoch_authorization"])
    assert authority.generation == epoch.authority_generation == 0
    assert authority.network_id.to_bytes() == epoch.network_id.to_bytes()
    later = _retained(epoch)
    assert StakingEpochAuthorizationV1.from_norito(later.to_norito()).authority_generation == 0
    for count in (3, 5, 32):
        with pytest.raises(ValueError):
            replace(authority, validators=(authority.validators * 8)[:count])
    with pytest.raises(TypeError):
        replace(authority, version=1)
    with pytest.raises(ValueError, match="ordered"):
        replace(authority, validators=tuple(reversed(authority.validators)))
    with pytest.raises(ValueError, match="ordered"):
        replace(authority, validators=(authority.validators[0],) * 4)
    from iroha_python.crypto import public_key_multihash

    non_bls = StakingPeerIdV1(public_key_multihash("ed25519", _RFC8032_ED25519_KEY))
    with pytest.raises(ValueError, match="BLS-normal or ML-DSA-65"):
        replace(authority, validators=(non_bls,) + authority.validators[1:])
    # The retired generation frame prepended a version and carried paired keys.
    with pytest.raises((ValueError, TypeError, DecodeError)):
        StakingValidatorGenerationV1.from_norito(
            _record([b"\1\0", *_fields(authority.to_norito())])
        )
    with pytest.raises(ValueError):
        replace(epoch, first_height=0)
    with pytest.raises(ValueError):
        replace(epoch, decision="future")
    with pytest.raises(ValueError):
        NetworkId.from_bytes(bytes(32))


def test_staking_exact_fields_and_shared_account_owner_reject_alternate_layouts():
    plan = _plan()
    bytes_ = plan.to_norito()
    assert bytes_[0] == 37
    with pytest.raises(DecodeError, match="non-canonical varint"):
        StakingMonetaryPlanV1.from_norito(b"\xa5\0" + bytes_[1:])
    parts = _fields(bytes_)
    parts[5] = (4).to_bytes(4, "little")
    with pytest.raises(ValueError, match="unknown monetary"):
        StakingMonetaryPlanV1.from_norito(_record(parts))
    # No defaulting from an omitted asset scope.
    parts = _fields(bytes_)
    asset = _fields(parts[2])
    parts[2] = _record(asset[:-1])
    with pytest.raises((ValueError, DecodeError)):
        StakingMonetaryPlanV1.from_norito(_record(parts))
    # The account byte count must match the commitment before decoding it.
    parts = _fields(bytes_)
    asset = _fields(parts[2])
    asset[0] = (1 << 40).to_bytes(8, "little") + asset[0][8:]
    parts[2] = _record(asset)
    with pytest.raises(ValueError, match="AccountId count does not match its bytes"):
        StakingMonetaryPlanV1.from_norito(_record(parts))
    multi = AccountAddress.from_multisig_policy(
        threshold=1, members=[MultisigMember(CurveId.ED25519, _RFC8032_ED25519_KEY, 1)]
    ).to_i105()
    exact = replace(plan, source_asset=replace(plan.source_asset, account=multi))
    assert StakingMonetaryPlanV1.from_norito(exact.to_norito()).source_asset.account == multi
    with pytest.raises(ValueError):
        replace(plan.source_asset, account=plan.source_asset.account + "@example")


# RFC 8032 test 1 public key: any admitted Ed25519 key.
_RFC8032_ED25519_KEY = bytes.fromhex("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a")

# `iroha_crypto::Algorithm` wire tags (crates/iroha_crypto/src/algorithm.rs).
_RUST_KEY_WIRE_TAGS = {
    "ed25519": 0,
    "secp256k1": 1,
    "bls_normal": 2,
    "bls_small": 3,
    "ml-dsa": 4,
    "gost3410-2012-256-paramset-a": 5,
    "gost3410-2012-256-paramset-b": 6,
    "gost3410-2012-256-paramset-c": 7,
    "gost3410-2012-512-paramset-a": 8,
    "gost3410-2012-512-paramset-b": 9,
    "sm2": 10,
    "ml-dsa-87": 11,
    "aigis-sig2-sm3": 12,
}


def _staking_with_literal_multihash(monkeypatch):
    """Replace native key admission so the tag mapping is observed for every algorithm."""

    from iroha_python import validator_staking as staking

    def parse(literal):
        algorithm, _, key = literal.partition(":")
        return algorithm, bytes.fromhex(key)

    monkeypatch.setattr(staking, "public_key_multihash", lambda alg, key: f"{alg}:{key.hex()}")
    monkeypatch.setattr(staking, "parse_public_key_multihash", parse)
    return staking


def test_public_key_wire_tag_is_the_rust_algorithm_discriminant(monkeypatch):
    staking = _staking_with_literal_multihash(monkeypatch)
    key = bytes(range(1, 33))
    for algorithm, tag in _RUST_KEY_WIRE_TAGS.items():
        encoded = staking._key_encode(algorithm, key)
        assert staking._vector(encoded, 8259) == [bytes((tag,)), *(bytes((b,)) for b in key)]
        raw = bytes((tag,)) + key
        rust_encoded = staking._uint(len(raw), 64) + staking._record(bytes((b,)) for b in raw)
        assert staking._key_decode(rust_encoded) == f"{algorithm}:{key.hex()}"


def test_account_order_is_the_rust_account_id_byte_order(monkeypatch):
    staking = _staking_with_literal_multihash(monkeypatch)
    canonical = {
        name: AccountIdBytes.single_key(name, bytes(range(1, 33))).bytes
        for name in _RUST_KEY_WIRE_TAGS
    }

    class Address:
        @staticmethod
        def from_i105(text):
            return type("Parsed", (), {"canonical_bytes": lambda self: canonical[text]})()

    monkeypatch.setattr(staking, "AccountAddress", Address)
    ordered = sorted(reversed(list(_RUST_KEY_WIRE_TAGS)), key=staking._account_order)
    assert ordered == sorted(_RUST_KEY_WIRE_TAGS, key=canonical.__getitem__)
    # The curve byte leads after the header, so the order is the account curve
    # identifier's, not the PublicKey wire tag's.
    curves = [canonical[name][1] for name in ordered]
    assert curves == sorted(curves)


def test_asset_definition_uuid_adapters_share_existing_canonical_address_validation():
    address = "6TEAJqbb8oEPmLncoNiMRbLEK6tw"
    raw = asset_definition_id_to_bytes(address)
    assert len(raw) == 16 and asset_definition_id_from_bytes(raw) == address
    for bad in (raw[:15], raw + b"\0", bytes(16)):
        with pytest.raises(ValueError):
            asset_definition_id_from_bytes(bad)
    with pytest.raises(ValueError):
        asset_definition_id_to_bytes(address + "1")
